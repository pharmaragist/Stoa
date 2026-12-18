use std::path::{Path, PathBuf};

use super::{BreadcrumbPath, History, HistoryState, LocationBar, resolve_location};
use crate::list::ViewMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavSource {
    Breadcrumb,
    Parent,
    HistoryBack,
    HistoryForward,
    Location,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavEvent {
    Navigated { path: PathBuf, source: NavSource },
    LocationOpened,
    LocationCancelled,
    ToggleSearch,
    SetViewMode(ViewMode),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavCommand {
    GoToParent,
    GoBack,
    GoForward,
    OpenLocation,
    ConfirmLocation,
    CancelLocation,
    NavigateToPath(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavSnapshot {
    pub path: PathBuf,
    pub can_go_parent: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub location_open: bool,
}

#[derive(Clone, Debug)]
pub struct NavController {
    history: History<PathBuf>,
    location: LocationBar,
}

impl NavController {
    pub fn new(path: PathBuf) -> Self {
        Self {
            history: History::new(path),
            location: LocationBar::default(),
        }
    }

    pub fn current(&self) -> &Path {
        self.history.current()
    }

    pub fn history_state(&self) -> HistoryState<PathBuf> {
        self.history.state()
    }

    pub fn restore_history(&mut self, state: HistoryState<PathBuf>) {
        self.history = History::restore(state);
        self.location.close();
    }

    pub fn snapshot(&self) -> NavSnapshot {
        NavSnapshot {
            path: self.current().to_path_buf(),
            can_go_parent: self.can_go_parent(),
            can_go_back: self.can_go_back(),
            can_go_forward: self.can_go_forward(),
            location_open: self.is_location_open(),
        }
    }

    pub fn breadcrumbs(&self) -> BreadcrumbPath {
        BreadcrumbPath::parse(self.current())
    }

    pub fn location(&self) -> &LocationBar {
        &self.location
    }

    pub fn is_location_open(&self) -> bool {
        self.location.is_open()
    }

    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    pub fn can_go_parent(&self) -> bool {
        self.current()
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
    }

    pub fn apply(&mut self, command: NavCommand, home: Option<&Path>) -> Option<NavEvent> {
        match command {
            NavCommand::GoToParent => self.go_parent(),
            NavCommand::GoBack => self.back(),
            NavCommand::GoForward => self.forward(),
            NavCommand::OpenLocation => self.open_location(),
            NavCommand::ConfirmLocation => self.commit_location(home),
            NavCommand::CancelLocation => self.cancel_location(),
            NavCommand::NavigateToPath(path) => self.go_breadcrumb(&path),
        }
    }

    pub fn handle_action(
        &mut self,
        action: &dyn gpui::Action,
        home: Option<&Path>,
    ) -> Option<NavEvent> {
        let action = action.as_any();
        if action.is::<crate::actions::GoToParent>() {
            self.apply(NavCommand::GoToParent, home)
        } else if action.is::<crate::actions::GoBack>() {
            self.apply(NavCommand::GoBack, home)
        } else if action.is::<crate::actions::GoForward>() {
            self.apply(NavCommand::GoForward, home)
        } else if action.is::<crate::actions::OpenLocation>() {
            self.apply(NavCommand::OpenLocation, home)
        } else if action.is::<crate::actions::ConfirmLocation>() {
            self.apply(NavCommand::ConfirmLocation, home)
        } else if action.is::<crate::actions::CancelLocation>() {
            self.apply(NavCommand::CancelLocation, home)
        } else if let Some(navigate) = action.downcast_ref::<crate::actions::NavigateToPath>() {
            self.apply(NavCommand::NavigateToPath(navigate.path.clone()), home)
        } else {
            None
        }
    }

    pub fn open_location(&mut self) -> Option<NavEvent> {
        if self.location.is_open() {
            return None;
        }
        let current = self.current().to_path_buf();
        self.location.open(&current);
        Some(NavEvent::LocationOpened)
    }

    pub fn set_location_text(&mut self, text: impl Into<String>) {
        self.location.set_text(text);
    }

    pub fn commit_location(&mut self, home: Option<&Path>) -> Option<NavEvent> {
        if !self.location.is_open() {
            return None;
        }
        if self.location.text().trim().is_empty() {
            return None;
        }
        let path = resolve_location(self.location.text(), self.current(), home)?;
        self.location.close();
        self.navigate(path, NavSource::Location)
    }

    pub fn cancel_location(&mut self) -> Option<NavEvent> {
        if !self.location.is_open() {
            return None;
        }
        self.location.close();
        Some(NavEvent::LocationCancelled)
    }

    pub fn go_breadcrumb(&mut self, path: &Path) -> Option<NavEvent> {
        self.dismiss_location();
        self.navigate(path.to_path_buf(), NavSource::Breadcrumb)
    }

    pub fn go_parent(&mut self) -> Option<NavEvent> {
        self.dismiss_location();
        let parent = self.current().parent()?.to_path_buf();
        self.navigate(parent, NavSource::Parent)
    }

    pub fn back(&mut self) -> Option<NavEvent> {
        self.dismiss_location();
        if self.history.back() {
            Some(NavEvent::Navigated {
                path: self.current().to_path_buf(),
                source: NavSource::HistoryBack,
            })
        } else {
            None
        }
    }

    pub fn forward(&mut self) -> Option<NavEvent> {
        self.dismiss_location();
        if self.history.forward() {
            Some(NavEvent::Navigated {
                path: self.current().to_path_buf(),
                source: NavSource::HistoryForward,
            })
        } else {
            None
        }
    }

    fn dismiss_location(&mut self) {
        if self.location.is_open() {
            self.location.close();
        }
    }

    fn navigate(&mut self, path: PathBuf, source: NavSource) -> Option<NavEvent> {
        if !self.history.go(path.clone()) {
            return None;
        }
        Some(NavEvent::Navigated { path, source })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_location_commit_keeps_the_input_open() {
        let mut nav = NavController::new(PathBuf::from("/home/user"));
        assert!(matches!(
            nav.open_location(),
            Some(NavEvent::LocationOpened)
        ));
        nav.set_location_text("   ");
        assert!(nav.commit_location(None).is_none());
        assert!(nav.is_location_open());
        assert_eq!(nav.current(), Path::new("/home/user"));
    }

    #[test]
    fn location_commit_navigates_and_closes_the_input() {
        let mut nav = NavController::new(PathBuf::from("/home/user"));
        nav.open_location();
        nav.set_location_text("/tmp");
        let event = nav.commit_location(None);
        assert_eq!(
            event,
            Some(NavEvent::Navigated {
                path: PathBuf::from("/tmp"),
                source: NavSource::Location,
            })
        );
        assert!(!nav.is_location_open());
        assert_eq!(nav.current(), Path::new("/tmp"));
    }
}
