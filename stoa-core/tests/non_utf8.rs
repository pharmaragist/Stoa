use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use stoa_core::api::{Backend, ListOptions, Operation};
use stoa_core::local::LocalBackend;

mod common;

use common::{applied, call, conflict_at, list, non_utf8_name, plan, progress, write_file};

#[test]
fn listing_keeps_non_utf8_names_exact() {
    let temp = tempfile::tempdir().unwrap();
    let name = non_utf8_name();
    let path = temp.path().join(&name);
    write_file(&path, b"payload");

    let backend = LocalBackend::new();
    let options = ListOptions::default();
    let Some(entries) = list(&backend, temp.path(), &options, "list non-utf8 name") else {
        return;
    };
    let entry = entries
        .iter()
        .find(|entry| entry.name.as_os_str().as_bytes() == name.as_bytes())
        .unwrap();
    assert_eq!(entry.name, name);
    assert_eq!(entry.path, path);
}

#[test]
fn rename_uses_exact_non_utf8_bytes_and_undoes_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let from_name = non_utf8_name();
    let to_name = OsString::from_vec(b"renamed_\xfe.txt".to_vec());
    let from = temp.path().join(&from_name);
    let to = temp.path().join(&to_name);
    write_file(&from, b"payload");

    let backend = LocalBackend::new();
    let operation = Operation::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan non-utf8 rename") else {
        return;
    };
    let Some(token) = applied(&backend, &plan, "apply non-utf8 rename") else {
        return;
    };
    assert!(token > 0);
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"payload");

    let Some(result) = call("undo non-utf8 rename", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert_eq!(fs::read(&from).unwrap(), b"payload");
    assert!(!to.exists());
}

#[test]
fn copy_move_and_delete_keep_non_utf8_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join(non_utf8_name());
    let copy = temp
        .path()
        .join(OsString::from_vec(b"copy_\xfd.txt".to_vec()));
    let moved = temp
        .path()
        .join(OsString::from_vec(b"moved_\xfc.txt".to_vec()));
    write_file(&source, b"payload");
    let backend = LocalBackend::new();

    let copy_op = Operation::Copy {
        from: source.clone(),
        to: copy.clone(),
    };
    let Some(copy_plan) = plan(&backend, &copy_op, "plan non-utf8 copy") else {
        return;
    };
    let Some(token) = applied(&backend, &copy_plan, "apply non-utf8 copy") else {
        return;
    };
    assert!(token > 0);
    assert_eq!(fs::read(&copy).unwrap(), b"payload");

    let move_op = Operation::Move {
        from: copy.clone(),
        to: moved.clone(),
    };
    let Some(move_plan) = plan(&backend, &move_op, "plan non-utf8 move") else {
        return;
    };
    let Some(token) = applied(&backend, &move_plan, "apply non-utf8 move") else {
        return;
    };
    assert!(token > 0);
    assert!(!copy.exists());
    assert_eq!(fs::read(&moved).unwrap(), b"payload");

    let delete_op = Operation::Delete {
        paths: vec![moved.clone()],
    };
    let Some(delete_plan) = plan(&backend, &delete_op, "plan non-utf8 delete") else {
        return;
    };
    let Some(token) = applied(&backend, &delete_plan, "apply non-utf8 delete") else {
        return;
    };
    assert_eq!(token, 0);
    assert!(!moved.exists());
    assert_eq!(fs::read(&source).unwrap(), b"payload");
}

#[test]
fn conflict_reports_the_exact_non_utf8_path() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join(non_utf8_name());
    write_file(&source, b"source");
    write_file(&destination, b"taken");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: source.clone(),
        to: destination.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan non-utf8 conflict") else {
        return;
    };
    assert!(conflict_at(
        &plan,
        stoa_core::api::ConflictReason::Exists,
        &destination
    ));

    let Some(result) = call("apply non-utf8 conflict", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&destination).unwrap(), b"taken");
}
