use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{App, InteractiveElement, ParentElement, SharedString, Styled, div};
use gpui_component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, h_flex};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChromeAction {
    Open,
    Parent,
    HistoryBack,
    HistoryForward,
    LocationBar,
    Search,
    FocusNext,
    FocusPrevious,
    SelectAll,
    ToggleSelection,
    NewFolder,
    Rename,
    Copy,
    Cut,
    Paste,
    Trash,
    Delete,
    Undo,
    ToggleHidden,
    Preview,
    SortByName,
    SortBySize,
    SortByDate,
    SortByKind,
}

impl ChromeAction {
    pub const ALL: &'static [Self] = &[
        Self::Open,
        Self::Parent,
        Self::HistoryBack,
        Self::HistoryForward,
        Self::LocationBar,
        Self::Search,
        Self::FocusNext,
        Self::FocusPrevious,
        Self::SelectAll,
        Self::ToggleSelection,
        Self::NewFolder,
        Self::Rename,
        Self::Copy,
        Self::Cut,
        Self::Paste,
        Self::Trash,
        Self::Delete,
        Self::Undo,
        Self::ToggleHidden,
        Self::Preview,
        Self::SortByName,
        Self::SortBySize,
        Self::SortByDate,
        Self::SortByKind,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Parent => "Parent folder",
            Self::HistoryBack => "Back",
            Self::HistoryForward => "Forward",
            Self::LocationBar => "Location bar",
            Self::Search => "Search",
            Self::FocusNext => "Next item",
            Self::FocusPrevious => "Previous item",
            Self::SelectAll => "Select all",
            Self::ToggleSelection => "Toggle selection",
            Self::NewFolder => "New folder",
            Self::Rename => "Rename",
            Self::Copy => "Copy",
            Self::Cut => "Cut",
            Self::Paste => "Paste",
            Self::Trash => "Move to trash",
            Self::Delete => "Delete permanently",
            Self::Undo => "Undo",
            Self::ToggleHidden => "Show hidden files",
            Self::Preview => "Preview",
            Self::SortByName => "Sort by name",
            Self::SortBySize => "Sort by size",
            Self::SortByDate => "Sort by date",
            Self::SortByKind => "Sort by type",
        }
    }
}

const NAVIGATION: &[ChromeAction] = &[
    ChromeAction::Open,
    ChromeAction::Parent,
    ChromeAction::HistoryBack,
    ChromeAction::HistoryForward,
    ChromeAction::LocationBar,
    ChromeAction::Search,
];
const SELECTION: &[ChromeAction] = &[
    ChromeAction::FocusNext,
    ChromeAction::FocusPrevious,
    ChromeAction::SelectAll,
    ChromeAction::ToggleSelection,
];
const OPERATIONS: &[ChromeAction] = &[
    ChromeAction::NewFolder,
    ChromeAction::Rename,
    ChromeAction::Copy,
    ChromeAction::Cut,
    ChromeAction::Paste,
    ChromeAction::Trash,
    ChromeAction::Delete,
    ChromeAction::Undo,
];
const VIEW: &[ChromeAction] = &[
    ChromeAction::ToggleHidden,
    ChromeAction::Preview,
    ChromeAction::SortByName,
    ChromeAction::SortBySize,
    ChromeAction::SortByDate,
    ChromeAction::SortByKind,
];

pub const ACTION_GROUPS: &[&[ChromeAction]] = &[NAVIGATION, SELECTION, OPERATIONS, VIEW];
pub const ALL: &[ChromeAction] = ChromeAction::ALL;

pub trait ShortcutProvider {
    fn shortcut(&self, action: ChromeAction) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Action {
        action: ChromeAction,
        label: String,
        shortcut: Option<String>,
    },
    Separator,
}

pub struct ContextMenuBindings {
    shortcuts: Rc<dyn ShortcutProvider>,
    invoke: Rc<dyn Fn(ChromeAction, &mut App)>,
}

