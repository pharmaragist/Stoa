//! Workspace tabs: a small, UI-free model of the open folder tabs.
//!
//! Each tab owns its split flag, both panes' back/forward histories and the
//! pane that is currently active. The workspace renders panes from this model,
//! so tab switching stays a state operation with its own tests.

use std::path::{Path, PathBuf};

use gpui::SharedString;

use crate::nav::HistoryState;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    id: TabId,
    history: HistoryState<PathBuf>,
    secondary: HistoryState<PathBuf>,
    split: bool,
    pane: usize,
    title: SharedString,
}

impl Tab {
    fn new(id: TabId, history: HistoryState<PathBuf>) -> Self {
        let title = title_for(&history.current);
        let secondary = HistoryState {
            back: Vec::new(),
            current: history.current.clone(),
            forward: Vec::new(),
        };
        Self {
            id,
            history,
            secondary,
            split: false,
            pane: 0,
            title,
        }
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

    pub fn secondary(&self) -> &HistoryState<PathBuf> {
        &self.secondary
    }

    pub fn split(&self) -> bool {
        self.split
    }

    pub fn pane(&self) -> usize {
        self.pane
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

    fn set_secondary(&mut self, history: HistoryState<PathBuf>) {
        self.secondary = history;
    }

    fn set_split(&mut self, split: bool) -> bool {
        self.split = split;
        self.split
    }

    fn set_pane(&mut self, pane: usize) {
        self.pane = pane.min(1);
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
    /// Stack of recently closed tabs (most recent first), limited to 16 entries.
    /// Each entry is (tab_id, history, title) so we can restore the tab exactly.
    closed: Vec<(TabId, HistoryState<PathBuf>, SharedString)>,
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
            closed: Vec::new(),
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

    pub fn active_secondary(&self) -> &HistoryState<PathBuf> {
        self.active().secondary()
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

    /// Store the secondary pane's history on the active tab.
    pub fn set_active_secondary(&mut self, history: HistoryState<PathBuf>) {
        self.tabs[self.active].set_secondary(history);
    }

    /// Toggle the active tab's split flag and return the new state.
    pub fn toggle_split(&mut self) -> bool {
        let split = !self.tabs[self.active].split();
        self.tabs[self.active].set_split(split)
    }

    /// Remember which pane of the active tab has focus.
    pub fn set_active_pane(&mut self, pane: usize) {
        self.tabs[self.active].set_pane(pane);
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
        // Record the closed tab for potential reopen
        let closed_tab = self.tabs[index].clone();
        let id = closed_tab.id();
        let history = closed_tab.history().clone();
        let title = closed_tab.title().clone();
        // Push onto closed stack (most recent first), limited to 16 entries
        self.closed.push((id, history, title));
        if self.closed.len() > 16 {
            self.closed.drain(..(self.closed.len() - 16));
        }
        // Now remove the tab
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

    /// Reopen the most recently closed tab, restoring its path and history.
    /// Returns `false` if there is no closed tab to reopen.
    pub fn reopen_last_closed(&mut self) -> bool {
        let Some((_id, history, _title)) = self.closed.pop() else {
            return false;
        };
        let id = self.allocate_id();
        self.tabs.push(Tab::new(id, history));
        self.active = self.tabs.len() - 1;
        true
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

    #[test]
    fn split_flag_and_pane_belong_to_one_tab() {
        let mut tabs = Tabs::new(path("/a"));
        let a = tabs.active_id();
        let b = tabs.open_path(path("/b"));

        assert!(!tabs.active().split());
        assert_eq!(tabs.active().pane(), 0);
        assert!(tabs.toggle_split());
        tabs.set_active_pane(1);
        assert!(tabs.active().split());
        assert_eq!(tabs.active().pane(), 1);

        assert!(tabs.select_id(a));
        assert!(!tabs.active().split());
        assert_eq!(tabs.active().pane(), 0);
        assert!(tabs.toggle_split());
        assert!(tabs.active().split());
        assert!(!tabs.toggle_split());
        assert!(!tabs.active().split());

        assert!(tabs.select_id(b));
        assert!(tabs.active().split());
        assert_eq!(tabs.active().pane(), 1);
    }

    #[test]
    fn secondary_history_stays_with_its_tab() {
        let mut tabs = Tabs::new(path("/a"));
        let a = tabs.active_id();
        let b = tabs.open_path(path("/b"));

        assert_eq!(tabs.active().secondary().current, path("/b"));
        assert!(tabs.active().secondary().back.is_empty());
        tabs.set_active_secondary(history("/b/other"));

        assert!(tabs.select_id(a));
        assert_eq!(tabs.active().secondary().current, path("/a"));
        assert!(tabs.active().secondary().back.is_empty());

        assert!(tabs.select_id(b));
        assert_eq!(tabs.active().secondary().current, path("/b/other"));
        assert_eq!(tabs.active().secondary().back, vec![path("/back")]);
        assert_eq!(tabs.active().history().current, path("/b"));
    }

    #[test]
    fn pane_index_is_clamped_to_the_two_panes() {
        let mut tabs = Tabs::new(path("/a"));
        tabs.set_active_pane(7);
        assert_eq!(tabs.active().pane(), 1);
    }
}
