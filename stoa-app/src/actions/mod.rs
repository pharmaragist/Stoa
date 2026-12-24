use std::path::PathBuf;

use gpui::Action;
use gpui::SharedString;
use gpui::actions;

fn canonical_bare(name: &str) -> &str {
    name.strip_prefix("stoa::").unwrap_or(name)
}

macro_rules! define_unit_actions {
    ($($name:ident),* $(,)?) => {
        actions!(stoa, [$($name),*]);

        pub const ACTION_NAMES: &[&str] = &[$(concat!("stoa::", stringify!($name))),*];

        pub fn canonical_name(name: &str) -> Option<SharedString> {
            match canonical_bare(name) {
                $(stringify!($name) => Some(SharedString::new_static(concat!("stoa::", stringify!($name)))),)*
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
    ReopenTab,
    Open,
    OpenInNewTab,
    ExtractArchive,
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
    GlobalSearch,
    ApplyFilter,
    ClearFilter,
    CreateFolder,
    Rename,
    Confirm,
    Cancel,
    Copy,
    CopyLocation,
    Duplicate,
    Cut,
    Paste,
    PasteIntoFolder,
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
    SortByModified,
    SortByCreated,
    SortByAccessed,
    SortByType,
    SortAscending,
    SortDescending,
    ToggleSortDirection,
    ToggleHidden,
    TogglePreview,
    ToggleSidebar,
    ToggleSplit,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    ShowSettings,
    OpenProperties,
    OpenTerminal,
    PinCurrentFolder,
    PinFolder,
    ViewAsList,
    ViewAsGrid,
    OpenWithSecondary,
    ChangeDefaultApp,
    ChooseApplication,
);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct NavigateToPath {
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct NewFromTemplate {
    pub template: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct OpenWith {
    pub desktop_entry: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = stoa, no_json)]
pub struct ExtensionAction {
    pub plugin: String,
    pub command: String,
}
