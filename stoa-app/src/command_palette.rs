//! Command palette (`ctrl-shift-p`).
//!
//! Precomputes all `stoa::*` commands once, renders an enlarged Spotlight-style
//! search field (`xl` typography) above generously spaced grouped rows (`lg`
//! labels, `54 px` row height) with live GPUI `Kbd` shortcuts and match
//! highlighting.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, Sizable as _, Size, h_flex};

use crate::actions::{self, ACTION_NAMES};
use crate::tasks::ResolvedTask;

const CATEGORY_ORDER: &[&str] = &[
    "Tasks",
    "Pane",
    "Tab",
    "Nav",
    "View",
    "Sort",
    "File",
    "Clipboard",
    "Search",
    "Ops",
    "Action",
];

enum EntryKind {
    Action(Rc<dyn Action>),
    Task(ResolvedTask),
}

struct PaletteEntry {
    category: &'static str,
    title: SharedString,
    search_key: String,
    icon: IconName,
    icon_path: Option<SharedString>,
    kind: EntryKind,
}

enum VisibleRow {
    Heading {
        label: &'static str,
        first: bool,
    },
    Item {
        entry_idx: usize,
        selectable_idx: usize,
    },
}

pub struct CommandPalette {
    focus_handle: FocusHandle,
    input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    entries: Vec<PaletteEntry>,
    visible: Vec<VisibleRow>,
    selectable: Vec<usize>,
    selected: usize,
    query: SharedString,
    on_close: Option<Rc<dyn Fn(&mut Window, &mut gpui::App)>>,
    on_run_task: Option<Rc<dyn Fn(ResolvedTask, &mut Window, &mut gpui::App)>>,
    _sub: Subscription,
}

impl CommandPalette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SharedString::new_static("Type a command or search…"))
        });
        let _sub = cx.subscribe(&input, |this: &mut Self, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let next = input.read(cx).value();
                if next != this.query {
                    this.query = next;
                    this.rebuild_visible();
                    cx.notify();
                }
            }
        });
        Self {
            focus_handle: cx.focus_handle(),
            input,
            scroll_handle: ScrollHandle::new(),
            entries: Vec::new(),
            visible: Vec::new(),
            selectable: Vec::new(),
            selected: 0,
            query: SharedString::default(),
            on_close: None,
            on_run_task: None,
            _sub,
        }
    }

    pub fn set_on_close(&mut self, handler: impl Fn(&mut Window, &mut gpui::App) + 'static) {
        self.on_close = Some(Rc::new(handler));
    }

    pub fn set_on_run_task(
        &mut self,
        handler: impl Fn(ResolvedTask, &mut Window, &mut gpui::App) + 'static,
    ) {
        self.on_run_task = Some(Rc::new(handler));
    }

    /// Replaces the dynamic `Tasks` entries loaded from `.stoa/tasks.toml` or
    /// the global `tasks.toml`, preserving the user's active filter query.
    pub fn set_tasks(&mut self, tasks: Vec<ResolvedTask>, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            self.entries = build_entries();
        }
        self.entries.retain(|entry| entry.category != "Tasks");
        let task_entries = tasks.into_iter().map(task_to_entry);
        self.entries.splice(0..0, task_entries);
        self.rebuild_visible();
        cx.notify();
    }

    /// Kept for compatibility with `Workspace`; live keybindings are read
    /// directly from GPUI's keymap via `Kbd::binding_for_action`.
    pub fn refresh_shortcuts(&mut self, _resolve: impl Fn(&str) -> Option<String>) {}

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            self.entries = build_entries();
        } else {
            self.entries.retain(|entry| entry.category != "Tasks");
        }
        self.query = SharedString::default();
        self.rebuild_visible();
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        self.selectable.clear();
        let needle = self.query.trim().to_lowercase();
        let mut current_category: Option<&'static str> = None;
        let mut first_section = true;

        for (entry_idx, entry) in self.entries.iter().enumerate() {
            if !needle.is_empty() && !entry.search_key.contains(&needle) {
                continue;
            }
            if current_category != Some(entry.category) {
                current_category = Some(entry.category);
                self.visible.push(VisibleRow::Heading {
                    label: entry.category,
                    first: first_section,
                });
                first_section = false;
            }
            let selectable_idx = self.selectable.len();
            self.selectable.push(entry_idx);
            self.visible.push(VisibleRow::Item {
                entry_idx,
                selectable_idx,
            });
        }
        self.selected = 0;
        self.scroll_handle.scroll_to_item(0);
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.selectable.len();
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, len as isize - 1) as usize;
        if next != self.selected {
            self.selected = next;
            if let Some(row_ix) = self.visible.iter().position(|row| {
                matches!(row, VisibleRow::Item { selectable_idx, .. } if *selectable_idx == next)
            }) {
                self.scroll_handle.scroll_to_item(row_ix);
            }
            cx.notify();
        }
    }

    fn run_entry(&self, entry_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(entry_idx) else {
            return;
        };
        match &entry.kind {
            EntryKind::Action(action) => {
                let action = action.boxed_clone();
                if let Some(on_close) = self.on_close.clone() {
                    on_close(window, cx);
                }
                window.dispatch_action(action, cx);
            }
            EntryKind::Task(task) => {
                let task = task.clone();
                if let Some(on_close) = self.on_close.clone() {
                    on_close(window, cx);
                }
                if let Some(on_run_task) = self.on_run_task.clone() {
                    on_run_task(task, window, cx);
                }
            }
        }
    }

    fn run_selected(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&entry_idx) = self.selectable.get(self.selected) {
            self.run_entry(entry_idx, window, cx);
        }
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_close) = self.on_close.clone() {
            on_close(window, cx);
        }
    }
}

