//! Workspace tabs: a small, UI-free model of the open folder tabs.
//!
//! The workspace keeps one file list, navigation bar and filter entity; a tab
//! is the path plus back/forward history those entities show. The model stays
//! independent so tab switching is a state operation with its own tests and
//! the view only renders what this module says is active.

use std::path::{Path, PathBuf};

use gpui::SharedString;

use crate::nav::HistoryState;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    id: TabId,
    history: HistoryState<PathBuf>,
    title: SharedString,
}

impl Tab {
    fn new(id: TabId, history: HistoryState<PathBuf>) -> Self {
        let title = title_for(&history.current);
        Self { id, history, title }
    }

    pub fn id(&self) -> TabId {
        self.id
    }

    pub fn path(&self) -> &Path {
        &self.history.current
    }

    pub fn history(&self) -> &HistoryState<PathBuf> {
        &self.history
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    fn set_history(&mut self, history: HistoryState<PathBuf>) {
        if self.history.current != history.current {
            self.title = title_for(&history.current);
        }
        self.history = history;
    }
}

fn title_for(path: &Path) -> SharedString {
    let label = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty());
    match label {
        Some(label) => SharedString::from(label.into_owned()),
        None if path.as_os_str().is_empty() => SharedString::new_static("Home"),
        None => SharedString::from(path.to_string_lossy().into_owned()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
}

impl Tabs {
    pub fn new(path: PathBuf) -> Self {
        Self::from_history(HistoryState {
            back: Vec::new(),
            current: path,
            forward: Vec::new(),
        })
    }

    pub fn from_history(history: HistoryState<PathBuf>) -> Self {
        let mut tabs = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
        };
        let id = tabs.allocate_id();
        tabs.tabs.push(Tab::new(id, history));
        tabs
    }

    fn allocate_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_id(&self) -> TabId {
        self.active().id
    }

    pub fn active_history(&self) -> &HistoryState<PathBuf> {
        self.active().history()
    }

    /// Add a tab at `path` with a fresh history stack and make it active.
    pub fn open_path(&mut self, path: PathBuf) -> TabId {
        self.open(HistoryState {
            back: Vec::new(),
            current: path,
            forward: Vec::new(),
        })
    }

    /// Add a tab from an existing history state and make it active.
    pub fn open(&mut self, history: HistoryState<PathBuf>) -> TabId {
        let id = self.allocate_id();
        self.tabs.push(Tab::new(id, history));
        self.active = self.tabs.len() - 1;
        id
    }

    /// Store the active workspace's current history on its tab.
    pub fn set_active_history(&mut self, history: HistoryState<PathBuf>) {
        self.tabs[self.active].set_history(history);
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    pub fn select_id(&mut self, id: TabId) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        self.select(index)
    }

    pub fn next(&mut self) -> bool {
        if self.tabs.len() < 2 {
            return false;
        }
        self.active = (self.active + 1) % self.tabs.len();
        true
    }

    pub fn previous(&mut self) -> bool {
        if self.tabs.len() < 2 {
            return false;
        }
        self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        true
    }

    pub fn close_active(&mut self) -> bool {
        self.close(self.active)
    }

    pub fn close(&mut self, index: usize) -> bool {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    pub fn close_id(&mut self, id: TabId) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        self.close(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(value: &str) -> PathBuf {
        PathBuf::from(value)
    }

    fn history(current: &str) -> HistoryState<PathBuf> {
        HistoryState {
            back: vec![path("/back")],
            current: path(current),
            forward: vec![path("/forward")],
        }
    }

    #[test]
    fn starts_with_the_initial_folder() {
        let tabs = Tabs::new(path("/home/user/Documents"));
        assert_eq!(tabs.len(), 1);
        assert!(!tabs.is_empty());
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.active().path(), Path::new("/home/user/Documents"));
        assert_eq!(tabs.active().title().as_ref(), "Documents");
    }

    #[test]
    fn title_handles_root_and_empty_paths() {
        let tabs = Tabs::new(path("/"));
        assert_eq!(tabs.active().title().as_ref(), "/");
        let empty = Tabs::new(PathBuf::new());
        assert_eq!(empty.active().title().as_ref(), "Home");
    }

    #[test]
    fn opening_a_tab_activates_it_with_a_fresh_history() {
        let mut tabs = Tabs::new(path("/a"));
        let first = tabs.active_id();
        let opened = tabs.open_path(path("/b"));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active_id(), opened);
        assert_ne!(first, opened);
        assert_eq!(tabs.active_history().current, path("/b"));
        assert!(tabs.active_history().back.is_empty());
        assert!(tabs.active_history().forward.is_empty());
    }

    #[test]
    fn next_and_previous_wrap_between_tabs() {
        let mut tabs = Tabs::new(path("/a"));
        let a = tabs.active_id();
        let b = tabs.open_path(path("/b"));
        let c = tabs.open_path(path("/c"));
        assert!(tabs.next());
        assert_eq!(tabs.active_id(), a);
        assert!(tabs.previous());
        assert_eq!(tabs.active_id(), c);
        assert!(tabs.previous());
        assert_eq!(tabs.active_id(), b);
        assert!(tabs.select(0));
        assert!(!tabs.select(0));
        assert!(!tabs.select(3));
    }

    #[test]
    fn history_stays_with_its_tab() {
        let mut tabs = Tabs::from_history(history("/a/docs"));
        let first = tabs.active_id();
        let second = tabs.open_path(path("/b"));
        tabs.set_active_history(history("/b/files"));

        assert!(tabs.select_id(first));
        assert_eq!(tabs.active_history().current, path("/a/docs"));
        assert_eq!(tabs.active_history().back, vec![path("/back")]);
        assert_eq!(tabs.active().title().as_ref(), "docs");

        assert!(tabs.select_id(second));
        assert_eq!(tabs.active_history().current, path("/b/files"));
        assert_eq!(tabs.active_history().forward, vec![path("/forward")]);
    }

    #[test]
    fn stale_history_from_the_previous_path_does_not_retitle_a_tab() {
        let mut tabs = Tabs::new(path("/a"));
        tabs.set_active_history(HistoryState {
            back: vec![path("/old")],
            current: path("/a"),
            forward: Vec::new(),
        });
        assert_eq!(tabs.active().title().as_ref(), "a");
    }

    #[test]
    fn closing_the_last_tab_is_a_guard() {
        let mut tabs = Tabs::new(path("/a"));
        assert!(!tabs.close_active());
        assert_eq!(tabs.len(), 1);
        assert!(!tabs.next());
        assert!(!tabs.previous());
    }

    #[test]
    fn closing_keeps_a_neighbor_active() {
        let mut tabs = Tabs::new(path("/a"));
        let b = tabs.open_path(path("/b"));
        let c = tabs.open_path(path("/c"));
        assert_eq!(tabs.active_id(), c);
        assert!(tabs.close_active());
        assert_eq!(tabs.active_id(), b);
        assert_eq!(tabs.len(), 2);
        assert!(tabs.close_id(b));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs.active().path(), path("/a"));
    }

    #[test]
    fn closing_before_the_active_tab_keeps_the_same_tab_active() {
        let mut tabs = Tabs::new(path("/a"));
        let a = tabs.active_id();
        let _b = tabs.open_path(path("/b"));
        let c = tabs.open_path(path("/c"));
        assert!(tabs.close_id(a));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active_id(), c);
    }
}
