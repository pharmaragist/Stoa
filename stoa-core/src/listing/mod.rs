use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::api::{CoreResult, Entry, EntryId, EntryKind, ListOptions, SortDirection, SortKey};

fn id_for_path(path: &Path) -> EntryId {
    let digest = blake3::hash(path.as_os_str().as_bytes());
    let bytes: [u8; 8] = digest.as_bytes()[..8].try_into().unwrap_or([0; 8]);
    u64::from_le_bytes(bytes)
}

fn kind_from_file_type(file_type: std::fs::FileType) -> EntryKind {
    if file_type.is_symlink() {
        EntryKind::Symlink
    } else if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

fn kind_for(metadata: &std::fs::Metadata) -> EntryKind {
    kind_from_file_type(metadata.file_type())
}

/// Listing is best effort: an entry can vanish or become unreadable between
/// `read_dir` and the stat that describes it. Such entries stay in the listing
/// with the type `read_dir` reported and zero size, so pages never shrink.
fn metadata_for(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path).ok()
}

fn make_entry_fields(
    name: OsString,
    path: PathBuf,
    kind: EntryKind,
    link_target: Option<EntryKind>,
    size: u64,
    modified: i64,
    created: i64,
    accessed: i64,
) -> Entry {
    Entry {
        id: id_for_path(&path),
        name,
        path,
        kind,
        link_target,
        size,
        modified,
        created,
        accessed,
    }
}

/// Resolves a symlink's target kind during listing. Only symlinks pay for the
/// extra stat; a broken link keeps `None` and renders as a plain symlink.
fn link_target_for(path: &Path, kind: EntryKind) -> Option<EntryKind> {
    (kind == EntryKind::Symlink)
        .then(|| std::fs::metadata(path).ok().map(|metadata| kind_for(&metadata)))
        .flatten()
}

fn make_entry(name: OsString, path: PathBuf, metadata: &std::fs::Metadata) -> Entry {
    let kind = kind_for(metadata);
    let link_target = link_target_for(&path, kind);
    make_entry_fields(
        name,
        path,
        kind,
        link_target,
        metadata.len(),
        time_seconds(metadata.modified()),
        time_seconds(metadata.created()),
        time_seconds(metadata.accessed()),
    )
}

fn fallback_entry(name: OsString, path: PathBuf, file_type: Option<std::fs::FileType>) -> Entry {
    let kind = file_type
        .map(kind_from_file_type)
        .unwrap_or(EntryKind::Other);
    make_entry_fields(name, path, kind, None, 0, 0, 0, 0)
}

fn time_seconds(time: std::io::Result<std::time::SystemTime>) -> i64 {
    match time {
        Ok(time) => match time.duration_since(UNIX_EPOCH) {
            Ok(duration) => i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
            Err(error) => -i64::try_from(error.duration().as_secs()).unwrap_or(i64::MAX),
        },
        Err(_) => 0,
    }
}

fn folder_rank(kind: EntryKind) -> u8 {
    if kind == EntryKind::Directory { 0 } else { 1 }
}

struct SortFields<'a> {
    folder: u8,
    name: &'a OsStr,
    path: &'a Path,
    kind: EntryKind,
    size: u64,
    modified: i64,
    created: i64,
    accessed: i64,
}

fn compare_fields(a: &SortFields<'_>, b: &SortFields<'_>, options: &ListOptions) -> Ordering {
    let key_order = match options.sort_key {
        SortKey::Name => a.name.as_bytes().cmp(b.name.as_bytes()),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Created => a.created.cmp(&b.created),
        SortKey::Accessed => a.accessed.cmp(&b.accessed),
        SortKey::Kind => a.kind.cmp(&b.kind),
    };
    let key_order = match options.sort_direction {
        SortDirection::Ascending => key_order,
        SortDirection::Descending => key_order.reverse(),
    };

    a.folder
        .cmp(&b.folder)
        .then(key_order)
        .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        .then_with(|| {
            a.path
                .as_os_str()
                .as_bytes()
                .cmp(b.path.as_os_str().as_bytes())
        })
}

