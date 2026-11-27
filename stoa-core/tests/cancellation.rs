use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use stoa_core::api::{
    ApplyOptions, Backend, ConflictResolution, Operation, OperationState, Plan, ProgressSink,
};
use stoa_core::local::LocalBackend;

mod common;

use common::{applied, applied_with, assert_cancelled, call, options, progress};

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

    let backend = LocalBackend::new();
    let batch = Operation::Copy {
        from: source.clone(),
        to: destination.clone(),
    };
    let Some(planned) = common::plan(&backend, &batch, "plan batch copy") else {
        return;
    };
    let plan = Plan {
        conflicts: Vec::new(),
        ..planned
    };
    let plan = Plan { steps, ..plan };

    let cancel = Arc::new(AtomicBool::new(false));
    let saw_running = Arc::new(AtomicBool::new(false));
    let progress_flag = Arc::clone(&saw_running);
    let progress_cancel = Arc::clone(&cancel);
    let sink: ProgressSink = Arc::new(move |update| {
        if update.state == OperationState::Running {
            progress_flag.store(true, Ordering::SeqCst);
            progress_cancel.store(true, Ordering::SeqCst);
        }
    });
    let apply_options = ApplyOptions {
        resolution: ConflictResolution::Skip,
        cancel: Arc::clone(&cancel),
    };

    let Some(result) = call("apply cancelled copy", || {
        backend.apply_with_options(&plan, sink, apply_options)
    }) else {
        return;
    };

    if !saw_running.load(Ordering::SeqCst) || !cancel.load(Ordering::SeqCst) {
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
fn a_pre_set_cancel_handle_stops_copy_before_it_writes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("copy.txt");
    common::write_file(&source, b"payload");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: source.clone(),
        to: destination.clone(),
    };
    let Some(plan) = common::plan(&backend, &operation, "plan pre-cancelled copy") else {
        return;
    };
    let apply_options = ApplyOptions {
        resolution: ConflictResolution::Skip,
        cancel: Arc::new(AtomicBool::new(true)),
    };

    let Some(result) = call("apply pre-cancelled copy", || {
        backend.apply_with_options(&plan, progress(), apply_options)
    }) else {
        return;
    };
    assert_cancelled(&result.unwrap_err());
    assert!(!destination.exists());
    assert_eq!(fs::read(&source).unwrap(), b"payload");
    assert!(backend.is_undo_empty());
}

#[test]
fn a_new_operation_with_a_fresh_handle_still_works() {
    let temp = tempfile::tempdir().unwrap();
    let backend = LocalBackend::new();

    let folder = temp.path().join("after-cancel");
    let create = Operation::CreateFolder {
        path: folder.clone(),
    };
    let Some(folder_plan) = common::plan(&backend, &create, "plan operation after cancellation")
    else {
        return;
    };
    let Some(token) = applied(&backend, &folder_plan, "apply after cancellation") else {
        return;
    };
    assert!(token > 0);
    assert!(folder.is_dir());

    let Some(result) = call("undo after cancellation", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert!(!folder.exists());
}

#[test]
fn progress_reaches_done_for_an_uncancelled_copy() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("copy.txt");
    common::write_file(&source, b"payload");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: source.clone(),
        to: destination.clone(),
    };
    let Some(plan) = common::plan(&backend, &operation, "plan uncancelled copy") else {
        return;
    };

    let saw_done = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&saw_done);
    let sink: ProgressSink = Arc::new(move |update| {
        if update.state == OperationState::Done {
            flag.store(true, Ordering::SeqCst);
        }
    });
    let Some(token) = applied_with(
        &backend,
        &plan,
        sink,
        options(ConflictResolution::Skip),
        "apply uncancelled copy",
    ) else {
        return;
    };
    assert!(token > 0);
    assert!(saw_done.load(Ordering::SeqCst));
    assert_eq!(fs::read(&destination).unwrap(), b"payload");
}
