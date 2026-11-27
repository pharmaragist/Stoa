use gpui::{App, KeyBinding};

pub const RENAME_CONTEXT: &str = "stoa-rename";

gpui::actions!(stoa_rename, [ConfirmRename, CancelRename]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", ConfirmRename, Some(RENAME_CONTEXT)),
        KeyBinding::new("escape", CancelRename, Some(RENAME_CONTEXT)),
    ]);
}