/// The single ordering used by both directory listings and filtered results.
pub fn compare_entries(a: &Entry, b: &Entry, options: &ListOptions) -> Ordering {
    compare_fields(
        &SortFields {
            folder: folder_rank(a.kind),
            name: &a.name,
            path: &a.path,
            kind: a.kind,
            size: a.size,
            modified: a.modified,
            created: a.created,
            accessed: a.accessed,
        },
        &SortFields {
            folder: folder_rank(b.kind),
            name: &b.name,
            path: &b.path,
            kind: b.kind,
            size: b.size,
            modified: b.modified,
            created: b.created,
            accessed: b.accessed,
        },
        options,
    )
}

pub fn list(path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>> {
    let directory =
        std::fs::read_dir(path).map_err(|error| crate::error::classify_io(path, error))?;
    let mut entries = Vec::new();

    for item in directory {
        let Ok(item) = item else {
            continue;
        };
        let name: OsString = item.file_name();
        if !options.show_hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }

        let entry_path: PathBuf = item.path();
        match metadata_for(&entry_path) {
            Some(metadata) => entries.push(make_entry(name, entry_path, &metadata)),
            None => {
                let file_type = item.file_type().ok();
                entries.push(fallback_entry(name, entry_path, file_type));
            }
        }
    }

    entries.sort_by(|a, b| compare_entries(a, b, options));
    Ok(entries)
}

struct WindowKey {
    name: OsString,
    path: PathBuf,
    kind: EntryKind,
    size: u64,
    modified: i64,
    created: i64,
    accessed: i64,
    metadata: Option<std::fs::Metadata>,
}

impl WindowKey {
    fn fields(&self) -> SortFields<'_> {
        SortFields {
            folder: folder_rank(self.kind),
            name: &self.name,
            path: &self.path,
            kind: self.kind,
            size: self.size,
            modified: self.modified,
            created: self.created,
            accessed: self.accessed,
        }
    }
}

