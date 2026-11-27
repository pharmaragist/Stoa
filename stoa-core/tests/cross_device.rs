use std::fs;

use stoa_core::api::{Backend, Operation};
use stoa_core::local::LocalBackend;

mod common;

use common::{assert_cross_device_error, call, cross_device_source, plan, progress, write_file};

#[test]
fn move_across_devices_is_rejected_or_reported() {
    let Some(source_temp) = cross_device_source() else {
        return;
    };
    let destination_temp = tempfile::tempdir().unwrap();
    if !common::devices_differ(source_temp.path(), destination_temp.path()) {
        eprintln!("SKIP cross-device: source and destination share a filesystem");
        return;
    }

    let from = source_temp.path().join("payload.txt");
    let to = destination_temp.path().join("payload.txt");
    write_file(&from, b"payload");

    let backend = LocalBackend::new();
    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan cross-device move") else {
        return;
    };

    let Some(result) = call("apply cross-device move", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    match result {
        Ok(_) => {
            assert_eq!(fs::read(&to).unwrap(), b"payload");
            assert!(!from.exists());
        }
        Err(error) => {
            assert_cross_device_error(&error);
            assert_eq!(fs::read(&from).unwrap(), b"payload");
            assert!(!to.exists());
        }
    }
}

#[test]
fn copy_across_devices_preserves_content() {
    let Some(source_temp) = cross_device_source() else {
        return;
    };
    let destination_temp = tempfile::tempdir().unwrap();
    if !common::devices_differ(source_temp.path(), destination_temp.path()) {
        eprintln!("SKIP cross-device: source and destination share a filesystem");
        return;
    }

    let from = source_temp.path().join("payload.txt");
    let to = destination_temp.path().join("payload.txt");
    write_file(&from, b"cross device payload");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan cross-device copy") else {
        return;
    };
    let Some(result) = call("apply cross-device copy", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_ok());
    assert_eq!(fs::read(&to).unwrap(), b"cross device payload");
    assert_eq!(fs::read(&from).unwrap(), b"cross device payload");
}
