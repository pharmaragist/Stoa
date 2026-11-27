use std::cmp::Ordering;
use std::os::unix::ffi::OsStrExt;

use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};

use super::matching::filter_entries;

fn rank(entry: &Entry) -> u8 {
    match entry.kind {
        EntryKind::Directory => 0,
        _ => 1,
    }
}

fn name_order(a: &Entry, b: &Entry) -> Ordering {
    a.name.as_bytes().cmp(b.name.as_bytes())
}

fn path_order(a: &Entry, b: &Entry) -> Ordering {
    a.path
        .as_os_str()
        .as_bytes()
        .cmp(b.path.as_os_str().as_bytes())
}

pub fn order_entries(entries: &mut [Entry], options: &ListOptions) {
    entries.sort_by(|a, b| {
        let folders_first = rank(a).cmp(&rank(b));
        if folders_first != Ordering::Equal {
            return folders_first;
        }

        let by_key = match options.sort_key {
            SortKey::Name => name_order(a, b),
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Modified => a.modified.cmp(&b.modified),
            SortKey::Kind => a.kind.cmp(&b.kind),
        };
        let directed = match options.sort_direction {
            SortDirection::Ascending => by_key,
            SortDirection::Descending => by_key.reverse(),
        };
        directed
            .then_with(|| name_order(a, b))
            .then_with(|| path_order(a, b))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn filter_and_order(entries: &[Entry], query: &str, options: &ListOptions) -> Vec<Entry> {
    let mut result = filter_entries(entries, query);
    order_entries(&mut result, options);
    result
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};

    use super::filter_and_order;

    fn entry(name: &str, id: u64, kind: EntryKind, size: u64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind,
            size,
            modified: 0,
        }
    }

    #[test]
    fn folders_come_first_and_name_sort_is_case_sensitive() {
        let entries = vec![
            entry("zeta.txt", 1, EntryKind::File, 10),
            entry("Alpha", 2, EntryKind::Directory, 0),
            entry("beta.txt", 3, EntryKind::File, 5),
            entry("alpha_dir", 4, EntryKind::Directory, 0),
        ];
        let ordered = filter_and_order(&entries, "", &ListOptions::default());
        let names: Vec<_> = ordered
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Alpha", "alpha_dir", "beta.txt", "zeta.txt"]);
    }

    #[test]
    fn sort_key_and_direction_are_applied_within_kind() {
        let entries = vec![
            entry("small", 1, EntryKind::File, 1),
            entry("large", 2, EntryKind::File, 100),
            entry("medium", 3, EntryKind::File, 10),
        ];
        let options = ListOptions {
            sort_key: SortKey::Size,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let ordered = filter_and_order(&entries, "", &options);
        let names: Vec<_> = ordered
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["large", "medium", "small"]);
    }

    #[test]
    fn tie_break_is_stable_by_name_then_id() {
        let entries = vec![
            entry("same", 9, EntryKind::File, 1),
            entry("same", 2, EntryKind::File, 1),
        ];
        let ordered = filter_and_order(&entries, "", &ListOptions::default());
        assert_eq!(ordered[0].id, 2);
        assert_eq!(ordered[1].id, 9);
    }

    #[test]
    fn filtering_happens_before_ordering() {
        let entries = vec![
            entry("notes", 1, EntryKind::File, 1),
            entry("Other", 2, EntryKind::Directory, 0),
            entry("more notes", 3, EntryKind::File, 2),
        ];
        let ordered = filter_and_order(&entries, "notes", &ListOptions::default());
        let names: Vec<_> = ordered
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["more notes", "notes"]);
    }
}