impl Focusable for CommandPalette {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let roles = crate::theme::color_roles(cx);
        let hover_bg = roles.surface_container_highest().alpha(0.6);
        let selected_bg = tokens.colors.selection;
        let query = self.query.clone();
        let selected = self.selected;

        let list_body = if self.visible.is_empty() {
            div()
                .flex_1()
                .py(tokens.spacing.xxl)
                .px(tokens.spacing.xl)
                .flex()
                .items_center()
                .justify_center()
                .text_size(tokens.typography.lg.size)
                .text_color(roles.on_surface_variant())
                .child(SharedString::new_static("No matching commands"))
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .max_h(px(520.))
                .child(
                    div()
                        .id("stoa-command-palette-list")
                        .size_full()
                        .max_h(px(520.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll_handle)
                        .px(tokens.spacing.md)
                        .pt(tokens.spacing.sm)
                        .pb(tokens.spacing.lg)
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.xs)
                        .children(self.visible.iter().enumerate().map(|(row_ix, row)| match row {
                            VisibleRow::Heading { label, first } => div()
                                .id(("cmd-heading", row_ix))
                                .px(tokens.spacing.lg)
                                .when(!*first, |el| el.pt(tokens.spacing.xl))
                                .when(*first, |el| el.pt(tokens.spacing.sm))
                                .pb(tokens.spacing.sm)
                                .text_size(tokens.typography.sm.size)
                                .line_height(tokens.typography.sm.line_height)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(roles.on_surface_variant())
                                .child(SharedString::new_static(label))
                                .into_any_element(),
                            VisibleRow::Item {
                                entry_idx,
                                selectable_idx,
                            } => {
                                let entry = &self.entries[*entry_idx];
                                let is_selected = *selectable_idx == selected;
                                let run_idx = *entry_idx;
                                let (binding, badge) = match &entry.kind {
                                    EntryKind::Action(action) => (
                                        Kbd::binding_for_action(action.as_ref(), None, window)
                                            .or_else(|| {
                                                Kbd::global_binding_for_action(
                                                    action.as_ref(),
                                                    window,
                                                )
                                            }),
                                        None,
                                    ),
                                    EntryKind::Task(task) => (None, Some(task.source.label())),
                                };
                                let icon_color = if is_selected {
                                    roles.primary()
                                } else {
                                    roles.on_surface_variant()
                                };
                                let text_color = roles.on_surface();
                                let accent = roles.primary();

                                h_flex()
                                    .id(("cmd-item", row_ix))
                                    .w_full()
                                    .min_h(px(54.))
                                    .flex_shrink_0()
                                    .px(tokens.spacing.lg)
                                    .py(tokens.spacing.md)
                                    .items_center()
                                    .justify_between()
                                    .gap(tokens.spacing.lg)
                                    .rounded(tokens.radius.lg)
                                    .cursor_pointer()
                                    .when(is_selected, |el| el.bg(selected_bg))
                                    .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.run_entry(run_idx, window, cx);
                                    }))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(tokens.spacing.md)
                                            .child({
                                                let icon = match &entry.icon_path {
                                                    Some(path) => Icon::empty().path(path.clone()),
                                                    None => Icon::new(entry.icon.clone()),
                                                };
                                                icon.w(px(20.))
                                                    .h(px(20.))
                                                    .flex_none()
                                                    .text_color(icon_color)
                                            })
                                            .child(render_highlighted_label(
                                                &entry.title,
                                                &query,
                                                tokens.typography.lg.size,
                                                tokens.typography.lg.line_height,
                                                if is_selected {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    tokens.typography.md.weight
                                                },
                                                text_color,
                                                accent,
                                            )),
                                    )
                                    .when_some(binding, |el, kbd| el.child(kbd.flex_none()))
                                    .when_some(badge, |el, label| {
                                        el.child(
                                            div()
                                                .flex_none()
                                                .px(tokens.spacing.sm)
                                                .py(tokens.spacing.xxs)
                                                .rounded(tokens.radius.full)
                                                .bg(roles.surface_container_highest().alpha(0.75))
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_surface_variant())
                                                .child(SharedString::new_static(label)),
                                        )
                                    })
                                    .into_any_element()
                            }
                        })),
                )
                .child(Scrollbar::vertical(&self.scroll_handle))
                .into_any_element()
        };

        let search_bar = h_flex()
            .w_full()
            .flex_shrink_0()
            .px(tokens.spacing.xl)
            .py(tokens.spacing.lg)
            .items_center()
            .gap(tokens.spacing.lg)
            .border_b(tokens.spacing.hairline)
            .border_color(roles.outline_variant().alpha(0.35))
            .child(
                Icon::new(IconName::Search)
                    .w(px(22.))
                    .h(px(22.))
                    .flex_none()
                    .text_color(roles.primary()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(tokens.typography.xl.size)
                    .line_height(tokens.typography.xl.line_height)
                    .text_color(roles.on_surface())
                    .child(
                        Input::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .with_size(Size::Large)
                            .text_size(tokens.typography.xl.size)
                            .line_height(tokens.typography.xl.line_height)
                            .px_0()
                            .py_0()
                            .w_full(),
                    ),
            );

        let footer = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px(tokens.spacing.xl)
            .py(tokens.spacing.md)
            .border_t(tokens.spacing.hairline)
            .border_color(roles.outline_variant().alpha(0.35))
            .text_size(tokens.typography.sm.size)
            .line_height(tokens.typography.sm.line_height)
            .text_color(roles.on_surface_variant())
            .child(SharedString::new_static("↑↓ navigate · ↵ run · Esc close"))
            .child(SharedString::new_static("Command Palette"));

        div()
            .id("stoa-command-palette-overlay")
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(88.))
            .px(tokens.spacing.xl)
            .pb(tokens.spacing.xl)
            .bg(roles.scrim().alpha(0.48))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close(window, cx);
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "down" => {
                        cx.stop_propagation();
                        this.move_selection(1, cx);
                    }
                    "up" => {
                        cx.stop_propagation();
                        this.move_selection(-1, cx);
                    }
                    "pagedown" => {
                        cx.stop_propagation();
                        this.move_selection(6, cx);
                    }
                    "pageup" => {
                        cx.stop_propagation();
                        this.move_selection(-6, cx);
                    }
                    "home" => {
                        cx.stop_propagation();
                        let delta = -(this.selected as isize);
                        this.move_selection(delta, cx);
                    }
                    "end" => {
                        cx.stop_propagation();
                        let delta = this.selectable.len() as isize;
                        this.move_selection(delta, cx);
                    }
                    "enter" => {
                        cx.stop_propagation();
                        this.run_selected(window, cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("stoa-command-palette-card")
                    .w(px(740.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .rounded(tokens.radius.xl)
                    .bg(roles.surface_container_high())
                    .border_1()
                    .border_color(roles.outline_variant().alpha(0.4))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(search_bar)
                    .child(list_body)
                    .child(footer),
            )
    }
}

fn build_entries() -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    for &category in CATEGORY_ORDER {
        for &action_name in ACTION_NAMES {
            if action_name == "stoa::ToggleCommandPalette" {
                continue;
            }
            let (cat, title) = split_category_and_title(action_name);
            if cat != category {
                continue;
            }
            let Some(action) = actions::action_by_name(action_name) else {
                continue;
            };
            let icon = icon_override(action_name).unwrap_or_else(|| icon_for_category(category));
            let icon_path = match action_name {
                "stoa::OpenDiskCleanup" => Some(gpui_kit_assets::IconName::Broom.path()),
                "stoa::ShowKeybindings" => Some(gpui_kit_assets::IconName::Keyboard.path()),
                "stoa::OpenConverter" => Some(gpui_kit_assets::IconName::Repeat.path()),
                _ => None,
            };
            let search_key = format!(
                "{} {} {}",
                title.to_lowercase(),
                category.to_lowercase(),
                action_name.to_lowercase()
            );
            entries.push(PaletteEntry {
                category,
                title: SharedString::from(title),
                search_key,
                icon,
                icon_path,
                kind: EntryKind::Action(Rc::from(action)),
            });
        }
    }
    entries
}

