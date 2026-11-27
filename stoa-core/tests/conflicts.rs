use std::fs;

use stoa_core::api::{Backend, ConflictReason, Operation};
use stoa_core::local::LocalBackend;

mod common;

use common::{call, has_conflict, plan, progress, write_file};

#[test]
fn copy_to_existing_path_reports_exists() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("source.txt");
    let to = temp.path().join("existing.txt");
    write_file(&from, b"source");
    write_file(&to, b"original");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan copy exists") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::Exists));

    let Some(result) = call("apply conflicting copy", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"source");
    assert_eq!(fs::read(&to).unwrap(), b"original");
}

#[test]
fn create_folder_over_existing_path_reports_exists() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).unwrap();

    let backend = LocalBackend::new();
    let operation = Operation::CreateFolder {
        path: folder.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan create folder exists") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::Exists));

    let Some(result) = call("apply conflicting create folder", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert!(folder.is_dir());
}

#[test]
fn rename_to_existing_path_reports_exists() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("from.txt");
    let to = temp.path().join("taken.txt");
    write_file(&from, b"source");
    write_file(&to, b"taken");

    let backend = LocalBackend::new();
    let operation = Operation::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan rename exists") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::Exists));

    let Some(result) = call("apply conflicting rename", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"source");
    assert_eq!(fs::read(&to).unwrap(), b"taken");
}

#[test]
fn move_to_existing_path_reports_exists() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("source.txt");
    let to = temp.path().join("existing.txt");
    write_file(&from, b"source");
    write_file(&to, b"original");

    let backend = LocalBackend::new();
    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan move exists") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::Exists));

    let Some(result) = call("apply conflicting move", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"source");
    assert_eq!(fs::read(&to).unwrap(), b"original");
}

#[test]
fn copy_onto_itself_reports_same_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.txt");
    write_file(&path, b"payload");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: path.clone(),
        to: path.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan copy same path") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::SameFile));

    let Some(result) = call("apply copy onto itself", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"payload");
}

#[test]
fn move_onto_hardlinked_path_reports_same_file() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("original.txt");
    let to = temp.path().join("hardlink.txt");
    write_file(&from, b"payload");
    fs::hard_link(&from, &to).unwrap();

    let backend = LocalBackend::new();
    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan move hardlink") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::SameFile));

    let Some(result) = call("apply move onto hardlink", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"payload");
    assert_eq!(fs::read(&to).unwrap(), b"payload");
}

#[test]
fn move_folder_into_itself_reports_destination_inside_source() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("outer");
    let inside = source.join("inner");
    fs::create_dir_all(&inside).unwrap();
    let destination = inside.join("nested");

    let backend = LocalBackend::new();
    let operation = Operation::Move {
        from: source.clone(),
        to: destination,
    };
    let Some(plan) = plan(&backend, &operation, "plan move into itself") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::DestinationInsideSource));

    let Some(result) = call("apply move into itself", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert!(source.is_dir());
    assert!(inside.is_dir());
}

#[test]
fn copy_folder_into_itself_reports_destination_inside_source() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("tree");
    fs::create_dir(&source).unwrap();
    let destination = source.join("copy");

    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: source.clone(),
        to: destination,
    };
    let Some(plan) = plan(&backend, &operation, "plan copy into itself") else {
        return;
    };
    assert!(has_conflict(&plan, ConflictReason::DestinationInsideSource));

    let Some(result) = call("apply copy into itself", || {
        backend.apply(&plan, progress())
    }) else {
        return;
    };
    assert!(result.is_err());
    assert!(source.is_dir());
}
