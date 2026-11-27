use std::path::{Path, PathBuf};

use super::{BreadcrumbPath, History, LocationBar, resolve_location};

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

    pub fn breadcrumbs(&self) -> BreadcrumbPath {
        BreadcrumbPath::parse(self.current())
    }

    pub fn location(&self) -> &LocationBar {
        &self.location
    }

    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    pub fn open_location(&mut self) -> Option<NavEvent> {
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
        self.navigate(path.to_path_buf(), NavSource::Breadcrumb)
    }

    pub fn go_parent(&mut self) -> Option<NavEvent> {
        let parent = self.current().parent()?.to_path_buf();
        self.navigate(parent, NavSource::Parent)
    }

    pub fn back(&mut self) -> Option<NavEvent> {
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
        if self.history.forward() {
            Some(NavEvent::Navigated {
                path: self.current().to_path_buf(),
                source: NavSource::HistoryForward,
            })
        } else {
            None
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
    use std::path::{Path, PathBuf};

    use super::{NavController, NavEvent, NavSource};

    #[test]
    fn parent_navigation_is_recorded_in_history() {
        let mut controller = NavController::new(PathBuf::from("/home/user/docs"));
        assert_eq!(
            controller.go_parent(),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user"),
                source: NavSource::Parent,
            })
        );
        assert!(controller.can_go_back());
        assert_eq!(
            controller.back(),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user/docs"),
                source: NavSource::HistoryBack,
            })
        );
        assert_eq!(
            controller.forward(),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user"),
                source: NavSource::HistoryForward,
            })
        );
    }

    #[test]
    fn root_has_no_parent() {
        let mut controller = NavController::new(PathBuf::from("/"));
        assert!(controller.go_parent().is_none());
        assert!(!controller.can_go_back());
    }

    #[test]
    fn breadcrumb_navigation_uses_clicked_path() {
        let mut controller = NavController::new(PathBuf::from("/home/user/docs"));
        assert_eq!(
            controller.go_breadcrumb(Path::new("/home")),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home"),
                source: NavSource::Breadcrumb,
            })
        );
        assert!(controller.go_breadcrumb(Path::new("/home")).is_none());
    }

    #[test]
    fn location_commit_and_cancel_close_the_bar() {
        let mut controller = NavController::new(PathBuf::from("/home/user"));
        assert_eq!(controller.open_location(), Some(NavEvent::LocationOpened));
        assert!(controller.location().is_open());
        assert_eq!(
            controller.cancel_location(),
            Some(NavEvent::LocationCancelled)
        );
        assert!(!controller.location().is_open());

        assert_eq!(controller.open_location(), Some(NavEvent::LocationOpened));
        controller.set_location_text("~/Music");
        assert_eq!(
            controller.commit_location(Some(Path::new("/home/user"))),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user/Music"),
                source: NavSource::Location,
            })
        );
        assert!(!controller.location().is_open());
        assert_eq!(controller.current(), Path::new("/home/user/Music"));
    }

    #[test]
    fn empty_location_keeps_current_directory() {
        let mut controller = NavController::new(PathBuf::from("/home/user"));
        controller.open_location();
        controller.set_location_text("");
        assert!(controller.commit_location(None).is_none());
        assert_eq!(controller.current(), Path::new("/home/user"));
    }
}
