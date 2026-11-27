use std::path::PathBuf;

use gpui::Action;
use gpui::SharedString;
use gpui::actions;
use stoa_core::api::SortKey;

fn canonical_bare(name: &str) -> &str {
    let bare = name
        .strip_prefix("stoa::")
        .or_else(|| name.strip_prefix("nav::"))
        .or_else(|| name.strip_prefix("filter::"))
        .or_else(|| name.strip_prefix("stoa_rename::"))
        .unwrap_or(name);
    match bare {
        "GoParent" => "GoToParent",
        "BeginFilter" => "StartFilter",
        "ConfirmRename" => "Confirm",
        "CancelRename" => "Cancel",
        "SortByKind" => "SortByType",
        "Preview" => "TogglePreview",
        "MoveToStart" => "MoveToFirst",
        "MoveToEnd" => "MoveToLast",
        other => other,
    }
}

macro_rules! define_unit_actions {
    ($($name:ident),* $(,)?) => {
        actions!(stoa, [$($name),*]);

        pub const ACTION_NAMES: &[&str] = &[$(concat!("stoa::", stringify!($name))),*];

        pub fn canonical_name(name: &str) -> Option<SharedString> {
            match canonical_bare(name) {
                $(stringify!($name) => Some(SharedString::from(concat!("stoa::", stringify!($name)))),)*
                _ => None,
            }
        }

        pub fn action_by_name(name: &str) -> Option<Box<dyn Action>> {
            match canonical_bare(name) {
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
    MoveToFirst,
    MoveToLast,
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
    ToggleSidebar,
    ShowSettings,
    ShowProperties,
    PinCurrentFolder,
);

pub use self::Cancel as CancelRename;
pub use self::Confirm as ConfirmRename;
pub use self::GoToParent as GoParent;
pub use self::MoveToFirst as MoveToStart;
pub use self::MoveToLast as MoveToEnd;
pub use self::SortByType as SortByKind;
pub use self::StartFilter as BeginFilter;
pub use self::TogglePreview as Preview;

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
