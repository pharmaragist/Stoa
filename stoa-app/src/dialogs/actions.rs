use gpui::{App, KeyBinding};

pub use crate::actions::{
    ApplyToAll, Cancel, CancelOperation, Confirm, OverwriteConflict, RenameConflict, SkipConflict,
};
pub use crate::actions::{Cancel as CancelRename, Confirm as ConfirmRename};

pub const DIALOG_CONTEXT: &str = "dialog";
pub const RENAME_CONTEXT: &str = DIALOG_CONTEXT;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(DIALOG_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(DIALOG_CONTEXT)),
    ]);
}
