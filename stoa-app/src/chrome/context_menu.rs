use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{Action, App, InteractiveElement, ParentElement, SharedString, Styled, div};
use gpui_component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, h_flex};

use crate::actions;
use crate::keymap::{Keymap, KeymapContext};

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
    ToggleSidebar,
    ShowSettings,
    ShowProperties,
    PinCurrentFolder,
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
        Self::ToggleSidebar,
        Self::ShowSettings,
        Self::ShowProperties,
        Self::PinCurrentFolder,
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
            Self::ToggleSidebar => "Toggle sidebar",
            Self::ShowSettings => "Settings",
            Self::ShowProperties => "Properties",
            Self::PinCurrentFolder => "Pin current folder",
        }
    }

    pub fn action_name(self) -> &'static str {
        match self {
            Self::Open => "stoa::Open",
            Self::Parent => "stoa::GoToParent",
            Self::HistoryBack => "stoa::GoBack",
            Self::HistoryForward => "stoa::GoForward",
            Self::LocationBar => "stoa::OpenLocation",
            Self::Search => "stoa::StartFilter",
            Self::FocusNext => "stoa::MoveDown",
            Self::FocusPrevious => "stoa::MoveUp",
            Self::SelectAll => "stoa::SelectAll",
            Self::ToggleSelection => "stoa::ToggleSelection",
            Self::NewFolder => "stoa::CreateFolder",
            Self::Rename => "stoa::Rename",
            Self::Copy => "stoa::Copy",
            Self::Cut => "stoa::Cut",
            Self::Paste => "stoa::Paste",
            Self::Trash => "stoa::Trash",
            Self::Delete => "stoa::DeletePermanently",
            Self::Undo => "stoa::Undo",
            Self::ToggleHidden => "stoa::ToggleHidden",
            Self::Preview => "stoa::TogglePreview",
            Self::SortByName => "stoa::SortByName",
            Self::SortBySize => "stoa::SortBySize",
            Self::SortByDate => "stoa::SortByDate",
            Self::SortByKind => "stoa::SortByType",
            Self::ToggleSidebar => "stoa::ToggleSidebar",
            Self::ShowSettings => "stoa::ShowSettings",
            Self::ShowProperties => "stoa::ShowProperties",
            Self::PinCurrentFolder => "stoa::PinCurrentFolder",
        }
    }

    pub fn canonical_action(self) -> Box<dyn Action> {
        actions::action_by_name(self.action_name())
            .expect("ChromeAction maps to a canonical stoa action")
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
    ChromeAction::ToggleSidebar,
    ChromeAction::ShowSettings,
    ChromeAction::ShowProperties,
    ChromeAction::PinCurrentFolder,
];
const SORT: &[ChromeAction] = &[
    ChromeAction::SortByName,
    ChromeAction::SortBySize,
    ChromeAction::SortByDate,
    ChromeAction::SortByKind,
];

pub const ACTION_GROUPS: &[&[ChromeAction]] = &[NAVIGATION, SELECTION, OPERATIONS, VIEW, SORT];
pub const GROUP_HEADINGS: &[&str] = &["Navigation", "Selection", "Operations", "View", "Sort"];
pub const ALL: &[ChromeAction] = ChromeAction::ALL;

pub trait ShortcutProvider {
    fn shortcut(&self, action: ChromeAction) -> Option<String>;
}

pub struct KeymapShortcutProvider {
    keymap: Keymap,
    context: KeymapContext,
}

impl KeymapShortcutProvider {
    pub fn new(keymap: &Keymap) -> Self {
        Self::in_context(keymap, KeymapContext::List)
    }

    pub fn in_context(keymap: &Keymap, context: KeymapContext) -> Self {
        Self {
            keymap: keymap.clone(),
            context,
        }
    }
}