pub fn list_window(
    path: &Path,
    options: &ListOptions,
    offset: usize,
    limit: usize,
) -> CoreResult<Vec<Entry>> {
    let directory =
        std::fs::read_dir(path).map_err(|error| crate::error::classify_io(path, error))?;
    if limit == 0 {
        return Ok(Vec::new());
    }

    let needs_metadata = matches!(
        options.sort_key,
        SortKey::Size | SortKey::Modified | SortKey::Created | SortKey::Accessed
    );
    let mut keys = Vec::new();
    for item in directory {
        let Ok(item) = item else {
            continue;
        };
        let name: OsString = item.file_name();
        if !options.show_hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }

        let entry_path: PathBuf = item.path();
        let file_type = item.file_type().ok();
        let (kind, size, modified, created, accessed, metadata) = if needs_metadata {
            match metadata_for(&entry_path) {
                Some(metadata) => (
                    kind_for(&metadata),
                    metadata.len(),
                    time_seconds(metadata.modified()),
                    time_seconds(metadata.created()),
                    time_seconds(metadata.accessed()),
                    Some(metadata),
                ),
                None => {
                    let kind = file_type
                        .map(kind_from_file_type)
                        .unwrap_or(EntryKind::Other);
                    (kind, 0, 0, 0, 0, None)
                }
            }
        } else {
            let kind = match file_type {
                Some(file_type) => kind_from_file_type(file_type),
                None => match metadata_for(&entry_path) {
                    Some(metadata) => kind_for(&metadata),
                    None => EntryKind::Other,
                },
            };
            (kind, 0, 0, 0, 0, None)
        };
        keys.push(WindowKey {
            name,
            path: entry_path,
            kind,
            size,
            modified,
            created,
            accessed,
            metadata,
        });
    }

    keys.sort_by(|a, b| compare_fields(&a.fields(), &b.fields(), options));
    let mut entries = Vec::new();
    for key in keys.into_iter().skip(offset).take(limit) {
        match key.metadata {
            Some(metadata) => entries.push(make_entry(key.name, key.path, &metadata)),
            None => match metadata_for(&key.path) {
                Some(metadata) => entries.push(make_entry(key.name, key.path, &metadata)),
                None => entries.push(make_entry_fields(
                    key.name,
                    key.path,
                    key.kind,
                    None,
                    key.size,
                    key.modified,
                    key.created,
                    key.accessed,
                )),
            },
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions, Permissions};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::api::CoreError;

    fn options() -> ListOptions {
        ListOptions::default()
    }

    fn assert_window_matches(path: &Path, options: &ListOptions, offset: usize, limit: usize) {
        let expected: Vec<Entry> = list(path, options)
            .unwrap()
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect();
        let actual = list_window(path, options, offset, limit).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn ids_are_derived_from_full_path_bytes_and_stable_across_sorts() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(root.path().join("same"), b"x").unwrap();
        fs::write(other.path().join("same"), b"x").unwrap();

        let ascending = list(root.path(), &options()).unwrap();
        let descending = list(
            root.path(),
            &ListOptions {
                sort_direction: SortDirection::Descending,
                ..ListOptions::default()
            },
        )
        .unwrap();
        let same = ascending
            .iter()
            .find(|entry| entry.name == "same")
            .unwrap()
            .id;
        let same_after_sort = descending
            .iter()
            .find(|entry| entry.name == "same")
            .unwrap()
            .id;
        let other_id = list(other.path(), &options()).unwrap()[0].id;

        assert_eq!(same, id_for_path(&root.path().join("same")));
        assert_eq!(same, same_after_sort);
        assert_ne!(same, other_id);
    }

    #[test]
    fn listing_hides_dotfiles_and_reports_special_kinds() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(".hidden"), b"secret").unwrap();
        fs::write(root.path().join("visible"), b"data").unwrap();
        std::os::unix::fs::symlink(root.path().join("visible"), root.path().join("link")).unwrap();
        let socket_path = root.path().join("socket");
        let _socket = UnixListener::bind(&socket_path).unwrap();

        let hidden = list(root.path(), &options()).unwrap();
        assert_eq!(hidden.len(), 3);
        assert!(
            hidden
                .iter()
                .all(|entry| !entry.name.as_bytes().starts_with(b"."))
        );

        let shown = list(
            root.path(),
            &ListOptions {
                show_hidden: true,
                ..ListOptions::default()
            },
        )
        .unwrap();
        let kinds: Vec<_> = shown
            .iter()
            .map(|entry| (&entry.name, entry.kind))
            .collect();
        assert!(kinds.contains(&(&OsString::from("link"), EntryKind::Symlink)));
        assert!(kinds.contains(&(&OsString::from("socket"), EntryKind::Other)));
        assert!(kinds.contains(&(&OsString::from("visible"), EntryKind::File)));
        assert!(kinds.contains(&(&OsString::from(".hidden"), EntryKind::File)));

        let link = shown.iter().find(|entry| entry.name == "link").unwrap();
        assert_eq!(link.path, root.path().join("link"));
    }

    #[test]
    fn sorting_puts_folders_first_and_honors_key_and_direction() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("zebra")).unwrap();
        fs::write(root.path().join("big"), b"x").unwrap();
        fs::write(root.path().join("small"), b"longer").unwrap();
        let file = OpenOptions::new()
            .write(true)
            .open(root.path().join("big"))
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100))
            .unwrap();
        drop(file);
        let file = OpenOptions::new()
            .write(true)
            .open(root.path().join("small"))
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000))
            .unwrap();
        drop(file);

        let by_name = list(root.path(), &options()).unwrap();
        let names: Vec<_> = by_name
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["zebra", "big", "small"]);

        let by_size = list(
            root.path(),
            &ListOptions {
                sort_key: SortKey::Size,
                sort_direction: SortDirection::Descending,
                ..ListOptions::default()
            },
        )
        .unwrap();
        let names: Vec<_> = by_size
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["zebra", "small", "big"]);

        let by_modified = list(
            root.path(),
            &ListOptions {
                sort_key: SortKey::Modified,
                sort_direction: SortDirection::Descending,
                ..ListOptions::default()
            },
        )
        .unwrap();
        let names: Vec<_> = by_modified
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["zebra", "big", "small"]);
    }

    #[test]
    fn modified_is_unix_seconds_and_names_stay_lossless() {
        let root = tempfile::tempdir().unwrap();
        let raw_name = OsString::from_vec(vec![b'r', b'a', b'w', 0xff, b'!']);
        let path = root.path().join(&raw_name);
        fs::write(&path, b"x").unwrap();
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        drop(file);

        let entries = list(root.path(), &options()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, raw_name);
        assert_eq!(entries[0].path, path);
        assert_eq!(entries[0].modified, 1_700_000_000);
    }

    #[test]
    fn missing_directory_returns_typed_error() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("absent");
        assert!(matches!(
            list(&missing, &options()),
            Err(CoreError::NotFound(path)) if path == missing
        ));
    }

    #[test]
    fn window_matches_list_slice_for_every_sort_key() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("folder_a")).unwrap();
        fs::create_dir(root.path().join("folder_z")).unwrap();
        fs::write(root.path().join("a.txt"), b"one").unwrap();
        fs::write(root.path().join("b.txt"), b"longer content").unwrap();
        fs::write(root.path().join(".hidden"), b"secret").unwrap();
        std::os::unix::fs::symlink(root.path().join("a.txt"), root.path().join("link")).unwrap();
        let socket_path = root.path().join("socket");
        let _socket = UnixListener::bind(&socket_path).unwrap();
        let raw_name = OsString::from_vec(vec![b'r', b'a', b'w', 0xff, b'!']);
        fs::write(root.path().join(&raw_name), b"raw").unwrap();

        let name_asc = options();
        let name_desc = ListOptions {
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let hidden_desc = ListOptions {
            show_hidden: true,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let by_size = ListOptions {
            sort_key: SortKey::Size,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let by_modified = ListOptions {
            sort_key: SortKey::Modified,
            ..ListOptions::default()
        };
        let by_kind = ListOptions {
            sort_key: SortKey::Kind,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };

        for (current, offset, limit) in [
            (&name_asc, 0, 4),
            (&name_asc, 2, 3),
            (&name_asc, 99, 5),
            (&name_asc, 0, 0),
            (&name_desc, 1, 5),
            (&hidden_desc, 0, 6),
            (&by_size, 0, 5),
            (&by_size, 3, 2),
            (&by_modified, 1, 4),
            (&by_kind, 0, 7),
        ] {
            assert_window_matches(root.path(), current, offset, limit);
        }
    }

    #[test]
    fn window_honors_folders_first_descending_names_and_hidden_filter() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("zdir")).unwrap();
        fs::write(root.path().join("afile"), b"a").unwrap();
        fs::write(root.path().join("bfile"), b"b").unwrap();
        fs::write(root.path().join(".hidden"), b"hidden").unwrap();

        let descending = ListOptions {
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let window = list_window(root.path(), &descending, 0, 3).unwrap();
        let names: Vec<_> = window
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["zdir", "bfile", "afile"]);
        assert!(window[0].kind == EntryKind::Directory);
        assert!(
            list_window(root.path(), &descending, 3, 3)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn window_preserves_non_utf8_names_and_typed_errors() {
        let root = tempfile::tempdir().unwrap();
        let raw_name = OsString::from_vec(vec![b'r', b'a', b'w', 0xff, b'!']);
        fs::write(root.path().join(&raw_name), b"x").unwrap();

        let window = list_window(root.path(), &options(), 0, 1).unwrap();
        assert_eq!(window.len(), 1);
        assert_eq!(window[0].name, raw_name);
        assert_eq!(window[0].path, root.path().join(&raw_name));

        let missing = root.path().join("absent");
        assert!(matches!(
            list_window(&missing, &options(), 0, 1),
            Err(CoreError::NotFound(path)) if path == missing
        ));
    }

    fn odd_name() -> OsString {
        OsString::from_vec(vec![b'o', b'd', b'd', 0xff, b'\n', b'x'])
    }

    fn hidden_odd_name() -> OsString {
        OsString::from_vec(vec![b'.', 0xfe, b'h', b'i', b'd', b'd', b'e', b'n'])
    }

    fn raw_names(entries: &[Entry]) -> Vec<Vec<u8>> {
        entries
            .iter()
            .map(|entry| entry.name.as_os_str().as_bytes().to_vec())
            .collect()
    }

    #[test]
    fn odd_names_are_filtered_sorted_and_windowed_losslessly() {
        let root = tempfile::tempdir().unwrap();
        let odd = odd_name();
        let hidden = hidden_odd_name();
        fs::create_dir(root.path().join("folder")).unwrap();
        fs::write(root.path().join(&odd), b"odd").unwrap();
        fs::write(root.path().join(&hidden), b"hidden").unwrap();

        let shown = list(root.path(), &options()).unwrap();
        assert_eq!(
            raw_names(&shown),
            vec![b"folder".to_vec(), odd.as_bytes().to_vec()]
        );
        assert_eq!(shown[1].path, root.path().join(&odd));
        assert_eq!(shown[1].id, id_for_path(&root.path().join(&odd)));

        let all = list(
            root.path(),
            &ListOptions {
                show_hidden: true,
                ..ListOptions::default()
            },
        )
        .unwrap();
        assert!(raw_names(&all).contains(&hidden.as_bytes().to_vec()));

        assert_window_matches(root.path(), &options(), 0, 2);
        assert_eq!(list_window(root.path(), &options(), 0, 2).unwrap(), shown);
    }

    #[test]
    fn comparator_is_total_for_odd_names_and_every_sort_key() {
        let first = odd_name();
        let second = OsString::from_vec(vec![b'o', b'd', b'd', 0x01, b'x']);
        let a = Entry {
            id: 1,
            name: first.clone(),
            path: PathBuf::from("a").join(&first),
            kind: EntryKind::File,
            link_target: None,
            size: 10,
            modified: -5,
            created: -5,
            accessed: -5,
        };
        let b = Entry {
            id: 2,
            name: second.clone(),
            path: PathBuf::from("b").join(&second),
            kind: EntryKind::File,
            link_target: None,
            size: 10,
            modified: -5,
            created: -5,
            accessed: -5,
        };
        let c = Entry {
            id: 3,
            name: first.clone(),
            path: PathBuf::from("c").join(&first),
            kind: EntryKind::Directory,
            link_target: None,
            size: 99,
            modified: 99,
            created: 99,
            accessed: 99,
        };

        for sort_key in SortKey::ALL {
            for sort_direction in [SortDirection::Ascending, SortDirection::Descending] {
                let current = ListOptions {
                    sort_key,
                    sort_direction,
                    ..ListOptions::default()
                };
                assert_eq!(compare_entries(&a, &a, &current), Ordering::Equal);
                assert_eq!(
                    compare_entries(&a, &b, &current),
                    compare_entries(&b, &a, &current).reverse()
                );
                assert_eq!(
                    compare_entries(&a, &c, &current),
                    compare_entries(&c, &a, &current).reverse()
                );
            }
        }
    }

    #[test]
    fn vanished_and_unreadable_entries_do_not_fail_the_listing() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("keep"), b"x").unwrap();
        assert!(metadata_for(&root.path().join("gone")).is_none());

        let locked = root.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("inside"), b"x").unwrap();
        let original = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, Permissions::from_mode(0o000)).unwrap();
        let locked_is_effective = fs::read_dir(&locked).is_err();
        if locked_is_effective {
            assert!(metadata_for(&locked.join("inside")).is_none());
        }
        fs::set_permissions(&locked, original).unwrap();

        let names = raw_names(&list(root.path(), &options()).unwrap());
        assert!(names.contains(&b"keep".to_vec()));
        assert!(names.contains(&b"locked".to_vec()));
        assert!(!names.contains(&b"gone".to_vec()));
        assert_window_matches(root.path(), &options(), 0, 8);
    }

    #[test]
    fn pre_epoch_metadata_is_reported_without_wrapping() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("old");
        fs::write(&path, b"x").unwrap();
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        let adjusted = file
            .set_modified(SystemTime::UNIX_EPOCH - Duration::from_secs(9))
            .is_ok();
        drop(file);
        if adjusted {
            let entries = list(root.path(), &options()).unwrap();
            assert!(entries[0].modified < 0);
            assert_window_matches(root.path(), &options(), 0, 1);
        }
    }
}
