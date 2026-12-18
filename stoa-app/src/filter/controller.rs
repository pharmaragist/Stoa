use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use stoa_core::api::{CoreResult, Entry, EntryId, ListOptions};

use super::matching::filter_entries;
use super::ordering::order_entries;
use super::{Debounce, filter_and_order};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub selected: Vec<EntryId>,
    pub focused: Option<EntryId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterRequest {
    pub generation: u64,
    pub query: String,
    pub path: PathBuf,
    pub options: ListOptions,
    pub delay: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterEvent {
    Started,
    Changed {
        query: String,
        generation: u64,
        path: PathBuf,
        options: ListOptions,
    },
    Cleared {
        selection: SelectionSnapshot,
        path: PathBuf,
        options: ListOptions,
    },
}

pub(crate) fn normalize_selection(
    selection: SelectionSnapshot,
    entries: &[Entry],
) -> SelectionSnapshot {
    if selection.selected.is_empty() && selection.focused.is_none() {
        return SelectionSnapshot {
            selected: Vec::new(),
            focused: None,
        };
    }
    let mut selected = Vec::with_capacity(selection.selected.len());
    let mut seen = HashSet::new();
    for id in selection.selected {
        if seen.insert(id) {
            selected.push(id);
        }
    }
    if !entries.is_empty() {
        let present: HashSet<EntryId> = entries.iter().map(|entry| entry.id).collect();
        selected.retain(|id| present.contains(id));
    }
    let focused = selection.focused.filter(|id| selected.contains(id));
    SelectionSnapshot { selected, focused }
}

#[derive(Clone, Debug)]
pub struct FilterController {
    debounce: Debounce<String>,
    path: PathBuf,
    options: ListOptions,
    snapshot: Arc<Vec<Entry>>,
    query: String,
    active: bool,
    local: Arc<Vec<Entry>>,
    remote: Option<Arc<Vec<Entry>>>,
    selection: Option<SelectionSnapshot>,
    revision: u64,
    request_revision: u64,
    request_generation: Option<u64>,
    context_generation: u64,
    request_context_generation: Option<u64>,
}

impl FilterController {
    pub fn new(path: PathBuf, options: ListOptions, interval: Duration) -> Self {
        Self {
            debounce: Debounce::new(interval),
            path,
            options,
            snapshot: Arc::new(Vec::new()),
            query: String::new(),
            active: false,
            local: Arc::new(Vec::new()),
            remote: None,
            selection: None,
            revision: 0,
            request_revision: 0,
            request_generation: None,
            context_generation: 0,
            request_context_generation: None,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn options(&self) -> &ListOptions {
        &self.options
    }

    pub fn context(&self) -> (&Path, &ListOptions) {
        (&self.path, &self.options)
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn generation(&self) -> u64 {
        self.debounce.generation()
    }

    pub fn in_context(&self, path: &Path, options: &ListOptions) -> bool {
        self.path == path && &self.options == options
    }

    pub fn accepts_remote(&self, generation: u64, query: &str) -> bool {
        self.active
            && !self.query.is_empty()
            && self.request_generation == Some(generation)
            && generation == self.generation()
            && query == self.query
            && self.revision == self.request_revision
            && self.request_context_generation == Some(self.context_generation)
    }

    pub fn consume_request(&mut self) {
        self.request_generation = None;
    }

    pub fn results(&self) -> &[Entry] {
        self.remote
            .as_deref()
            .map(Vec::as_slice)
            .unwrap_or(self.local.as_slice())
    }

    /// A shared results snapshot for the list, so filter changes never clone a
    /// large directory on the foreground.
    pub fn results_shared(&self) -> Arc<Vec<Entry>> {
        self.remote.as_ref().unwrap_or(&self.local).clone()
    }

    /// Replaces the listing snapshot. Returns whether rendered state changed.
    /// Callers pass an already ordered listing; `Vec` is accepted for tests.
    pub fn set_entries(&mut self, entries: impl Into<Arc<Vec<Entry>>>) -> bool {
        let entries = entries.into();
        let remote_cleared = self.remote.take().is_some();
        self.request_generation = None;
        if self.snapshot.as_slice() == entries.as_slice() {
            return remote_cleared;
        }
        self.revision = self.revision.wrapping_add(1);
        self.snapshot = entries;
        if let Some(selection) = self.selection.take() {
            self.selection = Some(normalize_selection(selection, &self.snapshot));
        }
        self.rebuild_local();
        true
    }

    /// Syncs filter requests with the list's current path and options.
    pub fn set_context(&mut self, path: PathBuf, options: ListOptions) -> bool {
        if self.path == path && self.options == options {
            return false;
        }
        self.debounce.cancel();
        self.context_generation = self.context_generation.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.request_generation = None;
        self.request_context_generation = None;
        self.remote = None;
        self.path = path;
        self.options = options;
        order_entries(
            Arc::make_mut(&mut self.snapshot).as_mut_slice(),
            &self.options,
        );
        self.rebuild_local();
        true
    }

    pub fn set_directory(&mut self, path: PathBuf, options: ListOptions, entries: Vec<Entry>) {
        self.debounce.cancel();
        self.revision = self.revision.wrapping_add(1);
        self.context_generation = self.context_generation.wrapping_add(1);
        self.request_generation = None;
        self.request_context_generation = None;
        self.path = path;
        self.options = options;
        let mut entries = entries;
        order_entries(&mut entries, &self.options);
        self.snapshot = Arc::new(entries);
        self.query.clear();
        self.active = false;
        self.remote = None;
        self.selection = None;
        self.rebuild_local();
    }

    #[cfg(test)]
    pub fn capture_selection(&mut self, selection: SelectionSnapshot) {
        self.selection = Some(normalize_selection(selection, &self.snapshot));
    }

    pub fn begin(&mut self, selection: SelectionSnapshot) {
        if !self.active {
            self.selection = Some(normalize_selection(selection, &self.snapshot));
        }
        self.active = true;
    }

    pub fn set_query(&mut self, query: String, now: Instant) -> Option<FilterRequest> {
        let query = query.trim().to_owned();
        if query == self.query {
            return None;
        }
        self.active = true;
        self.query = query.clone();
        self.remote = None;
        self.rebuild_local();
        self.request_revision = self.revision;
        let generation = self.debounce.schedule(query.clone(), now);
        self.request_generation = Some(generation);
        self.request_context_generation = Some(self.context_generation);
        Some(FilterRequest {
            generation,
            query,
            path: self.path.clone(),
            options: self.options.clone(),
            delay: self.debounce.interval(),
        })
    }

    pub fn clear(&mut self) -> Option<SelectionSnapshot> {
        if !self.active {
            return None;
        }
        self.debounce.cancel();
        self.request_generation = None;
        self.request_context_generation = None;
        self.active = false;
        self.query.clear();
        self.remote = None;
        self.rebuild_local();
        let selection = self.selection.take().unwrap_or_default();
        Some(normalize_selection(selection, &self.snapshot))
    }

    pub fn apply_remote(
        &mut self,
        generation: u64,
        query: &str,
        result: CoreResult<Vec<Entry>>,
    ) -> bool {
        if !self.accepts_remote(generation, query) {
            return false;
        }
        let Ok(entries) = result else {
            return false;
        };
        self.remote = Some(Arc::new(filter_and_order(
            &entries,
            &self.query,
            &self.options,
        )));
        self.consume_request();
        true
    }

    fn rebuild_local(&mut self) {
        // An empty query is the common case: share the snapshot instead of
        // cloning every entry into a second full-size vector.
        self.local = if self.query.is_empty() {
            Arc::clone(&self.snapshot)
        } else {
            Arc::new(filter_entries(&self.snapshot, &self.query))
        };
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use stoa_core::api::{Entry, EntryKind, ListOptions, SortDirection, SortKey};

    use super::{FilterController, SelectionSnapshot, normalize_selection};

    fn entry(name: &str, id: u64, kind: EntryKind) -> Entry {
        sized_entry(name, id, kind, 0)
    }

    fn sized_entry(name: &str, id: u64, kind: EntryKind, size: u64) -> Entry {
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

    #[test]
    fn normalize_selection_dedupes_and_drops_stale_ids() {
        let entries = [
            entry("one", 1, EntryKind::File),
            entry("three", 3, EntryKind::File),
        ];
        let snapshot = SelectionSnapshot {
            selected: vec![1, 2, 3, 2],
            focused: Some(2),
        };

        let normalized = normalize_selection(snapshot, &entries);

        assert_eq!(normalized.selected, vec![1, 3]);
        assert_eq!(normalized.focused, None);
    }

    #[test]
    fn normalize_selection_keeps_present_focus_and_order() {
        let entries = [
            entry("one", 1, EntryKind::File),
            entry("three", 3, EntryKind::File),
        ];
        let snapshot = SelectionSnapshot {
            selected: vec![3, 1, 3],
            focused: Some(1),
        };

        let normalized = normalize_selection(snapshot, &entries);

        assert_eq!(normalized.selected, vec![3, 1]);
        assert_eq!(normalized.focused, Some(1));
    }

    #[test]
    fn normalize_selection_preserves_ids_before_entries_load() {
        let snapshot = SelectionSnapshot {
            selected: vec![7, 7, 8],
            focused: Some(7),
        };

        let normalized = normalize_selection(snapshot, &[]);

        assert_eq!(normalized.selected, vec![7, 8]);
        assert_eq!(normalized.focused, Some(7));
    }

    #[test]
    fn query_filters_instantly_and_schedules_one_request() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            entry("notes.txt", 1, EntryKind::File),
            entry("photos", 2, EntryKind::Directory),
            entry("old notes", 3, EntryKind::File),
        ]);
        let now = Instant::now();
        let request = controller
            .set_query("notes".into(), now)
            .expect("query schedules work");
        assert_eq!(request.generation, 1);
        assert_eq!(request.query, "notes");
        assert_eq!(request.path, Path::new("/home"));
        assert_eq!(request.delay, Duration::from_millis(100));
        let names: Vec<_> = controller
            .results()
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["notes.txt", "old notes"]);
        assert!(controller.is_active());
        assert!(controller.set_query("notes".into(), now).is_none());
    }

    #[test]
    fn remote_results_replace_local_only_for_latest_generation() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            entry("alpha.txt", 1, EntryKind::File),
            entry("beta.txt", 2, EntryKind::File),
        ]);
        let now = Instant::now();
        let first = controller.set_query("alpha".into(), now).unwrap();
        let second = controller.set_query("beta".into(), now).unwrap();
        assert!(!controller.apply_remote(
            first.generation,
            "alpha",
            Ok(vec![entry("alpha.txt", 1, EntryKind::File)])
        ));
        assert!(controller.apply_remote(
            second.generation,
            "beta",
            Ok(vec![entry("beta.txt", 2, EntryKind::File)])
        ));
        assert_eq!(controller.results()[0].name.to_string_lossy(), "beta.txt");
    }

    #[test]
    fn clear_cancels_pending_work_and_returns_selection() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        let selection = SelectionSnapshot {
            selected: vec![1],
            focused: Some(1),
        };
        controller.capture_selection(selection.clone());
        controller.set_query("alpha".into(), Instant::now());
        let generation = controller.generation();
        assert_eq!(controller.clear(), Some(selection));
        assert!(!controller.is_active());
        assert_eq!(controller.results().len(), 1);
        assert_ne!(controller.generation(), generation);
        assert!(!controller.apply_remote(
            generation,
            "alpha",
            Ok(vec![entry("alpha", 1, EntryKind::File)])
        ));
        assert_eq!(controller.clear(), None);
    }

    #[test]
    fn changing_directory_resets_filter_and_selection() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        controller.capture_selection(SelectionSnapshot {
            selected: vec![1],
            focused: Some(1),
        });
        controller.set_query("alpha".into(), Instant::now());
        controller.set_directory(
            PathBuf::from("/tmp"),
            ListOptions::default(),
            vec![entry("beta", 2, EntryKind::File)],
        );
        assert!(!controller.is_active());
        assert_eq!(controller.query(), "");
        assert_eq!(controller.results()[0].name.to_string_lossy(), "beta");
        assert_eq!(controller.clear(), None);
    }

    #[test]
    fn listing_refresh_invalidates_in_flight_remote_result() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        let request = controller
            .set_query("alpha".into(), Instant::now())
            .expect("query schedules work");
        controller.set_entries(vec![entry("alpha", 2, EntryKind::File)]);
        assert!(!controller.apply_remote(
            request.generation,
            "alpha",
            Ok(vec![entry("alpha", 1, EntryKind::File)])
        ));
        assert_eq!(controller.results()[0].id, 2);
    }

    #[test]
    fn refreshed_entries_prune_stale_selection_ids() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            entry("alpha", 1, EntryKind::File),
            entry("beta", 2, EntryKind::File),
            entry("gamma", 3, EntryKind::File),
        ]);
        controller.capture_selection(SelectionSnapshot {
            selected: vec![1, 2, 3],
            focused: Some(1),
        });
        let generation = controller.generation();
        controller.set_entries(vec![
            entry("beta", 2, EntryKind::File),
            entry("gamma", 3, EntryKind::File),
        ]);
        assert_eq!(controller.generation(), generation);
        controller.set_query("beta".into(), Instant::now());
        let restored = controller.clear().expect("selection survives refresh");
        assert_eq!(restored.selected, vec![2, 3]);
        assert_eq!(restored.focused, None);
    }

    #[test]
    fn clear_returns_empty_snapshot_without_captured_selection() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        controller.set_query("alpha".into(), Instant::now());
        assert_eq!(controller.clear(), Some(SelectionSnapshot::default()));
        assert!(!controller.is_active());
    }

    #[test]
    fn empty_query_uses_local_snapshot_and_rejects_remote_override() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        let entries = vec![
            entry("alpha", 1, EntryKind::File),
            entry("beta", 2, EntryKind::File),
        ];
        controller.set_entries(entries.clone());
        controller.set_query("alpha".into(), Instant::now());
        let request = controller
            .set_query(String::new(), Instant::now())
            .expect("clearing the query still syncs the local list");
        assert_eq!(request.query, "");
        assert_eq!(controller.results(), entries.as_slice());
        assert!(!controller.apply_remote(
            request.generation,
            "",
            Ok(vec![entry("alpha", 1, EntryKind::File)])
        ));
        assert_eq!(controller.results(), entries.as_slice());
        assert!(controller.is_active());
    }

    #[test]
    fn whitespace_only_query_changes_do_not_reschedule() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("notes.txt", 1, EntryKind::File)]);
        let now = Instant::now();
        let request = controller.set_query("notes".into(), now).unwrap();
        assert!(controller.set_query("  notes  ".into(), now).is_none());
        assert_eq!(controller.query(), "notes");
        assert_eq!(controller.generation(), request.generation);
        assert!(controller.apply_remote(
            request.generation,
            "notes",
            Ok(vec![entry("notes.txt", 1, EntryKind::File)])
        ));
    }

    #[test]
    fn remote_result_without_outstanding_request_is_ignored() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        controller.begin(SelectionSnapshot::default());
        assert!(!controller.apply_remote(0, "", Ok(vec![entry("alpha", 1, EntryKind::File)])));
        assert_eq!(controller.results()[0].id, 1);
    }

    #[test]
    fn context_changes_invalidate_pending_remote_results() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            sized_entry("small.txt", 1, EntryKind::File, 1),
            sized_entry("large.txt", 2, EntryKind::File, 100),
        ]);
        let request = controller
            .set_query("txt".into(), Instant::now())
            .expect("query schedules work");
        let options = ListOptions {
            sort_key: SortKey::Size,
            sort_direction: SortDirection::Descending,
            ..ListOptions::default()
        };
        assert!(controller.set_context(PathBuf::from("/tmp"), options.clone()));
        assert!(controller.in_context(Path::new("/tmp"), &options));
        assert!(!controller.apply_remote(
            request.generation,
            "txt",
            Ok(vec![sized_entry("stale.txt", 3, EntryKind::File, 0)])
        ));
        assert_eq!(controller.results()[0].name.to_string_lossy(), "large.txt");
    }

    #[test]
    fn unchanged_listing_clears_a_stale_remote_result() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        let entries = vec![entry("alpha.txt", 1, EntryKind::File)];
        controller.set_entries(entries.clone());
        let request = controller
            .set_query("alpha".into(), Instant::now())
            .expect("query schedules work");
        assert!(controller.apply_remote(
            request.generation,
            "alpha",
            Ok(vec![entry("remote.txt", 2, EntryKind::File)])
        ));
        assert!(controller.set_entries(entries));
        assert_eq!(controller.results()[0].name.to_string_lossy(), "alpha.txt");
    }

    #[test]
    fn duplicate_remote_result_does_not_replace_results_again() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![entry("alpha", 1, EntryKind::File)]);
        let request = controller
            .set_query("alpha".into(), Instant::now())
            .unwrap();
        assert!(controller.apply_remote(
            request.generation,
            "alpha",
            Ok(vec![entry("alpha", 1, EntryKind::File)])
        ));
        assert!(!controller.apply_remote(
            request.generation,
            "alpha",
            Ok(vec![
                entry("alpha", 1, EntryKind::File),
                entry("beta", 2, EntryKind::File),
            ])
        ));
        assert_eq!(controller.results().len(), 1);
    }

    #[test]
    fn clear_sanitizes_selection_before_restore() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            entry("alpha", 1, EntryKind::File),
            entry("beta", 2, EntryKind::File),
        ]);
        controller.begin(SelectionSnapshot {
            selected: vec![1, 1, 99, 2],
            focused: Some(99),
        });
        let restored = controller.clear().expect("clear returns a selection");
        assert_eq!(restored.selected, vec![1, 2]);
        assert_eq!(restored.focused, None);
    }

    #[test]
    fn begin_while_active_keeps_original_selection() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        controller.set_entries(vec![
            entry("alpha", 1, EntryKind::File),
            entry("beta", 2, EntryKind::File),
        ]);
        let original = SelectionSnapshot {
            selected: vec![1],
            focused: Some(1),
        };
        controller.begin(original.clone());
        controller.set_query("alpha".into(), Instant::now());
        controller.begin(SelectionSnapshot {
            selected: vec![2],
            focused: Some(2),
        });
        assert_eq!(controller.clear(), Some(original));
    }

    #[test]
    fn clear_while_inactive_does_not_change_generation() {
        let mut controller = FilterController::new(
            PathBuf::from("/home"),
            ListOptions::default(),
            Duration::from_millis(100),
        );
        let generation = controller.generation();
        assert!(controller.clear().is_none());
        assert_eq!(controller.generation(), generation);
    }
}
