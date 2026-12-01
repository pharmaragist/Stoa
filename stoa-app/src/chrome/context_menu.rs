use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{Action, InteractiveElement, ParentElement, SharedString, Styled, div, px};
use gpui_component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, h_flex};

use crate::actions;
use crate::keymap::{Keymap, KeymapContext};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChromeAction {
    Open,
    NewFolder,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    SortByName,
    SortByModified,
    SortBySize,
    SortByType,
    SortAscending,
    SortDescending,
    SortFoldersFirst,
    ShowProperties,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuNode {
    Action(ChromeAction),
    Submenu {
        label: &'static str,
        items: &'static [MenuNode],
    },
    Separator,
}

pub const MENU_LAYOUT: &[MenuNode] = &[
    MenuNode::Action(ChromeAction::Open),
    MenuNode::Separator,
    MenuNode::Submenu {
        label: "Sort by",
        items: &[
            MenuNode::Action(ChromeAction::SortByName),
            MenuNode::Action(ChromeAction::SortByModified),
            MenuNode::Action(ChromeAction::SortBySize),
            MenuNode::Action(ChromeAction::SortByType),
            MenuNode::Separator,
            MenuNode::Action(ChromeAction::SortAscending),
            MenuNode::Action(ChromeAction::SortDescending),
            MenuNode::Separator,
            MenuNode::Action(ChromeAction::SortFoldersFirst),
        ],
    },
    MenuNode::Submenu {
        label: "New",
        items: &[MenuNode::Action(ChromeAction::NewFolder)],
    },
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::Cut),
    MenuNode::Action(ChromeAction::Copy),
    MenuNode::Action(ChromeAction::Paste),
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::Rename),
    MenuNode::Action(ChromeAction::Trash),
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::ShowProperties),
];

pub const MENU_ACTIONS: &[ChromeAction] = &[
    ChromeAction::Open,
    ChromeAction::NewFolder,
    ChromeAction::Cut,
    ChromeAction::Copy,
    ChromeAction::Paste,
    ChromeAction::Rename,
    ChromeAction::Trash,
    ChromeAction::SortByName,
    ChromeAction::SortByModified,
    ChromeAction::SortBySize,
    ChromeAction::SortByType,
    ChromeAction::SortAscending,
    ChromeAction::SortDescending,
    ChromeAction::SortFoldersFirst,
    ChromeAction::ShowProperties,
];

