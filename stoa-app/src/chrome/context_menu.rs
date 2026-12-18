use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, App, ImageSource, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, img, px,
};
use gpui_component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, h_flex};

use crate::actions;
use crate::extensions::ExtensionMenu;
use crate::keymap::{Keymap, KeymapContext};
use crate::open_with::App as OpenWithApp;
use crate::system_icons;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChromeAction {
    Open,
    NewFolder,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    SelectAll,
    ToggleHidden,
    SortByName,
    SortByModified,
    SortByCreated,
    SortByAccessed,
    SortBySize,
    SortByType,
    SortAscending,
    SortDescending,
    ShowProperties,
    ShowSettings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuNode {
    Action(ChromeAction),
    OpenWith,
    Extensions,
    Templates,
    Submenu {
        label: &'static str,
        items: &'static [MenuNode],
    },
    Separator,
}

/// Sort choices shared by every context-menu target.
const SORT_MENU: &[MenuNode] = &[
    MenuNode::Action(ChromeAction::SortByName),
    MenuNode::Action(ChromeAction::SortByModified),
    MenuNode::Action(ChromeAction::SortByCreated),
    MenuNode::Action(ChromeAction::SortByAccessed),
    MenuNode::Action(ChromeAction::SortBySize),
    MenuNode::Action(ChromeAction::SortByType),
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::SortAscending),
    MenuNode::Action(ChromeAction::SortDescending),
];

const SORT_BY: MenuNode = MenuNode::Submenu {
    label: "Sort by",
    items: SORT_MENU,
};

/// Menu shown when the right-click lands on empty list space: only actions
/// that make sense without an item selection.
pub const BACKGROUND_MENU: &[MenuNode] = &[
    MenuNode::Submenu {
        label: "New",
        items: &[
            MenuNode::Action(ChromeAction::NewFolder),
            MenuNode::Separator,
            MenuNode::Templates,
        ],
    },
    MenuNode::Action(ChromeAction::Paste),
    MenuNode::Separator,
    SORT_BY,
    MenuNode::Action(ChromeAction::ToggleHidden),
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::SelectAll),
    MenuNode::Action(ChromeAction::ShowSettings),
];

/// Menu for a single selected file or folder.
pub const ITEM_MENU: &[MenuNode] = &[
    MenuNode::Action(ChromeAction::Open),
    MenuNode::OpenWith,
    MenuNode::Extensions,
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::Cut),
    MenuNode::Action(ChromeAction::Copy),
    MenuNode::Action(ChromeAction::Rename),
    MenuNode::Action(ChromeAction::Trash),
    MenuNode::Separator,
    SORT_BY,
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::ShowProperties),
];

/// Menu for two or more selected entries: no single-item-only actions.
pub const MULTI_MENU: &[MenuNode] = &[
    MenuNode::Action(ChromeAction::Open),
    MenuNode::OpenWith,
    MenuNode::Extensions,
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::Cut),
    MenuNode::Action(ChromeAction::Copy),
    MenuNode::Action(ChromeAction::Rename),
    MenuNode::Action(ChromeAction::Trash),
    MenuNode::Separator,
    SORT_BY,
    MenuNode::Separator,
    MenuNode::Action(ChromeAction::ShowProperties),
];

/// Which surface the menu was opened on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuTarget {
    Background,
    Items { multiple: bool },
}

impl MenuTarget {
    pub fn for_selection(count: usize) -> Self {
        if count == 0 {
            Self::Background
        } else {
            Self::Items {
                multiple: count > 1,
            }
        }
    }
}

