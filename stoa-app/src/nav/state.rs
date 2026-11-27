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

    pub fn snapshot(&self) -> NavSnapshot {
        NavSnapshot {
            path: self.current().to_path_buf(),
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
    use std::path::{Path, PathBuf};

    use super::{NavCommand, NavController, NavEvent, NavSnapshot, NavSource};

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

    #[test]
    fn open_location_is_idempotent() {
        let mut controller = NavController::new(PathBuf::from("/home/user"));
        assert_eq!(controller.open_location(), Some(NavEvent::LocationOpened));
        controller.set_location_text("/tmp");
        assert!(controller.open_location().is_none());
        assert_eq!(controller.location().text(), "/tmp");
    }

    #[test]
    fn snapshot_reports_observable_navigation_state() {
        let mut controller = NavController::new(PathBuf::from("/home/user/docs"));
        assert_eq!(
            controller.snapshot(),
            NavSnapshot {
                path: PathBuf::from("/home/user/docs"),
                can_go_back: false,
                can_go_forward: false,
                location_open: false,
            }
        );
        controller.go_parent();
        assert_eq!(
            controller.snapshot(),
            NavSnapshot {
                path: PathBuf::from("/home/user"),
                can_go_back: true,
                can_go_forward: false,
                location_open: false,
            }
        );
        controller.back();
        assert_eq!(
            controller.snapshot(),
            NavSnapshot {
                path: PathBuf::from("/home/user/docs"),
                can_go_back: false,
                can_go_forward: true,
                location_open: false,
            }
        );
        controller.open_location();
        assert!(controller.snapshot().location_open);
    }

    #[test]
    fn navigation_commands_dismiss_location() {
        let mut controller = NavController::new(PathBuf::from("/home/user/docs"));
        controller.open_location();
        controller.set_location_text("/tmp");
        assert!(controller.apply(NavCommand::GoToParent, None).is_some());
        assert!(!controller.is_location_open());
        assert_eq!(controller.current(), Path::new("/home/user"));

        controller.open_location();
        assert!(controller.apply(NavCommand::GoBack, None).is_some());
        assert!(!controller.is_location_open());
        assert_eq!(controller.current(), Path::new("/home/user/docs"));

        controller.open_location();
        assert!(controller.apply(NavCommand::GoForward, None).is_some());
        assert!(!controller.is_location_open());
        assert_eq!(controller.current(), Path::new("/home/user"));

        controller.open_location();
        assert_eq!(
            controller.apply(NavCommand::NavigateToPath(PathBuf::from("/var")), None),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/var"),
                source: NavSource::Breadcrumb,
            })
        );
        assert!(!controller.is_location_open());
    }

    #[test]
    fn apply_routes_location_commands() {
        let mut controller = NavController::new(PathBuf::from("/home/user"));
        assert_eq!(
            controller.apply(NavCommand::OpenLocation, None),
            Some(NavEvent::LocationOpened)
        );
        controller.set_location_text("~/Music");
        assert_eq!(
            controller.apply(
                NavCommand::ConfirmLocation,
                Some(Path::new("/home/user"))
            ),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user/Music"),
                source: NavSource::Location,
            })
        );
        assert_eq!(
            controller.apply(NavCommand::OpenLocation, None),
            Some(NavEvent::LocationOpened)
        );
        assert_eq!(
            controller.apply(NavCommand::CancelLocation, None),
            Some(NavEvent::LocationCancelled)
        );
    }

    #[test]
    fn handle_action_routes_canonical_nav_actions() {
        use crate::actions::{
            CancelLocation, ConfirmLocation, GoBack as GoBackAction, GoForward as GoForwardAction,
            GoToParent, NavigateToPath, OpenLocation as OpenLocationAction,
        };

        let mut controller = NavController::new(PathBuf::from("/home/user/docs"));
        let parent = GoToParent;
        assert_eq!(
            controller.handle_action(&parent, None),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user"),
                source: NavSource::Parent,
            })
        );
        let back = GoBackAction;
        assert_eq!(
            controller.handle_action(&back, None),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user/docs"),
                source: NavSource::HistoryBack,
            })
        );
        let forward = GoForwardAction;
        assert_eq!(
            controller.handle_action(&forward, None),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user"),
                source: NavSource::HistoryForward,
            })
        );
        let navigate = NavigateToPath {
            path: PathBuf::from("/var"),
        };
        assert_eq!(
            controller.handle_action(&navigate, None),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/var"),
                source: NavSource::Breadcrumb,
            })
        );
        let open = OpenLocationAction;
        assert_eq!(
            controller.handle_action(&open, None),
            Some(NavEvent::LocationOpened)
        );
        controller.set_location_text("~/Music");
        let confirm = ConfirmLocation;
        assert_eq!(
            controller.handle_action(&confirm, Some(Path::new("/home/user"))),
            Some(NavEvent::Navigated {
                path: PathBuf::from("/home/user/Music"),
                source: NavSource::Location,
            })
        );
        let open_again = OpenLocationAction;
        controller.handle_action(&open_again, None);
        let cancel = CancelLocation;
        assert_eq!(
            controller.handle_action(&cancel, None),
            Some(NavEvent::LocationCancelled)
        );
    }
}
