use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use stoa_core::api::{Entry, EntryId, ListOptions};
use stoa_core::listing::compare_entries;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EntryKey {
    pub id: EntryId,
    pub path: PathBuf,
}

impl EntryKey {
    pub fn new(id: EntryId, path: PathBuf) -> Self {
        Self { id, path }
    }

    pub fn from_entry(entry: &Entry) -> Self {
        Self::new(entry.id, entry.path.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    keys: HashSet<EntryKey>,
    anchor: Option<EntryKey>,
    focus: Option<EntryKey>,
    focus_index: Option<usize>,
    focus_prev: Option<EntryKey>,
    focus_next: Option<EntryKey>,
    /// Bumped by listing-wide rebuilds whose key changes are not visible in
    /// `len`/`focus_index`, so hosts never miss a republish after a relist.
    key_revision: u64,
}

/// Cheap identity of the observable selection. Hosts compare this before
/// cloning any keys or entries; it is O(1) even for a 100k-entry selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionMark {
    len: usize,
    focus_index: Option<usize>,
    key_revision: u64,
}

impl Selection {
    pub fn mark(&self) -> SelectionMark {
        SelectionMark {
            len: self.keys.len(),
            focus_index: self.focus_index,
            key_revision: self.key_revision,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn contains(&self, key: &EntryKey) -> bool {
        self.keys.contains(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &EntryKey> {
        self.keys.iter()
    }

    pub fn focused(&self) -> Option<&EntryKey> {
        self.focus.as_ref()
    }

    pub fn focus_index(&self) -> Option<usize> {
        self.focus_index
    }

    pub fn anchor(&self) -> Option<&EntryKey> {
        self.anchor.as_ref()
    }

    pub fn selected_entries(&self, entries: &[Entry]) -> Vec<Entry> {
        entries
            .iter()
            .filter(|entry| self.keys.contains(&EntryKey::from_entry(entry)))
            .cloned()
            .collect()
    }

    pub fn set_focus(&mut self, entries: &[Entry], index: usize) {
        let index = Self::clamp_index(entries, index);
        self.focus = index.and_then(|ix| Self::key_at(entries, ix));
        self.focus_index = index;
        self.update_neighbors(entries, index);
    }

    pub fn move_by(&mut self, entries: &[Entry], delta: isize, extend: bool) {
        let Some(last) = entries.len().checked_sub(1) else {
            return;
        };
        let current = self.focus_index.filter(|ix| *ix <= last).unwrap_or(0);
        let next = if delta >= 0 {
            current.saturating_add(delta as usize).min(last)
        } else {
            current.saturating_sub(delta.unsigned_abs())
        };
        self.move_to(entries, next, extend);
    }

    pub fn move_to(&mut self, entries: &[Entry], index: usize, extend: bool) {
        let Some(index) = Self::clamp_index(entries, index) else {
            return;
        };
        let Some(key) = Self::key_at(entries, index) else {
            return;
        };
        if extend {
            let anchor = self
                .anchor
                .clone()
                .or_else(|| self.focus.clone())
                .unwrap_or_else(|| key.clone());
            let start = Self::resolve_index(&anchor, entries).unwrap_or(index);
            self.select_range(entries, start, index);
        } else {
            self.keys.clear();
            self.keys.insert(key.clone());
            self.anchor = Some(key.clone());
        }
        self.focus = Some(key);
        self.focus_index = Some(index);
        self.update_neighbors(entries, Some(index));
    }

    pub fn click_at(&mut self, entries: &[Entry], index: usize, toggle: bool, extend: bool) {
        let Some(index) = Self::clamp_index(entries, index) else {
            return;
        };
        let Some(key) = Self::key_at(entries, index) else {
            return;
        };
        if extend {
            let anchor = self
                .anchor
                .clone()
                .or_else(|| self.focus.clone())
                .unwrap_or_else(|| key.clone());
            let start = Self::resolve_index(&anchor, entries).unwrap_or(index);
            self.select_range(entries, start, index);
            self.focus = Some(key);
            self.focus_index = Some(index);
            self.update_neighbors(entries, Some(index));
            return;
        }
        if toggle {
            if !self.keys.remove(&key) {
                self.keys.insert(key.clone());
            }
            self.focus = Some(key.clone());
            self.focus_index = Some(index);
            self.anchor = Some(key);
            self.update_neighbors(entries, Some(index));
            return;
        }
        self.move_to(entries, index, false);
    }

    pub fn select_all(&mut self, entries: &[Entry]) {
        self.keys = entries
            .iter()
            .map(EntryKey::from_entry)
            .collect::<HashSet<_>>();
        let index = self
            .focus
            .as_ref()
            .and_then(|key| Self::resolve_index(key, entries))
            .or_else(|| self.focus_index.filter(|ix| *ix < entries.len()))
            .or_else(|| Self::clamp_index(entries, 0));
        self.focus = index.and_then(|ix| Self::key_at(entries, ix));
        self.focus_index = index;
        if self.anchor.is_none() {
            self.anchor = self.focus.clone();
        }
        self.update_neighbors(entries, index);
    }

    pub fn clear_selection(&mut self) {
        self.keys.clear();
        self.anchor = None;
    }

    /// Replaces (or extends) the selection with exactly the given indices.
    /// Indices need not be contiguous: a band over a grid selects the tiles it
    /// touches, not every index between the first and last tile.
    pub fn select_indices(&mut self, entries: &[Entry], indices: &[usize], additive: bool) {
        if !additive {
            self.keys.clear();
            self.anchor = None;
        }
        let mut first = None;
        let mut last = None;
        for &index in indices {
            let Some(entry) = entries.get(index) else {
                continue;
            };
            let key = EntryKey::from_entry(entry);
            if first.is_none() {
                first = Some(key.clone());
            }
            self.keys.insert(key.clone());
            last = Some((key, index));
        }
        let Some((focus, focus_index)) = last else {
            return;
        };
        if self.anchor.is_none() {
            self.anchor = first;
        }
        self.focus = Some(focus);
        self.focus_index = Some(focus_index);
        self.update_neighbors(entries, Some(focus_index));
    }

    /// Restores an ordered set of exact keys in one pass. The last restorable
    /// key becomes the focus, matching repeated toggle clicks without one
    /// notification per key.
    pub fn restore_keys(&mut self, entries: &[Entry], keys: Vec<EntryKey>) {
        self.key_revision = self.key_revision.wrapping_add(1);
        self.keys.clear();
        self.anchor = None;
        self.focus = None;
        self.focus_index = None;
        let mut last = None;
        for key in keys {
            let Some(index) = Self::resolve_index(&key, entries) else {
                continue;
            };
            self.keys.insert(key.clone());
            last = Some((key, index));
        }
        if let Some((key, index)) = last {
            self.anchor = Some(key.clone());
            self.focus = Some(key);
            self.focus_index = Some(index);
        }
        self.update_neighbors(entries, self.focus_index);
    }

    pub fn reconcile(&mut self, entries: &[Entry]) {
        self.key_revision = self.key_revision.wrapping_add(1);
        if self.is_empty() && self.anchor.is_none() && self.focus.is_none() {
            // Nothing to re-resolve; still keep the focus index in bounds so a
            // later arrow key starts from a valid row.
            self.focus_index = Self::clamp_index(entries, self.focus_index.unwrap_or(0));
            self.update_neighbors(entries, self.focus_index);
            return;
        }
        let by_path: HashMap<&Path, usize> = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| (entry.path.as_path(), ix))
            .collect();
        // An id-only match is ambiguous when ids repeat; keep that fallback
        // only for a listing with unique ids. Exact path matches stay valid.
        let by_id: HashMap<EntryId, usize> = if Self::has_duplicate_ids(entries) {
            HashMap::new()
        } else {
            entries
                .iter()
                .enumerate()
                .map(|(ix, entry)| (entry.id, ix))
                .collect()
        };
        let resolve = |key: &EntryKey| -> Option<usize> {
            let by_path = by_path.get(key.path.as_path()).copied();
            by_path
                .filter(|ix| entries.get(*ix).is_some_and(|entry| entry.id == key.id))
                .or(by_path)
                .or_else(|| by_id.get(&key.id).copied())
        };

        let old_focus_index = self.focus_index;
        let mut keys = HashSet::with_capacity(self.keys.len().min(entries.len()));
        for key in self.keys.drain() {
            if let Some(refreshed) = resolve(&key).and_then(|ix| Self::key_at(entries, ix)) {
                keys.insert(refreshed);
            }
        }
        self.keys = keys;
        self.anchor = self
            .anchor
            .take()
            .and_then(|key| resolve(&key))
            .and_then(|ix| Self::key_at(entries, ix));

        let focus_index = self
            .focus
            .take()
            .and_then(|key| resolve(&key))
            .or_else(|| self.focus_prev.as_ref().and_then(resolve))
            .or_else(|| self.focus_next.as_ref().and_then(resolve))
            .or_else(|| Self::nearest_index(old_focus_index, entries.len()))
            .or_else(|| Self::clamp_index(entries, 0));
        self.focus = focus_index.and_then(|ix| Self::key_at(entries, ix));
        self.focus_index = focus_index;
        self.update_neighbors(entries, focus_index);
        if self.anchor.is_none() {
            self.anchor = self.focus.clone();
        }
    }

    fn select_range(&mut self, entries: &[Entry], start: usize, end: usize) {
        let (start, end) = (start.min(end), start.max(end));
        self.keys.clear();
        for entry in entries
            .iter()
            .skip(start)
            .take(end.saturating_sub(start).saturating_add(1))
        {
            self.keys.insert(EntryKey::from_entry(entry));
        }
    }

    fn resolve_index(key: &EntryKey, entries: &[Entry]) -> Option<usize> {
        entries
            .iter()
            .position(|entry| entry.id == key.id && entry.path == key.path)
            .or_else(|| entries.iter().position(|entry| entry.path == key.path))
            .or_else(|| {
                if Self::has_duplicate_ids(entries) {
                    None
                } else {
                    entries.iter().position(|entry| entry.id == key.id)
                }
            })
    }

    fn has_duplicate_ids(entries: &[Entry]) -> bool {
        let mut seen = HashSet::new();
        entries.iter().any(|entry| !seen.insert(entry.id))
    }

    fn clamp_index(entries: &[Entry], index: usize) -> Option<usize> {
        entries.len().checked_sub(1).map(|last| index.min(last))
    }

    fn key_at(entries: &[Entry], index: usize) -> Option<EntryKey> {
        entries.get(index).map(EntryKey::from_entry)
    }

    fn nearest_index(previous: Option<usize>, len: usize) -> Option<usize> {
        previous.and_then(|index| len.checked_sub(1).map(|last| index.min(last)))
    }

    fn update_neighbors(&mut self, entries: &[Entry], index: Option<usize>) {
        let Some(index) = index.filter(|index| *index < entries.len()) else {
            self.focus_prev = None;
            self.focus_next = None;
            return;
        };
        self.focus_prev = index
            .checked_sub(1)
            .and_then(|ix| Self::key_at(entries, ix));
        self.focus_next = index
            .checked_add(1)
            .and_then(|ix| Self::key_at(entries, ix));
    }
}

fn entry_order(left: &Entry, right: &Entry, options: &ListOptions) -> std::cmp::Ordering {
    compare_entries(left, right, options)
}

pub fn sort_entries(entries: &mut [Entry], options: &ListOptions) {
    // Filter results and unchanged relists already arrive ordered. An O(n)
    // check keeps those common cases from paying for a full sort on reload.
    if entries.is_sorted_by(|left, right| {
        entry_order(left, right, options) != std::cmp::Ordering::Greater
    }) {
        return;
    }
    entries.sort_by(|left, right| entry_order(left, right, options));
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};

    use crate::display::display_name;

    use super::{EntryKey, Selection, sort_entries};

    fn entry(id: u64, name: &str, kind: EntryKind, size: u64, modified: i64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from("/root").join(name),
            kind,
            link_target: None,
            size,
            modified,
            created: modified,
            accessed: modified,
        }
    }

    fn entries() -> Vec<Entry> {
        vec![
            entry(1, "alpha.txt", EntryKind::File, 10, 100),
            entry(2, "beta.txt", EntryKind::File, 20, 200),
            entry(3, "gamma.txt", EntryKind::File, 30, 300),
            entry(4, "folder", EntryKind::Directory, 0, 400),
        ]
    }

    #[test]
    fn arrows_move_and_clamp() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_by(&entries, 1, false);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&entries[1]))
        );
        selection.move_by(&entries, -5, false);
        assert_eq!(selection.focus_index(), Some(0));
        selection.move_by(&entries, 99, false);
        assert_eq!(selection.focus_index(), Some(entries.len() - 1));
    }

    #[test]
    fn shift_arrow_extends_from_anchor() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 0, false);
        selection.move_by(&entries, 1, true);
        selection.move_by(&entries, 1, true);
        assert_eq!(selection.len(), 3);
        assert_eq!(selection.focus_index(), Some(2));
        assert!(selection.contains(&EntryKey::from_entry(&entries[0])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[2])));
        selection.move_by(&entries, -1, true);
        assert_eq!(selection.len(), 2);
    }

    #[test]
    fn shift_range_shrinks_and_flips_across_anchor() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 1, false);
        selection.move_by(&entries, 1, true);
        selection.move_by(&entries, 1, true);
        assert_eq!(selection.len(), 3);
        assert_eq!(selection.focus_index(), Some(3));
        selection.move_by(&entries, -2, true);
        assert_eq!(selection.len(), 1);
        assert_eq!(selection.focus_index(), Some(1));
        assert!(selection.contains(&EntryKey::from_entry(&entries[1])));
        assert!(!selection.contains(&EntryKey::from_entry(&entries[2])));
        selection.move_by(&entries, -1, true);
        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&entries[0])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[1])));
    }

    #[test]
    fn ctrl_click_toggles_without_dropping_others() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.click_at(&entries, 1, false, false);
        selection.click_at(&entries, 3, true, false);
        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&entries[1])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[3])));
        selection.click_at(&entries, 1, true, false);
        assert_eq!(selection.len(), 1);
        assert!(!selection.contains(&EntryKey::from_entry(&entries[1])));
    }

    #[test]
    fn select_all_and_clear_selection() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.select_all(&entries);
        assert_eq!(selection.len(), entries.len());
        selection.clear_selection();
        assert!(selection.is_empty());
        assert_eq!(selection.focus_index(), Some(0));
    }

    #[test]
    fn selection_survives_reorder() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 2, false);
        let selected = selection.selected_entries(&entries);
        let mut reordered = entries.clone();
        reordered.reverse();
        selection.reconcile(&reordered);
        assert_eq!(selection.selected_entries(&reordered), selected);
        assert_eq!(selection.focus_index(), Some(1));
    }

    #[test]
    fn multi_selection_survives_sort() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.click_at(&entries, 0, false, false);
        selection.click_at(&entries, 2, true, false);
        let options = ListOptions {
            sort_key: SortKey::Name,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        let mut sorted = entries.clone();
        sort_entries(&mut sorted, &options);
        selection.reconcile(&sorted);
        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&sorted[1])));
        assert!(selection.contains(&EntryKey::from_entry(&sorted[3])));
        assert_eq!(selection.focused(), Some(&EntryKey::from_entry(&sorted[1])));
    }

    #[test]
    fn selection_survives_refresh_with_new_ids() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.click_at(&entries, 0, false, false);
        selection.click_at(&entries, 2, true, false);
        let refreshed: Vec<Entry> = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| Entry {
                id: 100 + ix as u64,
                ..entry.clone()
            })
            .collect();
        selection.reconcile(&refreshed);
        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&refreshed[0])));
        assert!(selection.contains(&EntryKey::from_entry(&refreshed[2])));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&refreshed[2]))
        );
    }

    #[test]
    fn selection_survives_rename_with_same_id() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 1, false);
        let mut renamed = entries.clone();
        renamed[1].name = OsString::from("renamed.txt");
        renamed[1].path = PathBuf::from("/root/renamed.txt");
        selection.reconcile(&renamed);
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(&EntryKey::from_entry(&renamed[1])));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&renamed[1]))
        );
    }

    #[test]
    fn focus_stays_visible_after_removal() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 3, false);
        let mut refreshed = entries.clone();
        refreshed.remove(3);
        selection.reconcile(&refreshed);
        assert_eq!(selection.focus_index(), Some(refreshed.len() - 1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(refreshed.last().unwrap()))
        );
        refreshed.clear();
        selection.reconcile(&refreshed);
        assert_eq!(selection.focus_index(), None);
        assert!(selection.focused().is_none());
    }

    #[test]
    fn focus_falls_back_to_nearest_surviving_neighbor() {
        let entries: Vec<Entry> = (1..=5)
            .map(|id| {
                let name = format!("file-{id}.txt");
                entry(id, &name, EntryKind::File, id, id as i64)
            })
            .collect();
        let mut selection = Selection::default();
        selection.move_to(&entries, 2, false);

        let mut without_prev = entries.clone();
        without_prev.remove(3);
        without_prev.remove(2);
        selection.reconcile(&without_prev);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&without_prev[1]))
        );

        let mut selection = Selection::default();
        selection.move_to(&entries, 2, false);
        let mut without_next = entries.clone();
        without_next.remove(2);
        without_next.remove(1);
        selection.reconcile(&without_next);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&without_next[1]))
        );
    }

    #[test]
    fn sort_keeps_folders_first() {
        let mut entries = entries();
        let options = ListOptions {
            sort_key: SortKey::Name,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        sort_entries(&mut entries, &options);
        assert_eq!(entries[0].name, "folder");
        assert_eq!(entries[1].name, "gamma.txt");
        assert_eq!(entries.last().unwrap().name, "alpha.txt");
    }

    #[test]
    fn sort_by_each_key() {
        for (key, expected) in [
            (
                SortKey::Size,
                vec!["folder", "alpha.txt", "beta.txt", "gamma.txt"],
            ),
            (
                SortKey::Modified,
                vec!["folder", "alpha.txt", "beta.txt", "gamma.txt"],
            ),
            (
                SortKey::Created,
                vec!["folder", "alpha.txt", "beta.txt", "gamma.txt"],
            ),
            (
                SortKey::Accessed,
                vec!["folder", "alpha.txt", "beta.txt", "gamma.txt"],
            ),
            (
                SortKey::Kind,
                vec!["folder", "alpha.txt", "beta.txt", "gamma.txt"],
            ),
        ] {
            let mut entries = entries();
            let options = ListOptions {
                sort_key: key,
                ..ListOptions::default()
            };
            sort_entries(&mut entries, &options);
            let names: Vec<_> = entries
                .iter()
                .map(|entry| entry.name.to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, expected);
        }
    }

    #[test]
    #[cfg(unix)]
    fn non_utf8_names_display_lossily_and_key_exactly() {
        use std::os::unix::ffi::OsStringExt;

        let bytes = vec![b'a', 0xff, b'b'];
        let name = OsString::from_vec(bytes.clone());
        let entry = Entry {
            id: 7,
            name: name.clone(),
            path: PathBuf::from("/root").join(&name),
            kind: EntryKind::File,
            link_target: None,
            size: 1,
            modified: 1,
            created: 1,
            accessed: 1,
        };
        assert_eq!(display_name(&entry.name), "a\u{fffd}b");
        let key = EntryKey::from_entry(&entry);
        assert_eq!(
            key.path.as_os_str().as_encoded_bytes(),
            entry.path.as_os_str().as_encoded_bytes()
        );
        let mut selection = Selection::default();
        selection.move_to(&[entry], 0, false);
        assert!(selection.contains(&key));
    }

    #[test]
    #[cfg(unix)]
    fn non_utf8_selection_survives_sort_refresh_and_rename() {
        use std::os::unix::ffi::OsStringExt;

        let raw = OsString::from_vec(vec![b'z', 0xff, b'.', b't', b'x', b't']);
        let plain = entry(1, "a.txt", EntryKind::File, 10, 10);
        let odd = Entry {
            id: 2,
            name: raw.clone(),
            path: PathBuf::from("/root").join(&raw),
            kind: EntryKind::File,
            link_target: None,
            size: 5,
            modified: 5,
            created: 5,
            accessed: 5,
        };
        let entries = vec![plain, odd];
        let mut selection = Selection::default();
        selection.move_to(&entries, 1, false);
        assert_eq!(display_name(&entries[1].name), "z\u{fffd}.txt");
        assert!(selection.contains(&EntryKey::from_entry(&entries[1])));

        let mut sorted = entries.clone();
        sort_entries(&mut sorted, &ListOptions::default());
        selection.reconcile(&sorted);
        assert_eq!(selection.len(), 1);
        assert_eq!(selection.focused(), Some(&EntryKey::from_entry(&sorted[1])));

        let refreshed: Vec<Entry> = sorted
            .iter()
            .enumerate()
            .map(|(ix, entry)| Entry {
                id: 100 + ix as u64,
                ..entry.clone()
            })
            .collect();
        selection.reconcile(&refreshed);
        assert_eq!(selection.len(), 1);
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&refreshed[1]))
        );
        assert_eq!(
            refreshed[1].path.as_os_str().as_encoded_bytes(),
            entries[1].path.as_os_str().as_encoded_bytes()
        );

        let renamed = OsString::from_vec(vec![b'y', 0xfe, b'.', b't', b'x', b't']);
        let mut renamed_entries = refreshed.clone();
        renamed_entries[1].name = renamed.clone();
        renamed_entries[1].path = PathBuf::from("/root").join(&renamed);
        selection.reconcile(&renamed_entries);
        assert_eq!(selection.len(), 1);
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&renamed_entries[1]))
        );
        assert_eq!(
            renamed_entries[1].path.as_os_str().as_encoded_bytes(),
            PathBuf::from("/root")
                .join(&renamed)
                .as_os_str()
                .as_encoded_bytes()
        );
    }

    #[test]
    #[cfg(unix)]
    fn lossily_equal_names_are_distinct_keys() {
        use std::os::unix::ffi::OsStringExt;

        let first = OsString::from_vec(vec![0xff]);
        let second = OsString::from_vec(vec![0xfe]);
        let entries = vec![
            Entry {
                id: 1,
                name: first.clone(),
                path: PathBuf::from("/root").join(&first),
                kind: EntryKind::File,
                link_target: None,
                size: 1,
                modified: 1,
                created: 1,
                accessed: 1,
            },
            Entry {
                id: 2,
                name: second.clone(),
                path: PathBuf::from("/root").join(&second),
                kind: EntryKind::File,
                link_target: None,
                size: 2,
                modified: 2,
                created: 2,
                accessed: 2,
            },
        ];
        assert_eq!(
            display_name(&entries[0].name),
            display_name(&entries[1].name)
        );
        let mut selection = Selection::default();
        selection.click_at(&entries, 0, false, false);
        assert!(!selection.contains(&EntryKey::from_entry(&entries[1])));
        selection.click_at(&entries, 1, true, false);
        assert_eq!(selection.len(), 2);
        assert_eq!(selection.selected_entries(&entries).len(), entries.len());
    }

    #[test]
    fn empty_entries_are_safe_for_every_operation() {
        let empty: [Entry; 0] = [];
        let mut selection = Selection::default();
        selection.set_focus(&empty, usize::MAX);
        selection.move_by(&empty, 1, false);
        selection.move_by(&empty, -1, true);
        selection.move_by(&empty, isize::MIN, false);
        selection.move_by(&empty, isize::MAX, true);
        selection.move_to(&empty, usize::MAX, false);
        selection.click_at(&empty, usize::MAX, true, false);
        selection.click_at(&empty, usize::MAX, false, true);
        selection.select_all(&empty);
        selection.reconcile(&empty);
        assert!(selection.is_empty());
        assert_eq!(selection.focus_index(), None);
        assert!(selection.focused().is_none());
        assert!(selection.selected_entries(&empty).is_empty());
    }

    #[test]
    fn out_of_range_indices_clamp_to_last_entry() {
        let entries = entries();
        let last = entries.len() - 1;
        let mut selection = Selection::default();
        selection.set_focus(&entries, usize::MAX);
        assert_eq!(selection.focus_index(), Some(last));
        selection.move_to(&entries, usize::MAX, false);
        assert_eq!(selection.focus_index(), Some(last));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&entries[last]))
        );
        assert_eq!(selection.len(), 1);
        selection.click_at(&entries, usize::MAX, false, false);
        assert_eq!(selection.focus_index(), Some(last));
        selection.click_at(&entries, usize::MAX, true, false);
        assert_eq!(selection.focus_index(), Some(last));
        assert!(selection.is_empty());
    }

    #[test]
    fn extend_from_out_of_range_index_selects_full_range() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 0, false);
        selection.move_to(&entries, usize::MAX, true);
        assert_eq!(selection.focus_index(), Some(entries.len() - 1));
        assert_eq!(selection.len(), entries.len());
    }

    #[test]
    fn stale_focus_and_anchor_survive_filter_change() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.click_at(&entries, 3, false, false);
        selection.click_at(&entries, 1, true, false);
        let filtered = vec![entries[0].clone(), entries[2].clone()];
        selection.reconcile(&filtered);
        assert!(selection.focus_index().is_none_or(|ix| ix < filtered.len()));
        assert!(selection.focused().is_none_or(|key| {
            filtered
                .iter()
                .any(|entry| EntryKey::from_entry(entry) == *key)
        }));
        for delta in [1, -1, 4, -9, isize::MAX, isize::MIN] {
            selection.move_by(&filtered, delta, true);
            assert!(selection.focus_index().is_none_or(|ix| ix < filtered.len()));
        }
        selection.click_at(&filtered, usize::MAX, true, false);
        assert!(selection.focus_index().is_none_or(|ix| ix < filtered.len()));
        selection.select_all(&filtered);
        assert_eq!(selection.len(), filtered.len());
        assert!(selection.focus_index().is_none_or(|ix| ix < filtered.len()));
    }

    #[test]
    fn select_all_re_resolves_stale_focus_by_identity() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.move_to(&entries, 3, false);
        let reordered = vec![entries[0].clone(), entries[3].clone()];
        selection.select_all(&reordered);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&reordered[1]))
        );

        let mut stale = Selection::default();
        stale.move_to(&entries, 3, false);
        let shorter = vec![entries[0].clone(), entries[1].clone()];
        stale.select_all(&shorter);
        assert!(stale.focus_index().is_none_or(|ix| ix < shorter.len()));
        assert!(stale.focused().is_none_or(|key| {
            shorter
                .iter()
                .any(|entry| EntryKey::from_entry(entry) == *key)
        }));

        stale.select_all(&[]);
        assert_eq!(stale.focus_index(), None);
        assert!(stale.focused().is_none());
    }

    #[test]
    fn rapid_input_with_shrinking_entries_keeps_focus_in_bounds() {
        let mut visible = entries();
        let mut selection = Selection::default();
        selection.move_to(&visible, visible.len() - 1, false);
        for delta in [1, -1, 2, -3, 8, -8, isize::MAX, isize::MIN] {
            selection.move_by(&visible, delta, true);
            assert!(selection.focus_index().is_none_or(|ix| ix < visible.len()));
            if visible.pop().is_some() {
                selection.reconcile(&visible);
                assert!(selection.focus_index().is_none_or(|ix| ix < visible.len()));
            }
        }
    }

    #[test]
    fn duplicate_ids_do_not_hijack_reconcile_focus_or_anchor() {
        let previous = vec![
            entry(1, "a.txt", EntryKind::File, 1, 1),
            entry(7, "b.txt", EntryKind::File, 2, 2),
            entry(3, "c.txt", EntryKind::File, 3, 3),
        ];
        let mut selection = Selection::default();
        selection.move_to(&previous, 1, false);

        let refreshed = vec![
            entry(7, "x.txt", EntryKind::File, 1, 1),
            entry(7, "y.txt", EntryKind::File, 2, 2),
            entry(7, "z.txt", EntryKind::File, 3, 3),
        ];
        selection.reconcile(&refreshed);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&refreshed[1]))
        );
        assert_eq!(
            selection.anchor(),
            Some(&EntryKey::from_entry(&refreshed[1]))
        );
    }

    #[test]
    fn duplicate_ids_do_not_hijack_select_all_focus() {
        let first = entry(7, "first.txt", EntryKind::File, 1, 1);
        let second = entry(7, "second.txt", EntryKind::File, 2, 2);
        let mut selection = Selection::default();
        selection.move_to(&[first.clone(), second.clone()], 1, false);

        let renamed = vec![
            first,
            Entry {
                path: PathBuf::from("/root/renamed.txt"),
                ..second
            },
        ];
        selection.select_all(&renamed);
        assert_eq!(selection.len(), 2);
        assert_eq!(selection.focus_index(), Some(1));
        assert_eq!(
            selection.focused(),
            Some(&EntryKey::from_entry(&renamed[1]))
        );
    }

    #[test]
    fn duplicate_ids_do_not_hijack_extend_anchor() {
        let previous = vec![
            entry(1, "a.txt", EntryKind::File, 1, 1),
            entry(8, "b.txt", EntryKind::File, 2, 2),
        ];
        let mut selection = Selection::default();
        selection.click_at(&previous, 1, false, false);

        let refreshed = vec![
            entry(8, "x.txt", EntryKind::File, 1, 1),
            entry(8, "y.txt", EntryKind::File, 2, 2),
        ];
        selection.click_at(&refreshed, 1, false, true);
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(&EntryKey::from_entry(&refreshed[1])));
        assert!(!selection.contains(&EntryKey::from_entry(&refreshed[0])));
    }

    #[test]
    fn band_selects_exactly_the_given_indices() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.select_indices(&entries, &[1, 2], false);

        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&entries[1])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[2])));
        assert_eq!(selection.focus_index(), Some(2));
        assert_eq!(selection.anchor(), Some(&EntryKey::from_entry(&entries[1])));
    }

    #[test]
    fn non_contiguous_band_leaves_the_gaps_unselected() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.select_indices(&entries, &[0, 2], false);

        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&EntryKey::from_entry(&entries[0])));
        assert!(!selection.contains(&EntryKey::from_entry(&entries[1])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[2])));
        assert!(!selection.contains(&EntryKey::from_entry(&entries[3])));
        assert_eq!(selection.focus_index(), Some(2));
    }

    #[test]
    fn additive_band_keeps_the_existing_selection() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.select_indices(&entries, &[0], false);
        selection.select_indices(&entries, &[2, 3], true);

        assert_eq!(selection.len(), 3);
        assert!(selection.contains(&EntryKey::from_entry(&entries[0])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[2])));
        assert!(selection.contains(&EntryKey::from_entry(&entries[3])));
        assert_eq!(selection.focus_index(), Some(3));
    }

    #[test]
    fn replacing_band_drops_the_previous_selection() {
        let entries = entries();
        let mut selection = Selection::default();
        selection.select_indices(&entries, &[0, 1, 2], false);
        selection.select_indices(&entries, &[3], false);

        assert_eq!(selection.len(), 1);
        assert!(selection.contains(&EntryKey::from_entry(&entries[3])));
    }
}
