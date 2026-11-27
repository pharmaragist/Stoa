use std::path::PathBuf;

use gpui::Action;
use gpui::SharedString;
use gpui::actions;
use stoa_core::api::SortKey;

macro_rules! define_unit_actions {
    ($($name:ident),* $(,)?) => {
        actions!(stoa, [$($name),*]);

        pub const ACTION_NAMES: &[&str] = &[$(concat!("stoa::", stringify!($name))),*];

        pub fn canonical_name(name: &str) -> Option<SharedString> {
            let bare = name.strip_prefix("stoa::").unwrap_or(name);
            match bare {
                $(stringify!($name) => Some(SharedString::from(concat!("stoa::", stringify!($name)))),)*
                _ => None,
            }
        }

        pub fn action_by_name(name: &str) -> Option<Box<dyn Action>> {
            let bare = name.strip_prefix("stoa::").unwrap_or(name);
            match bare {
                $(stringify!($name) => Some(Box::new($name)),)*
                _ => None,
            }
        }
    };
}

define_unit_actions!(
    Open,
    GoToParent,
    GoBack,
    GoForward,
    OpenLocation,
    ConfirmLocation,
    CancelLocation,
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    ExtendSelectionUp,
    ExtendSelectionDown,
    SelectAll,
    ToggleSelection,
    StartFilter,
    ApplyFilter,
    ClearFilter,
    CreateFolder,
    Rename,
    Confirm,
    Cancel,
    Copy,
    Cut,
    Paste,
    SkipConflict,
    OverwriteConflict,
    RenameConflict,
    ApplyToAll,
    CancelOperation,
    Trash,
    DeletePermanently,
    Undo,
    SortByName,
    SortBySize,
    SortByDate,
    SortByType,
    ToggleSortDirection,
    ToggleHidden,
    TogglePreview,
    ShowContextMenu,
);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct NavigateToPath {
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct SetFilterQuery {
    pub query: SharedString,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct SetSortKey {
    pub key: SortKey,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct PreviewPaths {
    pub paths: Vec<PathBuf>,
}
