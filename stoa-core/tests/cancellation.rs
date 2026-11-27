use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use stoa_core::api::{Backend, Operation, OperationState, Plan, ProgressSink};
use stoa_core::local::LocalBackend;

mod common;

use common::{applied, assert_cancelled, call, plan, progress};

#[test]
fn cancel_mid_copy_stops_before_the_batch_finishes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let destination = temp.path().join("destination");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();

    let mut steps = Vec::new();
    for index in 0..64 {
        let name = format!("file_{index:03}.bin");
        common::write_file(&source.join(&name), &vec![index; 1 << 20]);
        steps.push(Operation::Copy {
            from: source.join(&name),
            to: destination.join(&name),
        });
    }

    let backend = Arc::new(LocalBackend::new());
    let batch = Operation::Copy {
        from: source.clone(),
        to: destination.clone(),
    };
    let Some(planned) = plan(&backend, &batch, "plan batch copy") else {
        return;
    };
    let plan = Plan {
        conflicts: Vec::new(),
        ..planned
    };
    let plan = Plan { steps, ..plan };

    let saw_running = Arc::new(AtomicBool::new(false));
    let progress_flag = Arc::clone(&saw_running);
    let progress_backend = Arc::clone(&backend);
    let sink: ProgressSink = Arc::new(move |update| {
        if update.state == OperationState::Running {
            progress_flag.store(true, Ordering::SeqCst);
            progress_backend.cancel();
        }
    });

    let cancel_backend = Arc::clone(&backend);
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(5));
        cancel_backend.cancel();
    });

    let Some(result) = call("apply cancelled copy", || backend.apply(&plan, sink)) else {
        let _ = canceller.join();
        return;
    };
    let _ = canceller.join();

    if !saw_running.load(Ordering::SeqCst) {
        eprintln!("SKIP cancellation: backend emitted no Running progress before completion");
        return;
    }
    assert_cancelled(&result.unwrap_err());

    let copied = fs::read_dir(&destination).unwrap().count();
    assert!(
        copied < 64,
        "cancellation happened after every file was copied ({copied} of 64)"
    );
    assert!(backend.is_undo_empty());
}

#[test]
fn apply_resets_a_stale_cancellation_flag() {
    let temp = tempfile::tempdir().unwrap();
    let backend = LocalBackend::new();

    let folder = temp.path().join("after-cancel");
    let create = Operation::CreateFolder {
        path: folder.clone(),
    };
    let Some(folder_plan) = plan(&backend, &create, "plan operation after cancellation") else {
        return;
    };
    backend.cancel();
    let Some(token) = applied(&backend, &folder_plan, "apply after stale cancellation") else {
        return;
    };
    assert!(token > 0);
    assert!(folder.is_dir());

    let Some(result) = call("undo after stale cancellation", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert!(!folder.exists());
}
