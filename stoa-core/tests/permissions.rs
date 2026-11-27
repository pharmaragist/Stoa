use std::fs;

use stoa_core::api::{Backend, Operation};
use stoa_core::local::LocalBackend;

mod common;

use common::{ReadOnlyDir, assert_permission_error, call, plan, progress, write_file};

#[test]
fn copy_into_unwritable_directory_fails() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    let locked_path = temp.path().join("locked");
    fs::create_dir(&locked_path).unwrap();
    write_file(&source, b"payload");
    let locked = ReadOnlyDir::lock(locked_path.clone());
    if locked.writable() {
        eprintln!("SKIP permission: process can write into a 0500 directory");
        return;
    }

    let to = locked.path.join("copied.txt");
    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: source.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan copy into locked directory") else {
        return;
    };
    let Some(result) = call("apply copy into locked directory", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert_permission_error(&result.unwrap_err());
    assert_eq!(fs::read(&source).unwrap(), b"payload");
    assert!(!to.exists());
}

#[test]
fn create_folder_in_unwritable_directory_fails() {
    let temp = tempfile::tempdir().unwrap();
    let locked_path = temp.path().join("locked");
    fs::create_dir(&locked_path).unwrap();
    let locked = ReadOnlyDir::lock(locked_path.clone());
    if locked.writable() {
        eprintln!("SKIP permission: process can write into a 0500 directory");
        return;
    }

    let folder = locked.path.join("new-folder");
    let backend = LocalBackend::new();
    let operation = Operation::CreateFolder {
        path: folder.clone(),
    };
    let Some(plan) = plan(
        &backend,
        &operation,
        "plan create folder in locked directory",
    ) else {
        return;
    };
    let Some(result) = call("apply create folder in locked directory", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert_permission_error(&result.unwrap_err());
    assert!(!folder.exists());
}

#[test]
fn delete_from_unwritable_directory_fails() {
    let temp = tempfile::tempdir().unwrap();
    let locked_path = temp.path().join("locked");
    fs::create_dir(&locked_path).unwrap();
    let victim = locked_path.join("victim.txt");
    write_file(&victim, b"keep me");
    let locked = ReadOnlyDir::lock(locked_path.clone());
    if locked.writable() {
        eprintln!("SKIP permission: process can write into a 0500 directory");
        return;
    }

    let backend = LocalBackend::new();
    let operation = Operation::Delete {
        paths: vec![victim.clone()],
    };
    let Some(plan) = plan(&backend, &operation, "plan delete in locked directory") else {
        return;
    };
    let Some(result) = call("apply delete in locked directory", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert_permission_error(&result.unwrap_err());
    assert_eq!(fs::read(&victim).unwrap(), b"keep me");
}
