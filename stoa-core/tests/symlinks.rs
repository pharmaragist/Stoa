use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use stoa_core::api::{Backend, EntryKind, ListOptions, Operation};
use stoa_core::local::LocalBackend;

mod common;

use common::{XdgDataHomeGuard, applied, call, list, plan, progress, write_file};

#[test]
fn copy_symlink_preserves_the_link() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let destination = temp.path().join("destination");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    write_file(&source.join("target.txt"), b"payload");
    symlink("target.txt", source.join("link.txt")).unwrap();

    let from = source.join("link.txt");
    let to = destination.join("link.txt");
    let backend = LocalBackend::new();
    let operation = Operation::Copy {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan symlink copy") else {
        return;
    };
    assert!(plan.conflicts.is_empty());

    let Some(token) = applied(&backend, &plan, "apply symlink copy") else {
        return;
    };
    assert!(token > 0);

    let metadata = fs::symlink_metadata(&to).unwrap();
    assert!(metadata.file_type().is_symlink());
    assert_eq!(fs::read_link(&to).unwrap(), PathBuf::from("target.txt"));
    assert_eq!(fs::read(source.join("target.txt")).unwrap(), b"payload");

    let options = ListOptions::default();
    let Some(entries) = list(&backend, &destination, &options, "list copied symlink") else {
        return;
    };
    let entry = entries
        .iter()
        .find(|entry| entry.name == OsString::from("link.txt"))
        .unwrap();
    assert_eq!(entry.kind, EntryKind::Symlink);
    assert_eq!(entry.path, to);
}

#[test]
fn move_symlink_preserves_the_link() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target.txt");
    let from = temp.path().join("link.txt");
    let to = temp.path().join("moved-link.txt");
    write_file(&target, b"payload");
    symlink("target.txt", &from).unwrap();

    let backend = LocalBackend::new();
    let operation = Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let Some(plan) = plan(&backend, &operation, "plan symlink move") else {
        return;
    };
    let Some(_token) = applied(&backend, &plan, "apply symlink move") else {
        return;
    };

    assert!(!from.exists());
    assert!(fs::symlink_metadata(&to).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_link(&to).unwrap(), PathBuf::from("target.txt"));
    assert_eq!(fs::read(&target).unwrap(), b"payload");
}

#[test]
fn delete_symlink_does_not_follow_it() {
    let temp = tempfile::tempdir().unwrap();
    let links = temp.path().join("links");
    fs::create_dir(&links).unwrap();
    let target = temp.path().join("target.txt");
    let link = links.join("link.txt");
    write_file(&target, b"payload");
    symlink("../target.txt", &link).unwrap();

    let backend = LocalBackend::new();
    let operation = Operation::Delete {
        paths: vec![link.clone()],
    };
    let Some(plan) = plan(&backend, &operation, "plan symlink delete") else {
        return;
    };
    let Some(_token) = applied(&backend, &plan, "apply symlink delete") else {
        return;
    };

    assert!(fs::symlink_metadata(&link).is_err());
    assert!(target.is_file());
    assert_eq!(fs::read(&target).unwrap(), b"payload");
}

#[test]
fn trash_symlink_does_not_follow_it() {
    let temp = tempfile::tempdir().unwrap();
    let links = temp.path().join("links");
    fs::create_dir(&links).unwrap();
    let target = temp.path().join("target.txt");
    let link = links.join("link.txt");
    write_file(&target, b"payload");
    symlink("../target.txt", &link).unwrap();
    let _xdg = XdgDataHomeGuard::set(temp.path());

    let backend = LocalBackend::new();
    let operation = Operation::Trash {
        paths: vec![link.clone()],
    };
    let Some(plan) = plan(&backend, &operation, "plan symlink trash") else {
        return;
    };
    let Some(_token) = applied(&backend, &plan, "apply symlink trash") else {
        return;
    };

    assert!(fs::symlink_metadata(&link).is_err());
    assert!(target.is_file());
    assert_eq!(fs::read(&target).unwrap(), b"payload");
}
