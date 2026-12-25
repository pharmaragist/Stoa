//! Embedded searchable Keyboard Shortcuts view rendered inside the preview sidebar.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::Icon;
use gpui_component::IconName;
use gpui_component::input::{InputEvent, InputState};
use gpui_kit_assets::IconName as AssetIcon;

use crate::chrome::{placeholder, render_panel_header, render_panel_search_field};
use crate::keymap::{Keymap, KeymapContext};
use crate::settings_view::m3_group_radii;

struct ShortcutRow {
    action: &'static str,
    label: &'static str,
    shortcut: SharedString,
    search_key: String,
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("stoa::ToggleCommandPalette", "Command palette"),
    ("stoa::OpenLocation", "Open location bar"),
    ("stoa::StartFilter", "Filter / search"),
    ("stoa::GlobalSearch", "Global search"),
    ("stoa::Refresh", "Refresh folder"),
    ("stoa::ToggleHidden", "Toggle hidden files"),
    ("stoa::ViewAsList", "List view"),
    ("stoa::ViewAsGrid", "Grid view"),
    ("stoa::CreateFolder", "New folder"),
    ("stoa::Rename", "Rename"),
    ("stoa::Duplicate", "Duplicate"),
    ("stoa::Copy", "Copy"),
    ("stoa::CopyLocation", "Copy path"),
    ("stoa::Cut", "Cut"),
    ("stoa::Paste", "Paste"),
    ("stoa::SelectAll", "Select all"),
    ("stoa::Trash", "Move to Trash"),
    ("stoa::DeletePermanently", "Delete permanently"),
    ("stoa::Undo", "Undo"),
    ("stoa::OpenTerminal", "Open terminal here"),
    ("stoa::OpenDiskCleanup", "Disk Cleanup"),
    ("stoa::OpenConverter", "Convert files"),
    ("stoa::TogglePreview", "Toggle preview panel"),
    ("stoa::TogglePeekModal", "Quick Look / Peek"),
    ("stoa::ToggleSidebar", "Toggle sidebar"),
    ("stoa::ToggleSplit", "Toggle split view"),
    ("stoa::ToggleZoomPane", "Zoom active pane"),
    ("stoa::NewTab", "New tab"),
    ("stoa::CloseTab", "Close tab"),
    ("stoa::ReopenTab", "Reopen closed tab"),
    ("stoa::NextTab", "Next tab"),
    ("stoa::PreviousTab", "Previous tab"),
    ("stoa::ShowSettings", "Open settings"),
    ("stoa::ShowKeybindings", "Keyboard shortcuts"),
];

pub struct KeybindingsView {
    search_input: Entity<InputState>,
    query: SharedString,
    rows: Vec<ShortcutRow>,
    visible_indices: Vec<usize>,
    on_close: Rc<dyn Fn(&mut App)>,
    focus_handle: FocusHandle,
    _sub: Subscription,
}

impl Focusable for KeybindingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl KeybindingsView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        on_close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let keymap = Keymap::defaults();
        let rows: Vec<ShortcutRow> = SHORTCUTS
            .iter()
            .map(|&(action, label)| {
                let shortcut = keymap
                    .shortcut_label(action, KeymapContext::List)
                    .or_else(|| keymap.shortcut_label(action, KeymapContext::Global))
                    .unwrap_or_else(|| SharedString::new_static("—"));
                let search_key = format!(
                    "{} {} {}",
                    label.to_lowercase(),
                    action.to_lowercase(),
                    shortcut.to_lowercase()
                );
                ShortcutRow {
                    action,
                    label,
                    shortcut,
                    search_key,
                }
            })
            .collect();
        let visible_indices = (0..rows.len()).collect();

        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SharedString::new_static("Search shortcuts…"))
        });
        let _sub = cx.subscribe(&search_input, |this: &mut Self, input, event: &InputEvent, cx| {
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
            search_input,
            query: SharedString::new_static(""),
            rows,
            visible_indices,
            on_close: Rc::new(on_close),
            focus_handle: cx.focus_handle(),
            _sub,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn rebuild_visible(&mut self) {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            self.visible_indices = (0..self.rows.len()).collect();
        } else {
            self.visible_indices = self
                .rows
                .iter()
                .enumerate()
                .filter_map(|(ix, row)| row.search_key.contains(&q).then_some(ix))
                .collect();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.on_close)(cx);
    }
}

impl Render for KeybindingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let roles = crate::theme::color_roles(cx);
        let card_bg = roles.surface_container_high();
        let card_hover = roles.surface_container_highest();
        let badge_bg = roles.on_surface().alpha(0.08);
        let badge_fg = roles.on_surface_variant();
        let title_fg = roles.on_surface();
        let keycap_bg = roles.on_surface().alpha(0.08);

        let body = if self.visible_indices.is_empty() {
            placeholder(
                &tokens,
                AssetIcon::Keyboard,
                "No matching shortcuts",
                "Try a different action name or key.",
            )
            .into_any_element()
        } else {
            let count = self.visible_indices.len();
            div()
                .id("keybindings-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(tokens.spacing.md)
                .pb(tokens.spacing.lg)
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(self.visible_indices.iter().enumerate().map(|(pos, &ix)| {
                    let row = &self.rows[ix];
                    let (top_r, bottom_r) = m3_group_radii(pos, count);
                    div()
                        .w_full()
                        .min_w_0()
                        .px(tokens.spacing.md)
                        .py(px(18.))
                        .rounded_t(top_r)
                        .rounded_b(bottom_r)
                        .bg(card_bg)
                        .hover(move |s| s.bg(card_hover))
                        .flex()
                        .items_center()
                        .gap(tokens.spacing.md)
                        .child(
                            div()
                                .w(px(36.))
                                .h(px(36.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(badge_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::empty()
                                        .path(AssetIcon::Keyboard.path())
                                        .w(px(16.))
                                        .h(px(16.))
                                        .text_color(badge_fg),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(tokens.typography.md.size)
                                        .line_height(tokens.typography.md.line_height)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(title_fg)
                                        .child(row.label),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(tokens.typography.xs.size)
                                        .line_height(tokens.typography.xs.line_height)
                                        .text_color(badge_fg)
                                        .child(row.action),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(tokens.spacing.md)
                                .py(tokens.spacing.xs)
                                .rounded_full()
                                .bg(keycap_bg)
                                .text_size(tokens.typography.sm.size)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(title_fg)
                                .child(row.shortcut.clone()),
                        )
                }))
                .into_any_element()
        };

        div()
            .id("keybindings-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .pt(tokens.spacing.md)
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if !this.query.is_empty() {
                        this.query = SharedString::new_static("");
                        this.search_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.rebuild_visible();
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            .child(render_panel_header(
                "keybindings-back",
                SharedString::new_static("Keyboard Shortcuts"),
                Some(SharedString::new_static("~/.config/stoa/keymap.toml")),
                &tokens,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.close(cx);
                }),
            ))
            .child(render_panel_search_field(
                &self.search_input,
                Some(IconName::Search),
                &tokens,
            ))
            .when(self.query.is_empty(), |col| {
                col.child(
                    div()
                        .px(tokens.spacing.lg)
                        .text_size(tokens.typography.xs.size)
                        .text_color(roles.on_surface_variant())
                        .child("Edit bindings in ~/.config/stoa/keymap.toml"),
                )
            })
            .child(body)
    }
}