fn task_to_entry(task: ResolvedTask) -> PaletteEntry {
    let tags = task.tags.join(" ");
    let search_key = format!(
        "{} {} {} {} task",
        task.label.to_lowercase(),
        task.command.to_lowercase(),
        tags.to_lowercase(),
        task.source.label().to_lowercase(),
    );
    PaletteEntry {
        category: "Tasks",
        title: SharedString::from(task.label.clone()),
        search_key,
        icon: IconName::SquareTerminal,
        icon_path: None,
        kind: EntryKind::Task(task),
    }
}

fn render_highlighted_label(
    label: &SharedString,
    query: &SharedString,
    size: gpui::Pixels,
    line_height: gpui::Pixels,
    weight: FontWeight,
    fg: gpui::Hsla,
    accent: gpui::Hsla,
) -> impl IntoElement {
    let base = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(size)
        .line_height(line_height)
        .font_weight(weight)
        .text_color(fg);
    let q = query.trim();
    if q.is_empty() {
        return base.child(label.clone());
    }
    let text = label.as_ref();
    let lower_text = text.to_lowercase();
    let lower_q = q.to_lowercase();
    let Some(start) = lower_text.find(&lower_q) else {
        return base.child(label.clone());
    };
    let end = (start + lower_q.len()).min(text.len());
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return base.child(label.clone());
    }
    base.child(
        h_flex()
            .min_w_0()
            .child(SharedString::from(text[..start].to_owned()))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(SharedString::from(text[start..end].to_owned())),
            )
            .child(SharedString::from(text[end..].to_owned())),
    )
}