impl ChromeAction {
    pub const ALL: &'static [Self] = MENU_ACTIONS;

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::NewFolder => "Folder",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Rename => "Rename",
            Self::Trash => "Move to Trash",
            Self::SortByName => "Name",
            Self::SortByModified => "Modified",
            Self::SortBySize => "Size",
            Self::SortByType => "Type",
            Self::SortAscending => "Ascending",
            Self::SortDescending => "Descending",
            Self::SortFoldersFirst => "Folders first",
            Self::ShowProperties => "Properties",
        }
    }

    pub fn action_name(self) -> &'static str {
        match self {
            Self::Open => "stoa::Open",
            Self::NewFolder => "stoa::CreateFolder",
            Self::Cut => "stoa::Cut",
            Self::Copy => "stoa::Copy",
            Self::Paste => "stoa::Paste",
            Self::Rename => "stoa::Rename",
            Self::Trash => "stoa::Trash",
            Self::SortByName => "stoa::SortByName",
            Self::SortByModified => "stoa::SortByModified",
            Self::SortBySize => "stoa::SortBySize",
            Self::SortByType => "stoa::SortByType",
            Self::SortAscending => "stoa::SortAscending",
            Self::SortDescending => "stoa::SortDescending",
            Self::SortFoldersFirst => "stoa::SortFoldersFirst",
            Self::ShowProperties => "stoa::ShowProperties",
        }
    }

    pub fn canonical_action(self) -> Option<Box<dyn Action>> {
        actions::action_by_name(self.action_name())
    }
}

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
            .map(Into::into)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Action {
        action: ChromeAction,
        label: &'static str,
        shortcut: Option<SharedString>,
    },
    Submenu {
        label: &'static str,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

pub struct ContextMenuBindings {
    shortcuts: Rc<dyn ShortcutProvider>,
}

impl ContextMenuBindings {
    pub fn new(shortcuts: Rc<dyn ShortcutProvider>) -> Self {
        Self { shortcuts }
    }

    pub fn from_keymap(keymap: &Keymap) -> Self {
        Self::new(Rc::new(KeymapShortcutProvider::new(keymap)))
    }
}

fn action_entry(action: ChromeAction, shortcuts: &dyn ShortcutProvider) -> Option<MenuEntry> {
    action.canonical_action()?;
    Some(MenuEntry::Action {
        action,
        label: action.label(),
        shortcut: shortcuts.shortcut(action).map(SharedString::from),
    })
}

pub fn menu_entries(shortcuts: &dyn ShortcutProvider) -> Vec<MenuEntry> {
    build_entries(MENU_LAYOUT, shortcuts)
}

fn build_entries(nodes: &[MenuNode], shortcuts: &dyn ShortcutProvider) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for node in nodes {
        match node {
            MenuNode::Action(action) => {
                if let Some(entry) = action_entry(*action, shortcuts) {
                    entries.push(entry);
                }
            }
            MenuNode::Submenu { label, items } => {
                let sub_entries = build_entries(items, shortcuts);
                if !sub_entries.is_empty() {
                    entries.push(MenuEntry::Submenu {
                        label,
                        entries: sub_entries,
                    });
                }
            }
            MenuNode::Separator => {
                if entries
                    .last()
                    .is_some_and(|e| !matches!(e, MenuEntry::Separator))
                {
                    entries.push(MenuEntry::Separator);
                }
            }
        }
    }
    if matches!(entries.last(), Some(MenuEntry::Separator)) {
        entries.pop();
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
    let id = element
        .interactivity()
        .element_id
        .clone()
        .unwrap_or_else(|| "stoa-context-menu".into());
    element.id(id).context_menu(move |menu, window, cx| {
        render_menu(menu, menu_entries(bindings.shortcuts.as_ref()), window, cx)
    })
}

pub fn with_keymap_context_menu<E>(element: E, keymap: &Keymap) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
{
    with_context_menu(element, ContextMenuBindings::from_keymap(keymap))
}

fn render_menu(
    mut menu: PopupMenu,
    entries: Vec<MenuEntry>,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<PopupMenu>,
) -> PopupMenu {
    let tokens = cx.theme().semantic_tokens();
    menu = menu
        .min_w(tokens.spacing.xxl * 6.)
        .max_w(tokens.spacing.xxl * 9.);

    for entry in entries {
        menu = match entry {
            MenuEntry::Separator => menu.separator(),
            MenuEntry::Submenu { label, entries } => {
                menu.submenu(label, window, cx, move |sub, window, cx| {
                    render_menu(sub, entries.clone(), window, cx)
                })
            }
            MenuEntry::Action {
                action,
                label,
                shortcut,
            } => {
                let Some(canonical) = action.canonical_action() else {
                    continue;
                };
                menu.item(menu_item(label, shortcut).action(canonical))
            }
        };
    }
    menu
}

fn menu_item(label: &'static str, shortcut: Option<SharedString>) -> PopupMenuItem {
    let label = SharedString::new_static(label);
    PopupMenuItem::element(move |_, cx| {
        let tokens = cx.theme().semantic_tokens();
        h_flex()
            .w_full()
            .py(px(1.))
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .text_size(tokens.typography.sm.size)
                    .child(label.clone()),
            )
            .when_some(shortcut.clone(), |this, shortcut| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(tokens.typography.xs.size)
                        .text_color(tokens.colors.muted_foreground)
                        .child(shortcut),
                )
            })
    })
}