pub const MENU_ACTIONS: &[ChromeAction] = &[
    ChromeAction::Open,
    ChromeAction::NewFolder,
    ChromeAction::Cut,
    ChromeAction::Copy,
    ChromeAction::Paste,
    ChromeAction::Rename,
    ChromeAction::Trash,
    ChromeAction::SelectAll,
    ChromeAction::ToggleHidden,
    ChromeAction::SortByName,
    ChromeAction::SortByModified,
    ChromeAction::SortByCreated,
    ChromeAction::SortByAccessed,
    ChromeAction::SortBySize,
    ChromeAction::SortByType,
    ChromeAction::SortAscending,
    ChromeAction::SortDescending,
    ChromeAction::ShowProperties,
    ChromeAction::ShowSettings,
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
            Self::SortByCreated => "Created",
            Self::SortByAccessed => "Accessed",
            Self::SortBySize => "Size",
            Self::SortByType => "Type",
            Self::SortAscending => "Ascending",
            Self::SortDescending => "Descending",
            Self::ShowProperties => "Properties",
            Self::SelectAll => "Select All",
            Self::ToggleHidden => "Show Hidden Files",
            Self::ShowSettings => "Settings…",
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
            Self::SortByCreated => "stoa::SortByCreated",
            Self::SortByAccessed => "stoa::SortByAccessed",
            Self::SortBySize => "stoa::SortBySize",
            Self::SortByType => "stoa::SortByType",
            Self::SortAscending => "stoa::SortAscending",
            Self::SortDescending => "stoa::SortDescending",
            Self::ShowProperties => "stoa::ShowProperties",
            Self::SelectAll => "stoa::SelectAll",
            Self::ToggleHidden => "stoa::ToggleHidden",
            Self::ShowSettings => "stoa::ShowSettings",
        }
    }

    pub fn canonical_action(self) -> Option<Box<dyn Action>> {
        actions::action_by_name(self.action_name())
    }
}

pub trait ShortcutProvider {
    fn shortcut(&self, action: ChromeAction) -> Option<String>;
}