impl ContextMenuBindings {
    pub fn new(
        shortcuts: Rc<dyn ShortcutProvider>,
        invoke: Rc<dyn Fn(ChromeAction, &mut App)>,
    ) -> Self {
        Self { shortcuts, invoke }
    }
}

pub fn menu_entries(shortcuts: &dyn ShortcutProvider) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for group in ACTION_GROUPS {
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.extend(group.iter().copied().map(|action| MenuEntry::Action {
            action,
            label: action.label().to_owned(),
            shortcut: shortcuts.shortcut(action),
        }));
    }
    entries
}

pub fn with_context_menu<E>(
    element: E,
    bindings: ContextMenuBindings,
) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
{
    element
        .id("stoa-context-menu")
        .context_menu(move |menu, _, _| {
            let entries = menu_entries(bindings.shortcuts.as_ref());
            let mut menu = menu;
            for entry in entries {
                match entry {
                    MenuEntry::Action {
                        action,
                        label,
                        shortcut,
                    } => {
                        menu =
                            append_action(menu, action, label, shortcut, bindings.invoke.clone());
                    }
                    MenuEntry::Separator => {
                        menu = menu.separator();
                    }
                }
            }
            menu
        })
}

fn append_action(
    menu: PopupMenu,
    action: ChromeAction,
    label: String,
    shortcut: Option<String>,
    invoke: Rc<dyn Fn(ChromeAction, &mut App)>,
) -> PopupMenu {
    let label = SharedString::from(label);
    let shortcut = shortcut.map(SharedString::from);
    menu.item(
        PopupMenuItem::element(move |_, cx| {
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_4()
                .child(label.clone())
                .when_some(shortcut.clone(), |this, shortcut| {
                    this.child(
                        div()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground)
                            .child(shortcut),
                    )
                })
        })
        .on_click(move |_, _, cx| invoke(action, cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FullKeymap;

    impl ShortcutProvider for FullKeymap {
        fn shortcut(&self, action: ChromeAction) -> Option<String> {
            Some(format!("{action:?}"))
        }
    }

    struct PartialKeymap;

    impl ShortcutProvider for PartialKeymap {
        fn shortcut(&self, action: ChromeAction) -> Option<String> {
            (action == ChromeAction::Copy).then(|| "Ctrl+C".to_owned())
        }
    }

    #[test]
    fn context_menu_offers_every_keymap_action_once() {
        let entries = menu_entries(&FullKeymap);
        let actions: Vec<ChromeAction> = entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Action { action, .. } => Some(*action),
                MenuEntry::Separator => None,
            })
            .collect();

        assert_eq!(actions, ChromeAction::ALL);
        assert_eq!(
            ACTION_GROUPS
                .iter()
                .flat_map(|group| group.iter().copied())
                .count(),
            ChromeAction::ALL.len()
        );
    }

    #[test]
    fn context_menu_labels_come_from_the_shortcut_provider() {
        let entries = menu_entries(&FullKeymap);
        let mut checked = 0;
        for entry in entries {
            if let MenuEntry::Action {
                action,
                label,
                shortcut,
            } = entry
            {
                assert_eq!(label, action.label());
                assert_eq!(shortcut.as_deref(), Some(format!("{action:?}").as_str()));
                checked += 1;
            }
        }
        assert_eq!(checked, ChromeAction::ALL.len());
    }

    #[test]
    fn context_menu_keeps_actions_without_a_binding() {
        let entries = menu_entries(&PartialKeymap);
        let copy = entries.iter().find_map(|entry| match entry {
            MenuEntry::Action {
                action: ChromeAction::Copy,
                shortcut,
                ..
            } => shortcut.as_deref(),
            _ => None,
        });
        let rename = entries.iter().find_map(|entry| match entry {
            MenuEntry::Action {
                action: ChromeAction::Rename,
                shortcut,
                ..
            } => shortcut.as_deref(),
            _ => None,
        });

        assert_eq!(copy, Some("Ctrl+C"));
        assert_eq!(rename, None);
    }
}
