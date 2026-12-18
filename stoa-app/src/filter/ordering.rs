use stoa_core::api::{Entry, ListOptions};
use stoa_core::listing::compare_entries;

use super::matching::filter_entries;

pub fn order_entries(entries: &mut [Entry], options: &ListOptions) {
    entries.sort_by(|a, b| compare_entries(a, b, options).then_with(|| a.id.cmp(&b.id)));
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

    use super::{filter_and_order, order_entries};

    fn entry(name: &str, id: u64, kind: EntryKind, size: u64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind,
            link_target: None,
            size,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    fn names(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect()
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

    #[test]
    fn empty_inputs_and_empty_results_are_safe() {
        let options = ListOptions::default();
        let mut empty: [Entry; 0] = [];
        order_entries(&mut empty, &options);
        assert!(empty.is_empty());
        assert!(filter_and_order(&[], "", &options).is_empty());
        assert!(filter_and_order(&[], "missing", &options).is_empty());

        let entries = vec![entry("alpha", 1, EntryKind::File, 1)];
        assert!(filter_and_order(&entries, "not present", &options).is_empty());
    }

    #[test]
    fn every_sort_key_handles_empty_and_duplicate_ids() {
        for sort_key in SortKey::ALL {
            for sort_direction in [SortDirection::Ascending, SortDirection::Descending] {
                let options = ListOptions {
                    sort_key,
                    sort_direction,
                    ..ListOptions::default()
                };
                assert!(filter_and_order(&[], "", &options).is_empty());

                let entries = vec![
                    entry("dup", 5, EntryKind::File, 1),
                    entry("dup", 5, EntryKind::File, 1),
                ];
                let ordered = filter_and_order(&entries, "", &options);
                assert_eq!(ordered.len(), 2);
                assert!(ordered.iter().all(|item| item.id == 5));
            }
        }
    }

    #[test]
    fn duplicate_ids_are_ordered_deterministically_by_path_then_stably() {
        let entries = vec![
            entry("b", 7, EntryKind::File, 1),
            entry("a", 7, EntryKind::File, 1),
            entry("a", 7, EntryKind::File, 2),
        ];
        let options = ListOptions::default();
        let mut first = entries.clone();
        order_entries(&mut first, &options);
        for _ in 0..8 {
            let mut again = entries.clone();
            order_entries(&mut again, &options);
            assert_eq!(first, again);
        }
        // Identical id/name/path entries are exact ties; the stable sort keeps
        // their input order instead of inventing an identity-based position.
        assert_eq!(names(&first), ["a", "a", "b"]);
        assert_eq!(first[0].size, 1);
        assert_eq!(first[1].size, 2);
    }

    #[test]
    fn sparse_and_extreme_ids_are_values_not_positions() {
        let entries = vec![
            entry("z", u64::MAX, EntryKind::File, 1),
            entry("y", u32::MAX as u64, EntryKind::File, 1),
            entry("x", 0, EntryKind::File, 1),
        ];
        let ordered = filter_and_order(&entries, "", &ListOptions::default());
        assert_eq!(names(&ordered), ["x", "y", "z"]);
    }

    #[test]
    fn filtering_then_ordering_matches_ordering_then_filtering() {
        let entries = vec![
            entry("keep-c", 30, EntryKind::File, 3),
            entry("skip-a", 10, EntryKind::Directory, 0),
            entry("keep-b", 20, EntryKind::File, 2),
        ];
        for sort_key in SortKey::ALL {
            for sort_direction in [SortDirection::Ascending, SortDirection::Descending] {
                let options = ListOptions {
                    sort_key,
                    sort_direction,
                    ..ListOptions::default()
                };
                let mut ordered_all = entries.clone();
                order_entries(&mut ordered_all, &options);
                let expected: Vec<_> = ordered_all
                    .into_iter()
                    .filter(|item| item.name.to_string_lossy().contains("keep"))
                    .collect();
                assert_eq!(filter_and_order(&entries, "keep", &options), expected);
            }
        }
    }
}
