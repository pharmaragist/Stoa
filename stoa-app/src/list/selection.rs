use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use stoa_core::api::{Entry, EntryId, EntryKind, ListOptions, SortDirection, SortKey};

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
}

impl Selection {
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
        if entries.is_empty() {
            self.focus = None;
            self.focus_index = None;
            return;
        }
        let index = index.min(entries.len() - 1);
        self.focus = Some(EntryKey::from_entry(&entries[index]));
        self.focus_index = Some(index);
    }

    pub fn move_by(&mut self, entries: &[Entry], delta: isize, extend: bool) {
        if entries.is_empty() {
            return;
        }
        let current = self
            .focus_index
            .filter(|ix| *ix < entries.len())
            .unwrap_or(0);
        let last = entries.len() - 1;
        let next = if delta >= 0 {
            current.saturating_add(delta as usize).min(last)
        } else {
            current.saturating_sub(delta.unsigned_abs())
        };
        self.move_to(entries, next, extend);
    }

    pub fn move_to(&mut self, entries: &[Entry], index: usize, extend: bool) {
        if entries.is_empty() {
            return;
        }
        let index = index.min(entries.len() - 1);
        let key = EntryKey::from_entry(&entries[index]);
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
    }

    pub fn click_at(&mut self, entries: &[Entry], index: usize, toggle: bool, extend: bool) {
        if entries.is_empty() {
            return;
        }
        let index = index.min(entries.len() - 1);
        let key = EntryKey::from_entry(&entries[index]);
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
            return;
        }
        if toggle {
            if !self.keys.remove(&key) {
                self.keys.insert(key.clone());
            }
            self.focus = Some(key);
            self.focus_index = Some(index);
            self.anchor = Some(EntryKey::from_entry(&entries[index]));
            return;
        }
        self.move_to(entries, index, false);
    }

    pub fn select_all(&mut self, entries: &[Entry]) {
        self.keys = entries
            .iter()
            .map(EntryKey::from_entry)
            .collect::<HashSet<_>>();
        if self.focus.is_none() && !entries.is_empty() {
            self.set_focus(entries, 0);
        }
        if self.anchor.is_none() {
            self.anchor = self.focus.clone();
        }
    }

    pub fn clear_selection(&mut self) {
        self.keys.clear();
        self.anchor = None;
    }

    pub fn reconcile(&mut self, entries: &[Entry]) {
        let by_path: HashMap<&Path, usize> = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| (entry.path.as_path(), ix))
            .collect();
        let by_id: HashMap<EntryId, usize> = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| (entry.id, ix))
            .collect();
        let resolve = |key: &EntryKey| -> Option<usize> {
            by_path
                .get(key.path.as_path())
                .copied()
                .filter(|ix| entries[*ix].id == key.id)
                .or_else(|| by_path.get(key.path.as_path()).copied())
                .or_else(|| by_id.get(&key.id).copied())
        };

        let old_focus_index = self.focus_index;
        let mut keys = HashSet::with_capacity(self.keys.len().min(entries.len()));
        for key in self.keys.drain() {
            if let Some(ix) = resolve(&key) {
                keys.insert(EntryKey::from_entry(&entries[ix]));
            }
        }
        self.keys = keys;
        self.anchor = self
            .anchor
            .take()
            .and_then(|key| resolve(&key))
            .map(|ix| EntryKey::from_entry(&entries[ix]));

        let focus_index = self
            .focus
            .take()
            .and_then(|key| resolve(&key))
            .or_else(|| {
                old_focus_index
                    .filter(|_| !entries.is_empty())
                    .map(|ix| ix.min(entries.len() - 1))
            })
            .or_else(|| (!entries.is_empty()).then_some(0));
        self.focus = focus_index.map(|ix| EntryKey::from_entry(&entries[ix]));
        self.focus_index = focus_index;
        if self.anchor.is_none() {
            self.anchor = self.focus.clone();
        }
    }

    fn select_range(&mut self, entries: &[Entry], start: usize, end: usize) {
        let (start, end) = (start.min(end), start.max(end));
        self.keys.clear();
        for entry in entries.iter().take(end + 1).skip(start) {
            self.keys.insert(EntryKey::from_entry(entry));
        }
    }

    fn resolve_index(key: &EntryKey, entries: &[Entry]) -> Option<usize> {
        entries
            .iter()
            .position(|entry| entry.id == key.id && entry.path == key.path)
            .or_else(|| entries.iter().position(|entry| entry.path == key.path))
            .or_else(|| entries.iter().position(|entry| entry.id == key.id))
    }
}

pub fn display_name(name: &OsStr) -> Cow<'_, str> {
    name.to_string_lossy()
}

pub fn sort_entries(entries: &mut [Entry], options: &ListOptions) {
    entries.sort_by(|left, right| {
        let left_folder = left.kind == EntryKind::Directory;
        let right_folder = right.kind == EntryKind::Directory;
        let folders = right_folder.cmp(&left_folder);
        if folders != std::cmp::Ordering::Equal {
            return folders;
        }
        let order = match options.sort_key {
            SortKey::Name => left.name.cmp(&right.name),
            SortKey::Size => left.size.cmp(&right.size),
            SortKey::Modified => left.modified.cmp(&right.modified),
            SortKey::Kind => left.kind.cmp(&right.kind),
        };
        let order = match options.sort_direction {
            SortDirection::Ascending => order,
            SortDirection::Descending => order.reverse(),
        };
        order.then_with(|| left.path.cmp(&right.path))
    });
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};

    use super::{EntryKey, Selection, display_name, sort_entries};

    fn entry(id: u64, name: &str, kind: EntryKind, size: u64, modified: i64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from("/root").join(name),
            kind,
            size,
            modified,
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
            size: 1,
            modified: 1,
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
}
