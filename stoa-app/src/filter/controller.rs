use std::path::PathBuf;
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
    Changed { query: String },
    Cleared { selection: SelectionSnapshot },
}

#[derive(Clone, Debug)]
pub struct FilterController {
    debounce: Debounce<String>,
    path: PathBuf,
    options: ListOptions,
    snapshot: Vec<Entry>,
    query: String,
    active: bool,
    local: Vec<Entry>,
    remote: Option<Vec<Entry>>,
    selection: Option<SelectionSnapshot>,
    revision: u64,
    request_revision: u64,
}

impl FilterController {
    pub fn new(path: PathBuf, options: ListOptions, interval: Duration) -> Self {
        Self {
            debounce: Debounce::new(interval),
            path,
            options,
            snapshot: Vec::new(),
            query: String::new(),
            active: false,
            local: Vec::new(),
            remote: None,
            selection: None,
            revision: 0,
            request_revision: 0,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn generation(&self) -> u64 {
        self.debounce.generation()
    }

    pub fn results(&self) -> &[Entry] {
        self.remote.as_deref().unwrap_or(&self.local)
    }

    pub fn set_entries(&mut self, entries: Vec<Entry>) {
        self.revision = self.revision.wrapping_add(1);
        let mut entries = entries;
        order_entries(&mut entries, &self.options);
        self.snapshot = entries;
        self.remote = None;
        self.rebuild_local();
    }

    pub fn set_directory(&mut self, path: PathBuf, options: ListOptions, entries: Vec<Entry>) {
        self.debounce.cancel();
        self.revision = self.revision.wrapping_add(1);
        self.path = path;
        self.options = options;
        let mut entries = entries;
        order_entries(&mut entries, &self.options);
        self.snapshot = entries;
        self.query.clear();
        self.active = false;
        self.remote = None;
        self.selection = None;
        self.rebuild_local();
    }

    pub fn begin(&mut self, selection: SelectionSnapshot) {
        self.active = true;
        self.selection = Some(selection);
    }

    pub fn capture_selection(&mut self, selection: SelectionSnapshot) {
        self.selection = Some(selection);
    }

    pub fn set_query(&mut self, query: String, now: Instant) -> Option<FilterRequest> {
        if query == self.query {
            return None;
        }
        self.active = true;
        self.query = query.clone();
        self.remote = None;
        self.rebuild_local();
        self.request_revision = self.revision;
        let generation = self.debounce.schedule(query.clone(), now);
        Some(FilterRequest {
            generation,
            query,
            path: self.path.clone(),
            options: self.options.clone(),
            delay: self.debounce.interval(),
        })
    }

    pub fn clear(&mut self) -> Option<SelectionSnapshot> {
        self.debounce.cancel();
        if !self.is_active() {
            return None;
        }
        self.active = false;
        self.query.clear();
        self.remote = None;
        self.rebuild_local();
        Some(self.selection.take().unwrap_or_default())
    }

    pub fn apply_remote(
        &mut self,
        generation: u64,
        query: &str,
        result: CoreResult<Vec<Entry>>,
    ) -> bool {
        if !self.active
            || generation != self.generation()
            || query != self.query
            || self.revision != self.request_revision
        {
            return false;
        }
        let Ok(entries) = result else {
            return false;
        };
        self.remote = Some(filter_and_order(&entries, &self.query, &self.options));
        true
    }

    fn rebuild_local(&mut self) {
        self.local = filter_entries(&self.snapshot, &self.query);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use stoa_core::api::{Entry, EntryKind, ListOptions};

    use super::{FilterController, SelectionSnapshot};

    fn entry(name: &str, id: u64, kind: EntryKind) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind,
            size: 0,
            modified: 0,
        }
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
}