impl ShortcutProvider for KeymapShortcutProvider {
    fn shortcut(&self, action: ChromeAction) -> Option<String> {
        self.keymap
            .shortcut_label(action.action_name(), self.context)
            .map(|label| label.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Action {
        action: ChromeAction,
        label: String,
        shortcut: Option<String>,
    },
    Heading(String),
    Separator,
}

type InvokeAction = Rc<dyn Fn(ChromeAction, &mut App)>;

pub struct ContextMenuBindings {
    shortcuts: Rc<dyn ShortcutProvider>,
    invoke: Option<InvokeAction>,
}

impl ContextMenuBindings {
    pub fn new(shortcuts: Rc<dyn ShortcutProvider>, invoke: InvokeAction) -> Self {
        Self {
            shortcuts,
            invoke: Some(invoke),
        }
    }

    pub fn from_provider(shortcuts: Rc<dyn ShortcutProvider>) -> Self {
        Self {
            shortcuts,
            invoke: None,
        }
    }

    pub fn from_keymap(keymap: &Keymap) -> Self {
        Self::from_provider(Rc::new(KeymapShortcutProvider::new(keymap)))
    }
}

pub fn menu_entries(shortcuts: &dyn ShortcutProvider) -> Vec<MenuEntry> {
    debug_assert_eq!(ACTION_GROUPS.len(), GROUP_HEADINGS.len());
    let mut entries = Vec::new();
    for (index, group) in ACTION_GROUPS.iter().enumerate() {
        if index > 0 {
            entries.push(MenuEntry::Separator);
        }
        entries.push(MenuEntry::Heading(GROUP_HEADINGS[index].to_owned()));
        entries.extend(group.iter().copied().map(|action| MenuEntry::Action {
            action,
            label: action.label().to_owned(),
            shortcut: shortcuts.shortcut(action),
        }));
    }
    entries
}

pub fn with_context_menu<E>(
    mut element: E,
    bindings: ContextMenuBindings,
) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
{
    let id = element.interactivity().element_id.clone();
    let element = match id {
        Some(id) => element.id(id),
        None => element.id("stoa-context-menu"),
    };
    element.context_menu(move |menu, _, _| {
        let entries = menu_entries(bindings.shortcuts.as_ref());
        let mut menu = menu;
        for entry in entries {
            match entry {
                MenuEntry::Action {
                    action,
                    label,
                    shortcut,
                } => {
                    menu = append_action(menu, action, label, shortcut, bindings.invoke.as_ref());
                }
                MenuEntry::Heading(label) => {
                    menu = menu.label(SharedString::from(label));
                }
                MenuEntry::Separator => {
                    menu = menu.separator();
                }
            }
        }
        menu
    })
}

pub fn with_keymap_context_menu<E>(element: E, keymap: &Keymap) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
{
    with_context_menu(element, ContextMenuBindings::from_keymap(keymap))
}

fn append_action(
    menu: PopupMenu,
    action: ChromeAction,
    label: String,
    shortcut: Option<String>,
    invoke: Option<&InvokeAction>,
) -> PopupMenu {
    let label = SharedString::from(label);
    let shortcut = shortcut.map(SharedString::from);
    let item = PopupMenuItem::element(move |_, cx| {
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
    });
    let item = match invoke {
        Some(invoke) => {
            let invoke = Rc::clone(invoke);
            item.on_click(move |_, _, cx| invoke(action, cx))
        }
        None => item.action(action.canonical_action()),
    };
    menu.item(item)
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
                MenuEntry::Heading(_) | MenuEntry::Separator => None,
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

    #[test]
    fn keymap_shortcuts_come_from_the_shared_keymap() {
        let provider = KeymapShortcutProvider::new(&Keymap::defaults());
        assert_eq!(
            provider.shortcut(ChromeAction::Copy).as_deref(),
            Some("Ctrl+C")
        );
        assert_eq!(
            provider.shortcut(ChromeAction::Open).as_deref(),
            Some("Enter")
        );
        assert_eq!(
            provider.shortcut(ChromeAction::Rename).as_deref(),
            Some("F2")
        );
    }

    #[test]
    fn keymap_shortcuts_follow_user_overrides() {
        let keymap = Keymap::from_toml("version = 1\n[global]\n\"ctrl-y\" = \"stoa::Copy\"\n")
            .expect("valid keymap");
        let provider = KeymapShortcutProvider::new(&keymap);
        assert_eq!(
            provider.shortcut(ChromeAction::Copy).as_deref(),
            Some("Ctrl+Y")
        );
        assert_eq!(provider.shortcut(ChromeAction::Open), None);
    }

    #[test]
    fn chrome_actions_dispatch_canonical_stoa_actions() {
        for action in ChromeAction::ALL {
            let name = action.action_name();
            assert!(name.starts_with("stoa::"));
            assert!(actions::ACTION_NAMES.contains(&name));
            assert_eq!(action.canonical_action().name(), name);
        }
    }

    #[test]
    fn context_menu_uses_keymap_shortcut_labels() {
        let provider = KeymapShortcutProvider::new(&Keymap::defaults());
        let entries = menu_entries(&provider);
        let copy = entries.iter().find_map(|entry| match entry {
            MenuEntry::Action {
                action: ChromeAction::Copy,
                shortcut,
                ..
            } => shortcut.as_deref(),
            _ => None,
        });
        assert_eq!(copy, Some("Ctrl+C"));
    }

    #[test]
    fn context_menu_shows_group_headings_and_separates_sort() {
        assert_eq!(
            GROUP_HEADINGS,
            &["Navigation", "Selection", "Operations", "View", "Sort"]
        );

        let entries = menu_entries(&FullKeymap);
        let headings: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Heading(label) => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(headings.as_slice(), GROUP_HEADINGS);

        let groups: Vec<Vec<ChromeAction>> =
            entries
                .into_iter()
                .fold(
                    Vec::<Vec<ChromeAction>>::new(),
                    |mut groups, entry| match entry {
                        MenuEntry::Heading(_) => {
                            groups.push(Vec::new());
                            groups
                        }
                        MenuEntry::Action { action, .. } => {
                            groups
                                .last_mut()
                                .expect("heading before actions")
                                .push(action);
                            groups
                        }
                        MenuEntry::Separator => groups,
                    },
                );
        let expected: Vec<Vec<ChromeAction>> =
            ACTION_GROUPS.iter().map(|group| group.to_vec()).collect();
        assert_eq!(groups, expected);
    }
}
