use std::fs;

use stoa_core::api::{Backend, INVALID_UNDO_TOKEN, Operation, UndoToken};
use stoa_core::local::LocalBackend;

mod common;

use common::{XdgDataHomeGuard, applied, call, plan, write_file};

fn apply(backend: &LocalBackend, operation: &Operation, label: &str) -> Option<UndoToken> {
    let plan = plan(backend, operation, label)?;
    applied(backend, &plan, label)
}

#[test]
fn undo_create_folder_removes_it() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("new-folder");
    let backend = LocalBackend::new();

    let operation = Operation::CreateFolder {
        path: folder.clone(),
    };
    let Some(token) = apply(&backend, &operation, "create folder for undo") else {
        return;
    };
    assert!(token > 0);
    assert!(folder.is_dir());

    let Some(result) = call("undo create folder", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert!(!folder.exists());
    assert!(backend.is_undo_empty());

    let Some(second) = call("undo create folder twice", || backend.undo(token)) else {
        return;
    };
    assert!(second.is_err());
}

#[test]
fn undo_rename_restores_the_original_path() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("old-name.txt");
    let to = temp.path().join("new-name.txt");
    write_file(&from, b"content");
    let backend = LocalBackend::new();

    let operation = Operation::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(token) = apply(&backend, &operation, "rename for undo") else {
        return;
    };
    assert!(token > 0);
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"content");

    let Some(result) = call("undo rename", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert_eq!(fs::read(&from).unwrap(), b"content");
    assert!(!to.exists());
    assert!(backend.is_undo_empty());
}

#[test]
fn undo_copy_removes_only_the_copy() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("source.txt");
    let to = temp.path().join("copy.txt");
    write_file(&from, b"content");
    let backend = LocalBackend::new();

    let operation = Operation::Copy {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(token) = apply(&backend, &operation, "copy for undo") else {
        return;
    };
    assert!(token > 0);
    assert_eq!(fs::read(&to).unwrap(), b"content");

    let Some(result) = call("undo copy", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert!(!to.exists());
    assert_eq!(fs::read(&from).unwrap(), b"content");
    assert!(backend.is_undo_empty());
}

#[test]
fn undo_move_restores_the_original_path() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("source.txt");
    let to = temp.path().join("moved.txt");
    write_file(&from, b"content");
    let backend = LocalBackend::new();

    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(token) = apply(&backend, &operation, "move for undo") else {
        return;
    };
    assert!(token > 0);
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"content");

    let Some(result) = call("undo move", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert_eq!(fs::read(&from).unwrap(), b"content");
    assert!(!to.exists());
    assert!(backend.is_undo_empty());
}

#[test]
fn undo_trash_restores_the_original_path() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("trashed.txt");
    write_file(&path, b"content");
    let _xdg = XdgDataHomeGuard::set(temp.path());
    let backend = LocalBackend::new();

    let operation = Operation::Trash {
        paths: vec![path.clone()],
    };
    let Some(token) = apply(&backend, &operation, "trash for undo") else {
        return;
    };
    assert!(token > 0);
    assert!(!path.exists());

    let info_dir = temp.path().join("Trash/info");
    let info_before = fs::read_dir(&info_dir)
        .ok()
        .map(|entries| entries.count())
        .unwrap_or(0);
    if info_before == 0 {
        eprintln!("SKIP trashinfo: this trash setup created no .trashinfo file");
    }

    let Some(result) = call("undo trash", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_ok());
    assert_eq!(fs::read(&path).unwrap(), b"content");
    assert!(backend.is_undo_empty());

    if info_before > 0 {
        let remaining = fs::read_dir(&info_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| entry.extension().is_some_and(|ext| ext == "trashinfo"))
            .count();
        assert_eq!(remaining, 0, "undo left a .trashinfo behind");
    }
}

#[test]
fn permanent_delete_is_not_undoable() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deleted.txt");
    write_file(&path, b"content");
    let backend = LocalBackend::new();

    let operation = Operation::Delete {
        paths: vec![path.clone()],
    };
    let Some(token) = apply(&backend, &operation, "permanent delete") else {
        return;
    };
    assert_eq!(token, 0);
    assert!(!path.exists());
    assert!(backend.is_undo_empty());

    let Some(result) = call("undo permanent delete", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_err());
}

#[test]
fn undo_with_a_conflicting_external_change_changes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let from = temp.path().join("source.txt");
    let to = temp.path().join("destination.txt");
    write_file(&from, b"original");
    let backend = LocalBackend::new();

    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(token) = apply(&backend, &operation, "move before conflicting undo") else {
        return;
    };
    write_file(&from, b"external");

    let Some(result) = call("undo with conflict", || backend.undo(token)) else {
        return;
    };
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"external");
    assert_eq!(fs::read(&to).unwrap(), b"original");

    fs::remove_file(&from).unwrap();
    let Some(retry) = call("retry undo after conflict cleared", || backend.undo(token)) else {
        return;
    };
    assert!(retry.is_ok());
    assert_eq!(fs::read(&from).unwrap(), b"original");
    assert!(!to.exists());
}

#[test]
fn invalid_undo_token_is_rejected() {
    let backend = LocalBackend::new();
    let Some(result) = call("undo invalid token", || backend.undo(INVALID_UNDO_TOKEN)) else {
        return;
    };
    assert!(result.is_err());
}

#[test]
fn undo_is_lifo_only_and_stale_tokens_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    write_file(&first, b"one");
    write_file(&second, b"two");
    let backend = LocalBackend::new();

    let first_op = Operation::Rename {
        from: first.clone(),
        to: temp.path().join("first-renamed.txt"),
    };
    let second_op = Operation::Rename {
        from: second.clone(),
        to: temp.path().join("second-renamed.txt"),
    };
    let Some(first_token) = apply(&backend, &first_op, "first rename for LIFO undo") else {
        return;
    };
    let Some(second_token) = apply(&backend, &second_op, "second rename for LIFO undo") else {
        return;
    };
    assert!(second_token > first_token);

    let Some(stale) = call("undo stale token", || backend.undo(first_token)) else {
        return;
    };
    assert!(stale.is_err());
    assert!(temp.path().join("first-renamed.txt").exists());
    assert!(temp.path().join("second-renamed.txt").exists());

    let Some(latest) = call("undo newest token", || backend.undo(second_token)) else {
        return;
    };
    assert!(latest.is_ok());
    assert_eq!(fs::read(&second).unwrap(), b"two");

    let Some(oldest) = call("undo oldest token after newest", || {
        backend.undo(first_token)
    }) else {
        return;
    };
    assert!(oldest.is_ok());
    assert_eq!(fs::read(&first).unwrap(), b"one");
    assert!(backend.is_undo_empty());
}