fn split_category_and_title(action_name: &str) -> (&'static str, String) {
    let bare = action_name.strip_prefix("stoa::").unwrap_or(action_name);
    let words = split_camel_case(bare);
    let title = words.join(" ");
    let category = match bare {
        s if s.contains("Pane") || s.contains("Split") => "Pane",
        s if s.contains("Tab") => "Tab",
        s if s.starts_with("Sort") || s.contains("Sort") => "Sort",
        s if s.starts_with("View")
            || s.starts_with("Zoom")
            || s == "ResetZoom"
            || s.contains("Hidden")
            || s.contains("Preview")
            || s.contains("Sidebar")
            || s.contains("Icons")
            || s.contains("Thumbnails")
            || s.contains("StatusBar")
            || s.contains("Breadcrumbs")
            || s.contains("ReducedMotion") =>
        {
            "View"
        }
        s if s.starts_with("Go") || s.contains("Location") || s.starts_with("Move") => "Nav",
        s if s.contains("Filter") || s.contains("Search") => "Search",
        s if s.contains("Copy")
            || s.contains("Cut")
            || s.contains("Paste")
            || s.contains("Duplicate")
            || s == "ClearSelection" =>
        {
            "Clipboard"
        }
        s if s.contains("Trash")
            || s.contains("Delete")
            || s.contains("Rename")
            || s.contains("Create")
            || s.contains("Archive") =>
        {
            "File"
        }
        s if s.contains("Conflict") || s.contains("Operation") || s.contains("Cleanup") || s == "Undo" => "Ops",
        _ => "Action",
    };
    (category, title)
}

