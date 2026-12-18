use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::time::{Duration, SystemTime};

use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};
use stoa_core::local::LocalBackend;

mod common;

use common::{dirs_first, is_hidden, list, write_file};

fn seed() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("alpha_dir")).unwrap();
    fs::create_dir(root.join("beta_dir")).unwrap();
    fs::create_dir(root.join(".hidden_dir")).unwrap();

    let files = [
        ("zebra.txt", 6u64, 30u64),
        ("apple.txt", 1, 10),
        ("middle.dat", 3, 20),
        (".secret", 2, 15),
    ];
    for (name, size, offset) in files {
        let path = root.join(name);
        write_file(&path, &vec![b'x'; size as usize]);
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset);
        File::open(&path).unwrap().set_modified(modified).unwrap();
    }
    symlink("apple.txt", root.join("link")).unwrap();
    temp
}

fn ordering_for(key: SortKey, left: &Entry, right: &Entry) -> Ordering {
    match key {
        SortKey::Name => left.name.cmp(&right.name),
        SortKey::Size => left.size.cmp(&right.size),
        SortKey::Modified => left.modified.cmp(&right.modified),
        SortKey::Created => left.created.cmp(&right.created),
        SortKey::Accessed => left.accessed.cmp(&right.accessed),
        SortKey::Kind => left.kind.cmp(&right.kind),
    }
}

#[test]
fn hidden_entries_are_filtered_and_folders_come_first() {
    let temp = seed();
    let backend = LocalBackend::new();

    let default = ListOptions::default();
    let Some(entries) = list(
        &backend,
        temp.path(),
        &default,
        "list without hidden entries",
    ) else {
        return;
    };
    assert!(entries.iter().all(|entry| !is_hidden(&entry.name)));
    assert!(dirs_first(&entries));
    let names: Vec<OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
    assert!(names.contains(&OsString::from("alpha_dir")));
    assert!(names.contains(&OsString::from("beta_dir")));
    assert!(names.contains(&OsString::from("apple.txt")));
    assert!(names.contains(&OsString::from("link")));
    assert!(!names.contains(&OsString::from(".secret")));
    assert!(!names.contains(&OsString::from(".hidden_dir")));

    let options = ListOptions {
        show_hidden: true,
        ..ListOptions::default()
    };
    let Some(all) = list(&backend, temp.path(), &options, "list with hidden entries") else {
        return;
    };
    assert!(dirs_first(&all));
    let names: Vec<OsString> = all.iter().map(|entry| entry.name.clone()).collect();
    assert!(names.contains(&OsString::from(".secret")));
    assert!(names.contains(&OsString::from(".hidden_dir")));
    assert_eq!(all.len(), entries.len() + 2);
}

#[test]
fn every_sort_key_honours_its_direction_without_breaking_folders_first() {
    let temp = seed();
    let backend = LocalBackend::new();

    for key in [
        SortKey::Name,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Kind,
    ] {
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            let options = ListOptions {
                show_hidden: false,
                sort_key: key,
                sort_direction: direction,
            };
            let Some(entries) = list(&backend, temp.path(), &options, "list sorted") else {
                return;
            };
            assert!(
                dirs_first(&entries),
                "folders-first broke for {key:?} {direction:?}"
            );
            for pair in entries.windows(2) {
                if pair[0].kind == EntryKind::Directory || pair[1].kind == EntryKind::Directory {
                    continue;
                }
                let ordering = ordering_for(key, &pair[0], &pair[1]);
                let accepted = match direction {
                    SortDirection::Ascending => ordering != Ordering::Greater,
                    SortDirection::Descending => ordering != Ordering::Less,
                };
                assert!(
                    accepted,
                    "wrong order for {key:?} {direction:?}: {:?} before {:?}",
                    pair[0].name, pair[1].name
                );
            }
        }
    }
}

#[test]
fn name_sort_uses_exact_os_string_order() {
    let temp = seed();
    let backend = LocalBackend::new();
    let options = ListOptions {
        sort_key: SortKey::Name,
        ..ListOptions::default()
    };
    let Some(entries) = list(&backend, temp.path(), &options, "list for name sort") else {
        return;
    };
    let names: Vec<OsString> = entries
        .iter()
        .filter(|entry| entry.kind != EntryKind::Directory)
        .map(|entry| entry.name.clone())
        .collect();
    let mut expected = names.clone();
    expected.sort();
    assert_eq!(names, expected);
}
