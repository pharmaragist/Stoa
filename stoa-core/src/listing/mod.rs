use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::api::{CoreResult, Entry, EntryId, EntryKind, ListOptions, SortDirection, SortKey};

fn id_for_path(path: &Path) -> EntryId {
    let digest = blake3::hash(path.as_os_str().as_bytes());
    let bytes: [u8; 8] = digest.as_bytes()[..8]
        .try_into()
        .expect("blake3 digest holds eight bytes");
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

fn metadata_for(path: &Path) -> CoreResult<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(crate::error::classify_io(path, error)),
    }
}

fn make_entry(name: OsString, path: PathBuf, metadata: &std::fs::Metadata) -> Entry {
    Entry {
        id: id_for_path(&path),
        name,
        path,
        kind: kind_for(metadata),
        size: metadata.len(),
        modified: modified_seconds(metadata),
    }
}

fn modified_seconds(metadata: &std::fs::Metadata) -> i64 {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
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
}

fn compare_name_parts(
    a: &SortFields<'_>,
    b: &SortFields<'_>,
    direction: SortDirection,
) -> Ordering {
    a.folder
        .cmp(&b.folder)
        .then_with(|| {
            let order = a.name.as_bytes().cmp(b.name.as_bytes());
            match direction {
                SortDirection::Ascending => order,
                SortDirection::Descending => order.reverse(),
            }
        })
        .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        .then_with(|| {
            a.path
                .as_os_str()
                .as_bytes()
                .cmp(b.path.as_os_str().as_bytes())
        })
}

fn compare_fields(a: &SortFields<'_>, b: &SortFields<'_>, options: &ListOptions) -> Ordering {
    if options.sort_key == SortKey::Name {
        return compare_name_parts(a, b, options.sort_direction);
    }
    a.folder
        .cmp(&b.folder)
        .then_with(|| {
            let key_order = match options.sort_key {
                SortKey::Name => unreachable!(),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Modified => a.modified.cmp(&b.modified),
                SortKey::Kind => a.kind.cmp(&b.kind),
            };
            match options.sort_direction {
                SortDirection::Ascending => key_order,
                SortDirection::Descending => key_order.reverse(),
            }
        })
        .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        .then_with(|| {
            a.path
                .as_os_str()
                .as_bytes()
                .cmp(b.path.as_os_str().as_bytes())
        })
}

fn compare_entries(a: &Entry, b: &Entry, options: &ListOptions) -> Ordering {
    compare_fields(
        &SortFields {
            folder: folder_rank(a.kind),
            name: &a.name,
            path: &a.path,
            kind: a.kind,
            size: a.size,
            modified: a.modified,
        },
        &SortFields {
            folder: folder_rank(b.kind),
            name: &b.name,
            path: &b.path,
            kind: b.kind,
            size: b.size,
            modified: b.modified,
        },
        options,
    )
}

pub fn list(path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>> {
    let directory =
        std::fs::read_dir(path).map_err(|error| crate::error::classify_io(path, error))?;
    let mut entries = Vec::new();

    for item in directory {
        let item = item.map_err(|error| crate::error::classify_io(path, error))?;
        let name: OsString = item.file_name();
        if !options.show_hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }

        let entry_path: PathBuf = item.path();
        let Some(metadata) = metadata_for(&entry_path)? else {
            continue;
        };
        entries.push(make_entry(name, entry_path, &metadata));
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

    let needs_metadata = matches!(options.sort_key, SortKey::Size | SortKey::Modified);
    let mut keys = Vec::new();
    for item in directory {
        let item = item.map_err(|error| crate::error::classify_io(path, error))?;
        let name: OsString = item.file_name();
        if !options.show_hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }

        let entry_path: PathBuf = item.path();
        let (kind, size, modified, metadata) = if needs_metadata {
            let Some(metadata) = metadata_for(&entry_path)? else {
                continue;
            };
            (
                kind_for(&metadata),
                metadata.len(),
                modified_seconds(&metadata),
                Some(metadata),
            )
        } else {
            let kind = match item.file_type() {
                Ok(file_type) => kind_from_file_type(file_type),
                Err(_) => match metadata_for(&entry_path)? {
                    Some(metadata) => kind_for(&metadata),
                    None => continue,
                },
            };
            (kind, 0, 0, None)
        };
        keys.push(WindowKey {
            name,
            path: entry_path,
            kind,
            size,
            modified,
            metadata,
        });
    }

    keys.sort_by(|a, b| compare_fields(&a.fields(), &b.fields(), options));
    let mut entries = Vec::new();
    for key in keys.into_iter().skip(offset).take(limit) {
        let metadata = match key.metadata {
            Some(metadata) => metadata,
            None => match metadata_for(&key.path)? {
                Some(metadata) => metadata,
                None => continue,
            },
        };
        entries.push(make_entry(key.name, key.path, &metadata));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::os::unix::ffi::OsStringExt;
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
}