fn icon_for_category(category: &str) -> IconName {
    match category {
        "Pane" => IconName::LayoutDashboard,
        "Tab" => IconName::Plus,
        "Nav" => IconName::ArrowRight,
        "View" => IconName::Eye,
        "Sort" => IconName::SortAscending,
        "File" => IconName::File,
        "Clipboard" => IconName::Copy,
        "Search" => IconName::Search,
        "Ops" => IconName::Undo,
        _ => IconName::ChevronRight,
    }
}

fn icon_override(action_name: &str) -> Option<IconName> {
    match action_name {
        "stoa::ShowSettings" => Some(IconName::Settings),
        "stoa::CreateFolder" => Some(IconName::FolderOpen),
        "stoa::OpenTerminal" => Some(IconName::SquareTerminal),
        "stoa::Trash" | "stoa::DeletePermanently" | "stoa::GoTrash" => Some(IconName::Delete),
        "stoa::ToggleHidden" => Some(IconName::EyeOff),
        "stoa::ToggleIcons"
        | "stoa::ToggleThumbnails"
        | "stoa::ToggleFolderThumbnails"
        | "stoa::ToggleStatusBar"
        | "stoa::ToggleBreadcrumbs"
        | "stoa::ToggleReducedMotion" => Some(IconName::Eye),
        "stoa::ToggleSidebar" => Some(IconName::PanelLeft),
        "stoa::TogglePreview" => Some(IconName::PanelRight),
        "stoa::GlobalSearch" => Some(IconName::Search),
        "stoa::GoHome"
        | "stoa::GoDesktop"
        | "stoa::GoDocuments"
        | "stoa::GoDownloads"
        | "stoa::GoPictures"
        | "stoa::GoVideos"
        | "stoa::GoMusic" => Some(IconName::FolderOpen),
        "stoa::CopyFileNames" | "stoa::CopyLocation" => Some(IconName::Copy),
        "stoa::ToggleOperations" => Some(IconName::LayoutDashboard),
        _ => None,
    }
}

fn split_camel_case(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = input.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i].is_ascii_uppercase() && !bytes[i - 1].is_ascii_uppercase() {
            parts.push(&input[start..i]);
            start = i;
        }
    }
    if start < input.len() {
        parts.push(&input[start..]);
    }
    parts
}
