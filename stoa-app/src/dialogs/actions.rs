use gpui::{App, KeyBinding};

use crate::actions::{Cancel, Confirm};

pub const DIALOG_CONTEXT: &str = "dialog";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(DIALOG_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(DIALOG_CONTEXT)),
    ]);
}