/// Shortcut labels for menu rows, resolved from a keymap snapshot.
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
    Template {
        label: SharedString,
        path: PathBuf,
    },
    OpenWith {
        label: SharedString,
        desktop_entry: PathBuf,
        icon: Option<String>,
    },
    ExtensionAction {
        label: SharedString,
        icon: Option<String>,
        plugin: String,
        command: String,
    },
    ChangeDefault,
    OtherApplication,
    Submenu {
        label: SharedString,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

pub type OpenWithProvider = Rc<dyn Fn(&App) -> Vec<OpenWithApp>>;
pub type ExtensionMenuProvider = Rc<dyn Fn(&App) -> Vec<ExtensionMenu>>;

#[derive(Clone)]
pub struct ContextMenuBindings {
    shortcuts: Rc<dyn ShortcutProvider>,
    open_with: Option<OpenWithProvider>,
    extensions: Option<ExtensionMenuProvider>,
}

impl ContextMenuBindings {
    pub fn new(shortcuts: Rc<dyn ShortcutProvider>) -> Self {
        Self {
            shortcuts,
            open_with: None,
            extensions: None,
        }
    }

    pub fn with_open_with(mut self, provider: OpenWithProvider) -> Self {
        self.open_with = Some(provider);
        self
    }

    pub fn with_extensions(mut self, provider: ExtensionMenuProvider) -> Self {
        self.extensions = Some(provider);
        self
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

pub fn menu_entries_for(
    target: MenuTarget,
    shortcuts: &dyn ShortcutProvider,
    templates: &[PathBuf],
    open_with: &[OpenWithApp],
    extensions: &[ExtensionMenu],
) -> Vec<MenuEntry> {
    let layout = match target {
        MenuTarget::Background => BACKGROUND_MENU,
        MenuTarget::Items { multiple: false } => ITEM_MENU,
        MenuTarget::Items { multiple: true } => MULTI_MENU,
    };
    build_entries(layout, shortcuts, templates, open_with, extensions)
}

fn build_entries(
    nodes: &[MenuNode],
    shortcuts: &dyn ShortcutProvider,
    templates: &[PathBuf],
    open_with: &[OpenWithApp],
    extensions: &[ExtensionMenu],
) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for node in nodes {
        match node {
            MenuNode::Action(action) => {
                if let Some(entry) = action_entry(*action, shortcuts) {
                    entries.push(entry);
                }
            }
            MenuNode::OpenWith => {
                let mut items: Vec<MenuEntry> = open_with
                    .iter()
                    .map(|app| MenuEntry::OpenWith {
                        label: SharedString::from(app.name.clone()),
                        desktop_entry: app.desktop_entry.clone(),
                        icon: app.icon.clone(),
                    })
                    .collect();
                if !items.is_empty() {
                    items.push(MenuEntry::Separator);
                }
                items.push(MenuEntry::ChangeDefault);
                items.push(MenuEntry::OtherApplication);
                entries.push(MenuEntry::Submenu {
                    label: SharedString::new_static("Open With"),
                    entries: items,
                });
            }
            MenuNode::Extensions => {
                for menu in extensions {
                    let sub_entries: Vec<MenuEntry> = menu
                        .entries
                        .iter()
                        .map(|entry| MenuEntry::ExtensionAction {
                            label: SharedString::from(entry.label.clone()),
                            icon: entry.icon.clone(),
                            plugin: menu.plugin.clone(),
                            command: entry.command.clone(),
                        })
                        .collect();
                    if !sub_entries.is_empty() {
                        entries.push(MenuEntry::Submenu {
                            label: SharedString::from(menu.label.clone()),
                            entries: sub_entries,
                        });
                    }
                }
            }
            MenuNode::Templates => {
                entries.extend(templates.iter().filter_map(|path| {
                    let label = path.file_name()?.to_string_lossy().into_owned();
                    Some(MenuEntry::Template {
                        label: SharedString::from(label),
                        path: path.clone(),
                    })
                }));
            }
            MenuNode::Submenu { label, items } => {
                let sub_entries = build_entries(items, shortcuts, templates, open_with, extensions);
                if !sub_entries.is_empty() {
                    entries.push(MenuEntry::Submenu {
                        label: SharedString::new_static(label),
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

/// Attaches a context menu whose entries depend on what was clicked: empty
/// space, one item, or a multi-item selection.
pub fn with_target_context_menu<E>(
    element: E,
    bindings: ContextMenuBindings,
    target: MenuTarget,
) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
{
    with_dynamic_context_menu(element, bindings, move |_| target)
}

/// Like [`with_target_context_menu`], but the target is resolved when the menu
/// opens, so the entries match the selection at click time.
pub fn with_dynamic_context_menu<E, F>(
    mut element: E,
    bindings: ContextMenuBindings,
    target: F,
) -> ContextMenu<gpui::Stateful<E>>
where
    E: InteractiveElement + ParentElement + Styled,
    F: Fn(&App) -> MenuTarget + 'static,
{
    let id = element
        .interactivity()
        .element_id
        .clone()
        .unwrap_or_else(|| "stoa-context-menu".into());
    element.id(id).context_menu(move |menu, window, cx| {
        let templates = crate::templates::files();
        let open_with = bindings
            .open_with
            .as_ref()
            .map_or_else(Vec::new, |provider| provider(cx));
        let extensions = bindings
            .extensions
            .as_ref()
            .map_or_else(Vec::new, |provider| provider(cx));
        render_menu(
            menu,
            menu_entries_for(
                target(cx),
                bindings.shortcuts.as_ref(),
                &templates,
                &open_with,
                &extensions,
            ),
            window,
            cx,
        )
    })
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
                menu.item(menu_item(
                    SharedString::new_static(label),
                    shortcut,
                    None,
                    canonical,
                ))
            }
            MenuEntry::Template { label, path } => {
                let new_file = actions::NewFromTemplate { template: path };
                menu.item(menu_item(label, None, None, Box::new(new_file)))
            }
            MenuEntry::OpenWith {
                label,
                desktop_entry,
                icon,
            } => {
                let open_with = actions::OpenWith { desktop_entry };
                menu.item(menu_item(label, None, icon, Box::new(open_with)))
            }
            MenuEntry::ExtensionAction {
                label,
                icon,
                plugin,
                command,
            } => {
                let action = actions::ExtensionAction { plugin, command };
                menu.item(menu_item(label, None, icon, Box::new(action)))
            }
            MenuEntry::ChangeDefault => menu.item(menu_item(
                SharedString::new_static("Change Default…"),
                None,
                None,
                Box::new(actions::ChangeDefaultApp),
            )),
            MenuEntry::OtherApplication => menu.item(menu_item(
                SharedString::new_static("Other Application…"),
                None,
                None,
                Box::new(actions::ChooseApplication),
            )),
        };
    }
    menu
}

/// A menu row that acts on either mouse button. `PopupMenuItem` only binds
/// left clicks, so a right click on a row would otherwise just highlight it
/// and wait for a second click.
fn menu_item(
    label: SharedString,
    shortcut: Option<SharedString>,
    icon: Option<String>,
    action: Box<dyn Action>,
) -> PopupMenuItem {
    let shortcut_action = action.boxed_clone();
    PopupMenuItem::element(move |_, cx| {
        let tokens = cx.theme().semantic_tokens();
        let right_click_action = shortcut_action.boxed_clone();
        h_flex()
            .id(label.clone())
            .w_full()
            .py(px(1.))
            .items_center()
            .gap_4()
            .on_aux_click(move |event, window, cx| {
                if !event.is_secondary() {
                    return;
                }
                window.dispatch_action(right_click_action.boxed_clone(), cx);
                window.dispatch_action(Box::new(gpui_base::actions::Cancel), cx);
            })
            .child(
                h_flex()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .when_some(icon.clone(), |this, icon| {
                        this.child(
                            img(ImageSource::Resource(system_icons::icon_resource(&icon)))
                                .w(px(16.))
                                .h(px(16.))
                                .flex_none(),
                        )
                    })
                    .child(
                        div()
                            .text_size(tokens.typography.sm.size)
                            .child(label.clone()),
                    ),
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
    .action(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoShortcuts;

    impl ShortcutProvider for NoShortcuts {
        fn shortcut(&self, _: ChromeAction) -> Option<String> {
            None
        }
    }

    fn submenu<'a>(entries: &'a [MenuEntry], label: &str) -> &'a [MenuEntry] {
        entries
            .iter()
            .find_map(|entry| match entry {
                MenuEntry::Submenu {
                    label: name,
                    entries,
                } if name.as_ref() == label => Some(entries.as_slice()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing submenu {label}"))
    }

    #[test]
    fn templates_follow_a_separator_and_open_with_lists_apps() {
        let templates = [PathBuf::from("/home/u/Templates/Letter.odt")];
        let apps = [OpenWithApp {
            name: "Text Editor".to_owned(),
            desktop_entry: PathBuf::from("/usr/share/applications/editor.desktop"),
            icon: Some("editor".to_owned()),
        }];
        let entries =
            menu_entries_for(MenuTarget::Background, &NoShortcuts, &templates, &apps, &[]);

        let new = submenu(&entries, "New");
        assert!(matches!(
            new,
            [
                MenuEntry::Action {
                    action: ChromeAction::NewFolder,
                    ..
                },
                MenuEntry::Separator,
                MenuEntry::Template { label, .. },
            ] if label.as_ref() == "Letter.odt"
        ));
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: ChromeAction::Paste,
                ..
            }
        )));
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: ChromeAction::Open,
                ..
            }
        )));
    }

    #[test]
    fn item_menu_offers_open_with_and_sort() {
        let apps = [OpenWithApp {
            name: "Text Editor".to_owned(),
            desktop_entry: PathBuf::from("/usr/share/applications/editor.desktop"),
            icon: Some("editor".to_owned()),
        }];
        let entries = menu_entries_for(
            MenuTarget::Items { multiple: false },
            &NoShortcuts,
            &[],
            &apps,
            &[],
        );
        let has_open_with = entries.iter().any(|entry| match entry {
            MenuEntry::Submenu { label, .. } => label.as_ref() == "Open With",
            MenuEntry::OpenWith { .. } => true,
            _ => false,
        });
        assert!(has_open_with);
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: ChromeAction::Paste,
                ..
            }
        )));
        let sort = submenu(&entries, "Sort by");
        assert!(sort.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: ChromeAction::SortByModified,
                ..
            }
        )));
    }

    #[test]
    fn every_target_exposes_the_sort_submenu() {
        let expected = [
            ChromeAction::SortByName,
            ChromeAction::SortByModified,
            ChromeAction::SortByCreated,
            ChromeAction::SortByAccessed,
            ChromeAction::SortBySize,
            ChromeAction::SortByType,
            ChromeAction::SortAscending,
            ChromeAction::SortDescending,
        ];
        for target in [
            MenuTarget::Background,
            MenuTarget::Items { multiple: false },
            MenuTarget::Items { multiple: true },
        ] {
            let entries = menu_entries_for(target, &NoShortcuts, &[], &[], &[]);
            let sort = submenu(&entries, "Sort by");
            for action in expected {
                assert!(
                    sort.iter().any(|entry| matches!(
                        entry,
                        MenuEntry::Action { action: found, .. } if *found == action
                    )),
                    "{target:?} missing {action:?}"
                );
            }
        }
    }

    #[test]
    fn empty_templates_and_apps_leave_no_orphan_separator() {
        fn has_separator(entries: &[MenuEntry]) -> bool {
            entries.iter().any(|entry| match entry {
                MenuEntry::Separator => true,
                MenuEntry::Submenu { entries, .. } => has_separator(entries),
                _ => false,
            })
        }
        let background = menu_entries_for(MenuTarget::Background, &NoShortcuts, &[], &[], &[]);
        assert!(!has_separator(&submenu(&background, "New")));
        let items = menu_entries_for(
            MenuTarget::Items { multiple: false },
            &NoShortcuts,
            &[],
            &[],
            &[],
        );
        assert!(!has_separator(&submenu(&items, "Open With")));
    }

    #[test]
    fn item_menus_offer_extension_actions_but_background_does_not() {
        let extensions = [ExtensionMenu {
            plugin: "kdeconnect".to_owned(),
            label: "Send via KDE Connect".to_owned(),
            entries: vec![crate::extensions::ExtensionMenuEntry {
                label: "Send to 'realme 11' via KDE Connect".to_owned(),
                command: "abc123".to_owned(),
                icon: None,
            }],
        }];
        for target in [
            MenuTarget::Items { multiple: false },
            MenuTarget::Items { multiple: true },
        ] {
            let entries = menu_entries_for(target, &NoShortcuts, &[], &[], &extensions);
            let send = submenu(&entries, "Send via KDE Connect");
            assert!(matches!(
                send,
                [MenuEntry::ExtensionAction { label, plugin, command, .. }]
                    if label.as_ref() == "Send to 'realme 11' via KDE Connect"
                        && plugin == "kdeconnect"
                        && command == "abc123"
            ));
        }
        let background =
            menu_entries_for(MenuTarget::Background, &NoShortcuts, &[], &[], &extensions);
        assert!(!background.iter().any(|entry| matches!(
            entry,
            MenuEntry::Submenu { label, .. } if label.as_ref() == "Send via KDE Connect"
        )));
        let without_devices = menu_entries_for(
            MenuTarget::Items { multiple: false },
            &NoShortcuts,
            &[],
            &[],
            &[],
        );
        assert!(!without_devices.iter().any(|entry| matches!(
            entry,
            MenuEntry::Submenu { label, .. } if label.as_ref() == "Send via KDE Connect"
        )));
    }
}
