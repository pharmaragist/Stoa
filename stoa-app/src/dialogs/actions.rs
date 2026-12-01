use gpui::{App, KeyBinding};

use crate::actions::{Cancel, Confirm};

pub const DIALOG_CONTEXT: &str = "dialog";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(DIALOG_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(DIALOG_CONTEXT)),
    ]);
}

#[cfg(test)]
mod tests {
    use gpui::Action as _;

    use super::*;

    #[test]
    fn dialog_actions_resolve_to_canonical_names() {
        assert_eq!(Confirm.name(), "stoa::Confirm");
        assert_eq!(Cancel.name(), "stoa::Cancel");
        assert!(crate::actions::action_by_name("stoa::Confirm").is_some());
        assert!(crate::actions::action_by_name("stoa::Cancel").is_some());
        assert_eq!(
            DIALOG_CONTEXT,
            crate::keymap::KeymapContext::Dialog.as_str()
        );
    }
}
