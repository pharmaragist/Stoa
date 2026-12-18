use std::fs;

use super::Keymap;
use super::KeymapContext;
use super::KeymapError;
use super::RELOAD_DEBOUNCE;
use super::UNBIND_ACTION;
use super::canonical_action_name;
use super::write_default_user_keymap;
use crate::actions;

const FIRST_KEYMAP: &str = r#"
version = 1
[global]
"ctrl-c" = "stoa::Copy"
[list]
"j" = "stoa::MoveDown"
"#;

const SECOND_KEYMAP: &str = r#"
version = 1
[global]
"ctrl-c" = "stoa::Paste"
[list]
"j" = "stoa::MoveUp"
"#;

#[test]
fn defaults_parse_without_conflicts() {
    let keymap = Keymap::defaults();
    assert!(keymap.bindings().len() > 40);
    for context in KeymapContext::ALL {
        assert!(keymap.bindings().any(|binding| binding.context == context));
    }
    assert_eq!(
        keymap.shortcut_label("stoa::Copy", KeymapContext::List),
        Some("Ctrl+C".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Confirm", KeymapContext::Dialog),
        Some("Enter".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Open", KeymapContext::List),
        Some("Enter".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::ViewAsList", KeymapContext::Global),
        Some("Ctrl+1".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::ViewAsGrid", KeymapContext::Global),
        Some("Ctrl+2".into())
    );
}

#[test]
fn right_arrow_moves_selection_instead_of_opening() {
    let keymap = Keymap::defaults();
    assert_eq!(
        keymap
            .action_for_key("right", KeymapContext::List)
            .as_deref(),
        Some("stoa::MoveRight")
    );
    assert_eq!(
        keymap
            .action_for_key("left", KeymapContext::List)
            .as_deref(),
        Some("stoa::MoveLeft")
    );
    assert_eq!(
        keymap
            .action_for_key("enter", KeymapContext::List)
            .as_deref(),
        Some("stoa::Open")
    );
}

#[test]
fn user_bindings_override_defaults() {
    let user = Keymap::from_toml(
        r#"
version = 1
[global]
"ctrl-c" = "stoa::Paste"
[list]
"j" = "stoa::MoveUp"
"k" = "stoa::MoveUp"
"#,
    )
    .unwrap();
    let effective = Keymap::merged(&Keymap::defaults(), &user);
    assert!(
        effective
            .shortcut_labels("stoa::Paste", KeymapContext::Global)
            .iter()
            .any(|label| label.as_ref() == "Ctrl+C")
    );
    assert!(
        effective
            .shortcut_labels("stoa::Copy", KeymapContext::Global)
            .is_empty()
    );
    let move_up = effective.shortcut_labels("stoa::MoveUp", KeymapContext::List);
    assert!(move_up.iter().any(|label| label.as_ref() == "J"));
    assert!(move_up.iter().any(|label| label.as_ref() == "K"));
    assert!(move_up.iter().any(|label| label.as_ref() == "Up"));
}

#[test]
fn duplicate_bindings_are_flagged() {
    let error = Keymap::from_toml(
        r#"
version = 1
[global]
"ctrl-shift-n" = "stoa::CreateFolder"
"shift-ctrl-n" = "stoa::Undo"
"#,
    )
    .unwrap_err();
    assert!(matches!(error, KeymapError::DuplicateBinding { .. }));
}

#[test]
fn overlapping_context_bindings_are_flagged() {
    let error = Keymap::from_toml(
        r#"
version = 1
[global]
"enter" = "stoa::Copy"
[list]
"enter" = "stoa::Open"
"#,
    )
    .unwrap_err();
    assert!(matches!(error, KeymapError::OverlappingBinding { .. }));
}

#[test]
fn invalid_bindings_are_rejected() {
    assert!(matches!(
        Keymap::from_toml("[global]\n\"ctrl-c\" = \"stoa::Missing\"\n").unwrap_err(),
        KeymapError::UnknownAction(_)
    ));
    assert!(matches!(
        Keymap::from_toml("[global]\n\"\" = \"stoa::Copy\"\n").unwrap_err(),
        KeymapError::InvalidKey { .. }
    ));
    assert!(matches!(
        Keymap::from_toml("version = 2\n").unwrap_err(),
        KeymapError::UnsupportedVersion { .. }
    ));
}

#[test]
fn unbind_removes_default_binding() {
    let user = Keymap::from_toml("[list]\n\"ctrl-c\" = \"unbind\"\n").unwrap();
    let effective = Keymap::merged(&Keymap::defaults(), &user);
    assert!(
        effective
            .shortcut_labels("stoa::Copy", KeymapContext::List)
            .is_empty()
    );
    assert!(
        !effective
            .bindings()
            .any(|binding| binding.key.as_ref() == "ctrl-c")
    );
}

#[test]
fn reload_tracks_file_changes_and_keeps_last_good_map() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("keymap.toml");
    fs::write(&path, FIRST_KEYMAP).unwrap();
    let mut keymap = Keymap::load(&path).unwrap();
    assert_eq!(
        keymap.shortcut_label("stoa::Copy", KeymapContext::Global),
        Some("Ctrl+C".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Open", KeymapContext::List),
        Some("Enter".into())
    );

    fs::write(&path, SECOND_KEYMAP).unwrap();
    assert!(keymap.reload_from_path(&path).unwrap());
    assert!(
        keymap
            .shortcut_labels("stoa::Paste", KeymapContext::Global)
            .iter()
            .any(|label| label.as_ref() == "Ctrl+C")
    );

    fs::write(&path, "[global]\n\"ctrl-c\" = \"stoa::Missing\"\n").unwrap();
    assert!(matches!(
        keymap.reload_from_path(&path),
        Err(KeymapError::UnknownAction(_))
    ));
    assert!(
        keymap
            .shortcut_labels("stoa::Paste", KeymapContext::Global)
            .iter()
            .any(|label| label.as_ref() == "Ctrl+C")
    );
}

#[test]
fn missing_user_file_falls_back_to_defaults() {
    let directory = tempfile::tempdir().unwrap();
    let keymap = Keymap::load(&directory.path().join("keymap.toml")).unwrap();
    assert_eq!(keymap, Keymap::defaults());
}

#[test]
fn reset_file_is_versioned_and_parseable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("keymap.toml");
    write_default_user_keymap(&path).unwrap();
    let source = fs::read_to_string(&path).unwrap();
    assert!(source.starts_with("version = 1"));
    assert_eq!(Keymap::from_toml(&source).unwrap(), Keymap::defaults());
}

#[test]
fn action_names_are_canonical() {
    assert_eq!(actions::canonical_name("Copy"), Some("stoa::Copy".into()));
    assert_eq!(
        actions::canonical_name("stoa::Copy"),
        Some("stoa::Copy".into())
    );
    assert!(actions::canonical_name("Missing").is_none());
    assert!(actions::action_by_name("stoa::Copy").is_some());
}

#[test]
fn reload_debounce_fits_hot_reload_budget() {
    assert!(RELOAD_DEBOUNCE <= std::time::Duration::from_millis(100));
}

#[test]
fn malformed_toml_is_rejected() {
    for source in [
        "this = [not valid",
        "version = \"one\"\n",
        "[global]\n\"ctrl-c\" = 7\n",
        "[unknown]\n\"ctrl-c\" = \"stoa::Copy\"\n",
    ] {
        assert!(
            matches!(
                Keymap::from_toml(source).unwrap_err(),
                KeymapError::Parse(_)
            ),
            "expected parse error for {source:?}"
        );
    }
}

#[test]
fn unreadable_user_file_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    assert!(matches!(
        Keymap::load(directory.path()),
        Err(KeymapError::Read { .. })
    ));
}

#[test]
fn canonical_names_resolve_to_stoa_actions() {
    for name in actions::ACTION_NAMES {
        assert_eq!(canonical_action_name(name), Some((*name).into()));
        let bare = name.strip_prefix("stoa::").unwrap();
        assert_eq!(canonical_action_name(bare), Some((*name).into()));
    }
    assert_eq!(canonical_action_name("  COPY  "), Some("stoa::Copy".into()));
    assert!(canonical_action_name("GoParent").is_none());
    assert!(canonical_action_name("nav::GoBack").is_none());
    assert!(canonical_action_name("filter::BeginFilter").is_none());
    for unbind in ["unbind", "noaction", UNBIND_ACTION, "stoa::NoAction"] {
        assert_eq!(canonical_action_name(unbind), Some(UNBIND_ACTION.into()));
    }
    assert!(canonical_action_name("Missing").is_none());
}

#[test]
fn bindings_are_stored_as_canonical_actions() {
    let keymap = Keymap::from_toml("[global]\n\"f5\" = \"stoa::StartFilter\"\n").unwrap();
    let binding = keymap
        .bindings()
        .find(|binding| binding.key.as_ref() == "f5")
        .unwrap();
    assert_eq!(binding.action.as_ref(), "stoa::StartFilter");
    assert_eq!(binding.canonical_action().as_ref(), "stoa::StartFilter");
    assert!(binding.gpu_action().is_ok());
    assert_eq!(
        keymap
            .action_for_key("f5", KeymapContext::Global)
            .as_deref(),
        Some("stoa::StartFilter")
    );
}

#[test]
fn non_overlapping_contexts_can_share_a_key() {
    let keymap = Keymap::from_toml(
        r#"
version = 1
[list]
"enter" = "stoa::Open"
[search]
"enter" = "stoa::ApplyFilter"
"#,
    )
    .unwrap();
    assert_eq!(keymap.bindings().len(), 2);
    assert_eq!(
        keymap
            .action_for_key("enter", KeymapContext::List)
            .as_deref(),
        Some("stoa::Open")
    );
    assert_eq!(
        keymap
            .action_for_key("enter", KeymapContext::Search)
            .as_deref(),
        Some("stoa::ApplyFilter")
    );
    assert_eq!(KeymapContext::parse("list"), Some(KeymapContext::List));
    assert_eq!(KeymapContext::parse("unknown"), None);
}

#[test]
fn lookups_and_labels_are_context_scoped() {
    let keymap = Keymap::defaults();
    assert_eq!(keymap.action_for_key("j", KeymapContext::List), None);
    assert_eq!(keymap.action_for_key("j", KeymapContext::Search), None);
    assert_eq!(
        keymap
            .action_for_key("ctrl-c", KeymapContext::List)
            .as_deref(),
        Some("stoa::Copy")
    );
    assert_eq!(keymap.action_for_key("enter", KeymapContext::Global), None);
    assert_eq!(
        keymap.shortcut_label("stoa::Open", KeymapContext::Dialog),
        None
    );
    assert_eq!(
        keymap.shortcut_label("stoa::ApplyFilter", KeymapContext::List),
        None
    );
    assert_eq!(
        keymap.shortcut_label("stoa::ApplyFilter", KeymapContext::Search),
        Some("Enter".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Confirm", KeymapContext::Dialog),
        Some("Enter".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Copy", KeymapContext::List),
        Some("Ctrl+C".into())
    );
}

#[test]
fn user_overrides_are_context_scoped() {
    let defaults = Keymap::defaults();

    let global = Keymap::from_toml("[global]\n\"l\" = \"stoa::Copy\"\n").unwrap();
    let effective = Keymap::merged(&defaults, &global);
    let copy_in_list = effective.shortcut_labels("stoa::Copy", KeymapContext::List);
    assert!(copy_in_list.iter().any(|label| label.as_ref() == "L"));
    let open_in_list = effective.shortcut_labels("stoa::Open", KeymapContext::List);
    assert!(!open_in_list.iter().any(|label| label.as_ref() == "L"));
    assert!(open_in_list.iter().any(|label| label.as_ref() == "Enter"));

    let list = Keymap::from_toml("[list]\n\"f5\" = \"stoa::Copy\"\n").unwrap();
    let effective = Keymap::merged(&defaults, &list);
    assert!(
        effective
            .shortcut_labels("stoa::Copy", KeymapContext::List)
            .iter()
            .any(|label| label.as_ref() == "F5")
    );
    assert!(
        !effective
            .shortcut_labels("stoa::Copy", KeymapContext::Search)
            .iter()
            .any(|label| label.as_ref() == "F5")
    );
    assert_eq!(effective.binding_for_key("f5", KeymapContext::Search), None);

    for unbind in ["noaction", UNBIND_ACTION] {
        let user = Keymap::from_toml(&format!("[global]\n\"ctrl-c\" = \"{unbind}\"\n")).unwrap();
        let effective = Keymap::merged(&defaults, &user);
        assert_eq!(
            effective.action_for_key("ctrl-c", KeymapContext::Global),
            None
        );
        assert!(!effective.bindings().any(|b| b.key.as_ref() == "ctrl-c"));
    }
}
