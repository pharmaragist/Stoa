use std::fs;

use super::Keymap;
use super::KeymapContext;
use super::KeymapError;
use super::RELOAD_POLL_INTERVAL;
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
        keymap.shortcut_label("stoa::Copy", KeymapContext::Global),
        Some("Ctrl+C".into())
    );
    assert_eq!(
        keymap.shortcut_label("Copy", KeymapContext::Dialog),
        Some("Ctrl+C".into())
    );
    assert_eq!(
        keymap.shortcut_label("stoa::Open", KeymapContext::List),
        Some("Enter".into())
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
    let user = Keymap::from_toml("[global]\n\"ctrl-c\" = \"unbind\"\n").unwrap();
    let effective = Keymap::merged(&Keymap::defaults(), &user);
    assert!(
        effective
            .shortcut_labels("stoa::Copy", KeymapContext::Global)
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
fn reload_poll_fits_hot_reload_budget() {
    assert!(RELOAD_POLL_INTERVAL <= std::time::Duration::from_millis(100));
}
