//! Disk Cleanup sidepanel module.
//!
//! Scans either safe, regeneratable user caches or the largest entries in the
//! current directory off the foreground thread with cancellation and mount
//! boundary guards. Nothing is auto-selected or silently removed: the user
//! explicitly picks items and confirms moving them to Trash.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Size, h_flex};

use crate::chrome::{
    SidebarPillState, defer_with_window, render_panel_header, render_panel_search_field,
    render_pill_tabs, render_usage_bar,
};
use crate::dialogs::{open_alert_dialog, open_confirm_dialog};
use crate::display::{display_name_owned, display_path, format_size};
use crate::file_info;

const MAX_ITEMS: usize = 120;
const MAX_ENTRIES_PER_ITEM: usize = 50_000;
const MAX_LARGE_SCAN_ENTRIES: usize = 100_000;
const MIN_LARGE_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB
const MIN_FALLBACK_FILE_BYTES: u64 = 1024 * 1024; // 1 MiB
const MIN_BLOAT_DIR_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB
const MAX_SCAN_DEPTH: usize = 10;
const SCOPE_LABELS: &[&str] = &["Safe Caches", "Large Items"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CleanupScope {
    #[default]
    SafeCaches,
    LargeItems,
}

impl CleanupScope {
    const ALL: [Self; 2] = [Self::SafeCaches, Self::LargeItems];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SortField {
    #[default]
    Size,
    Name,
}

struct CleanupEntry {
    path: PathBuf,
    name: SharedString,
    detail: SharedString,
    search_key: String,
    size_bytes: u64,
    size_label: SharedString,
    is_dir: bool,
}

struct ScanOutput {
    entries: Vec<CleanupEntry>,
    fs_used: Option<f32>,
    fs_summary: Option<SharedString>,
}

type RevealCallback = Rc<dyn Fn(PathBuf, &mut Window, &mut App) + 'static>;
type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

pub struct DiskCleanupView {
    scope: CleanupScope,
    scope_pill: SidebarPillState,
    sort_field: SortField,
    sort_desc: bool,
    current_dir: PathBuf,
    window: AnyWindowHandle,
    filter_input: Entity<InputState>,
    query: SharedString,
    entries: Vec<CleanupEntry>,
    visible_indices: Vec<usize>,
    selected: HashSet<PathBuf>,
    fs_used: Option<f32>,
    fs_summary: Option<SharedString>,
    selection_summary: SharedString,
    subtitle: SharedString,
    scanning: bool,
    cleaning: bool,
    generation: u64,
    cancel: Arc<AtomicBool>,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
    on_reveal: RevealCallback,
    on_close: CloseCallback,
    _sub: Subscription,
}

impl DiskCleanupView {
    pub fn new(
        current_dir: PathBuf,
        initial_scope: CleanupScope,
        window: &mut Window,
        cx: &mut App,
        on_reveal: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        let handle = window.window_handle();
        let initial_index = CleanupScope::ALL
            .iter()
            .position(|&s| s == initial_scope)
            .unwrap_or(0);
        cx.new(|cx| {
            let filter_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(SharedString::new_static("Filter by name or path…"))
            });
            let _sub = cx.subscribe(&filter_input, |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let next = input.read(cx).value();
                    if next != this.query {
                        this.query = next;
                        this.rebuild_visible();
                        cx.notify();
                    }
                }
            });
            let mut this = Self {
                scope: initial_scope,
                scope_pill: SidebarPillState::new(initial_index),
                sort_field: SortField::Size,
                sort_desc: true,
                current_dir,
                window: handle,
                filter_input,
                query: SharedString::default(),
                entries: Vec::new(),
                visible_indices: Vec::new(),
                selected: HashSet::new(),
                fs_used: None,
                fs_summary: None,
                selection_summary: SharedString::new_static("Nothing selected"),
                subtitle: SharedString::new_static("Scanning…"),
                scanning: false,
                cleaning: false,
                generation: 0,
                cancel: Arc::new(AtomicBool::new(false)),
                scroll_handle: ScrollHandle::new(),
                focus_handle: cx.focus_handle(),
                on_reveal: Rc::new(on_reveal),
                on_close: Rc::new(on_close),
                _sub,
            };
            this.start_scan(cx);
            this
        })
    }

    fn cancel_scan(&mut self) -> Arc<AtomicBool> {
        self.cancel.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        self.cancel = next.clone();
        next
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let cancel = self.cancel_scan();
        let scope = self.scope;
        let current_dir = self.current_dir.clone();
        self.scanning = true;
        self.entries.clear();
        self.visible_indices.clear();
        self.selected.clear();
        self.refresh_summaries();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { scan(scope, &current_dir, &cancel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.scanning = false;
                this.entries = output.entries;
                this.fs_used = output.fs_used;
                this.fs_summary = output.fs_summary;
                this.rebuild_visible();
                this.refresh_summaries();
                cx.notify();
            });
        })
        .detach();
    }

    fn set_scope(&mut self, scope: CleanupScope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.start_scan(cx);
    }

    fn toggle_sort(&mut self, field: SortField, cx: &mut Context<Self>) {
        if self.sort_field == field {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_field = field;
            self.sort_desc = field == SortField::Size;
        }
        self.rebuild_visible();
        cx.notify();
    }

    fn rebuild_visible(&mut self) {
        let needle = self.query.trim().to_lowercase();
        self.visible_indices.clear();
        for (idx, entry) in self.entries.iter().enumerate() {
            if needle.is_empty() || entry.search_key.contains(&needle) {
                self.visible_indices.push(idx);
            }
        }
        let entries = &self.entries;
        let sort_field = self.sort_field;
        let sort_desc = self.sort_desc;
        self.visible_indices.sort_by(|&a, &b| {
            let ord = match sort_field {
                SortField::Size => entries[a]
                    .size_bytes
                    .cmp(&entries[b].size_bytes)
                    .then_with(|| entries[a].search_key.cmp(&entries[b].search_key)),
                SortField::Name => entries[a].search_key.cmp(&entries[b].search_key),
            };
            if sort_desc { ord.reverse() } else { ord }
        });
        self.scroll_handle.scroll_to_item(0);
    }

    fn refresh_summaries(&mut self) {
        let total_bytes: u64 = self
            .entries
            .iter()
            .fold(0u64, |acc, entry| acc.saturating_add(entry.size_bytes));
        self.subtitle = if self.scanning {
            SharedString::new_static("Scanning…")
        } else if self.entries.is_empty() {
            SharedString::new_static("Nothing to clean")
        } else {
            let noun = if self.entries.len() == 1 {
                "item"
            } else {
                "items"
            };
            SharedString::from(format!(
                "{} {noun} · {}",
                self.entries.len(),
                format_size(total_bytes)
            ))
        };

        let mut selected_count = 0usize;
        let mut selected_bytes = 0u64;
        for entry in &self.entries {
            if self.selected.contains(&entry.path) {
                selected_count += 1;
                selected_bytes = selected_bytes.saturating_add(entry.size_bytes);
            }
        }
        self.selection_summary = if selected_count == 0 {
            SharedString::new_static("Nothing selected")
        } else {
            let noun = if selected_count == 1 {
                "item"
            } else {
                "items"
            };
            SharedString::from(format!(
                "{selected_count} {noun} · {}",
                format_size(selected_bytes)
            ))
        };
    }

    fn toggle_selected(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.cleaning {
            return;
        }
        if !self.selected.remove(path) {
            self.selected.insert(path.to_path_buf());
        }
        self.refresh_summaries();
        cx.notify();
    }

    fn select_all_visible(&mut self, cx: &mut Context<Self>) {
        if self.cleaning {
            return;
        }
        let mut changed = false;
        for &idx in &self.visible_indices {
            if self.selected.insert(self.entries[idx].path.clone()) {
                changed = true;
            }
        }
        if changed {
            self.refresh_summaries();
            cx.notify();
        }
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.cleaning || self.selected.is_empty() {
            return;
        }
        self.selected.clear();
        self.refresh_summaries();
        cx.notify();
    }

    fn confirm_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleaning || self.selected.is_empty() {
            return;
        }
        let home = dirs::home_dir();
        let targets: Vec<PathBuf> = self
            .selected
            .iter()
            .filter(|path| is_safe_target(path, home.as_deref()))
            .cloned()
            .collect();
        if targets.is_empty() {
            open_alert_dialog(
                window,
                cx,
                SharedString::new_static("Nothing to clean"),
                SharedString::new_static("No safe, valid items are selected."),
                |_, _| {},
            );
            return;
        }
        let total_bytes: u64 = self
            .entries
            .iter()
            .filter(|entry| targets.iter().any(|p| p == &entry.path))
            .fold(0u64, |acc, entry| acc.saturating_add(entry.size_bytes));
        let noun = if targets.len() == 1 { "item" } else { "items" };
        let message = SharedString::from(format!(
            "Move {} selected {noun} ({}) to Trash?\nYou can restore them from Trash if needed.",
            targets.len(),
            format_size(total_bytes)
        ));
        let weak = cx.entity().downgrade();
        open_confirm_dialog(
            window,
            cx,
            SharedString::new_static("Move to Trash"),
            message,
            SharedString::new_static("Move to Trash"),
            move |_, app| {
                let weak = weak.clone();
                let targets = targets.clone();
                app.defer(move |app| {
                    let _ = weak.update(app, |this, cx| this.run_trash(targets, cx));
                });
            },
            |_, _| {},
        );
    }

    fn run_trash(&mut self, targets: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.cleaning || targets.is_empty() {
            return;
        }
        self.cleaning = true;
        cx.notify();
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { trash::delete_all(&targets).map(|_| targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.cleaning = false;
                match result {
                    Ok(removed) => {
                        let removed_set: HashSet<PathBuf> = removed.into_iter().collect();
                        this.entries.retain(|entry| !removed_set.contains(&entry.path));
                        this.selected.retain(|path| !removed_set.contains(path));
                        this.rebuild_visible();
                        this.refresh_summaries();
                        cx.notify();
                    }
                    Err(err) => {
                        cx.notify();
                        let weak = cx.entity().downgrade();
                        let msg = SharedString::from(err.to_string());
                        defer_with_window(cx, handle, weak, move |_, window, cx| {
                            open_alert_dialog(
                                window,
                                cx,
                                SharedString::new_static("Cleanup failed"),
                                msg,
                                |_, _| {},
                            );
                        });
                    }
                }
            });
        })
        .detach();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_scan();
        let on_close = self.on_close.clone();
        on_close(window, cx);
    }
}

impl Drop for DiskCleanupView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Focusable for DiskCleanupView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DiskCleanupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
        let hover = tokens.colors.muted.alpha(0.5);
        let selected_bg = tokens.colors.selection.alpha(0.55);
        let weak = cx.entity().downgrade();
        let has_selected = !self.selected.is_empty();
        let busy = self.scanning || self.cleaning;

        let scope_bar = render_pill_tabs(
            "cleanup-scope-tabs",
            SCOPE_LABELS,
            &self.scope_pill,
            &tokens,
            reduced,
            move |idx, _, _, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.scope_pill.select(idx);
                        this.set_scope(CleanupScope::ALL[idx], cx);
                    });
                }
            },
        );

        let sort_pill = |id: &'static str, field: SortField, label: &'static str| {
            let active = self.sort_field == field;
            let text: SharedString = if active {
                if self.sort_desc {
                    match field {
                        SortField::Size => SharedString::new_static("Size ↓"),
                        SortField::Name => SharedString::new_static("Name ↓"),
                    }
                } else {
                    match field {
                        SortField::Size => SharedString::new_static("Size ↑"),
                        SortField::Name => SharedString::new_static("Name ↑"),
                    }
                }
            } else {
                SharedString::new_static(label)
            };
            div()
                .id(id)
                .px(spacing.md)
                .py(spacing.xs)
                .rounded(tokens.radius.full)
                .cursor_pointer()
                .text_size(tokens.typography.sm.size)
                .line_height(tokens.typography.sm.line_height)
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    tokens.colors.foreground
                } else {
                    tokens.colors.muted_foreground
                })
                .when(active, |el| el.bg(tokens.colors.selection))
                .when(!active, |el| el.hover(move |s| s.bg(hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_sort(field, cx);
                }))
                .child(text)
        };

        let toolbar = h_flex()
            .flex_shrink_0()
            .mx(spacing.md)
            .px(spacing.sm)
            .items_center()
            .justify_between()
            .gap(spacing.sm)
            .child(
                h_flex()
                    .items_center()
                    .gap(spacing.xs)
                    .child(sort_pill("cleanup-sort-size", SortField::Size, "Size"))
                    .child(sort_pill("cleanup-sort-name", SortField::Name, "Name")),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(spacing.xs)
                    .child(
                        Button::new("cleanup-select-all")
                            .ghost()
                            .rounded_full()
                            .with_size(Size::Small)
                            .label("All")
                            .disabled(busy || self.visible_indices.is_empty())
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_all_visible(cx);
                            })),
                    )
                    .child(
                        Button::new("cleanup-clear")
                            .ghost()
                            .rounded_full()
                            .with_size(Size::Small)
                            .label("Clear")
                            .disabled(busy || !has_selected)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.clear_selection(cx);
                            })),
                    )
                    .child(
                        Button::new("cleanup-rescan")
                            .ghost()
                            .rounded_full()
                            .with_size(Size::Small)
                            .label("Rescan")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.start_scan(cx);
                            })),
                    ),
            );

        let body: gpui::AnyElement = if self.scanning {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(tokens.typography.md.size)
                .text_color(tokens.colors.muted_foreground)
                .child(SharedString::new_static("Scanning safely…"))
                .into_any_element()
        } else if self.visible_indices.is_empty() {
            crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::CircleCheck,
                if self.entries.is_empty() {
                    "All clean"
                } else {
                    "No matching items"
                },
                if self.entries.is_empty() {
                    "No removable items were found in this scope."
                } else {
                    "Try a different filter query."
                },
            )
            .into_any_element()
        } else {
            let icon_size = tokens.typography.lg.size;
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("cleanup-list")
                        .size_full()
                        .pb(spacing.lg)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll_handle)
                        .flex()
                        .flex_col()
                        .gap(spacing.xs)
                        .children(self.visible_indices.iter().enumerate().map(|(row_ix, &idx)| {
                            let entry = &self.entries[idx];
                            let checked = self.selected.contains(&entry.path);
                            let toggle_path = entry.path.clone();
                            let reveal_path = entry.path.clone();
                            let row_icon = if entry.is_dir {
                                IconName::Folder
                            } else {
                                IconName::File
                            };
                            let weak_check = cx.entity().downgrade();
                            let check_path = entry.path.clone();
                            h_flex()
                                .id(("cleanup-row", row_ix))
                                .mx(spacing.md)
                                .px(spacing.md)
                                .py(spacing.sm)
                                .items_center()
                                .gap(spacing.md)
                                .rounded(tokens.radius.lg)
                                .cursor_pointer()
                                .when(checked, |el| el.bg(selected_bg))
                                .when(!checked, |el| el.hover(move |s| s.bg(hover)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.toggle_selected(&toggle_path, cx);
                                }))
                                .child(
                                    Checkbox::new(("cleanup-check", row_ix))
                                        .checked(checked)
                                        .disabled(self.cleaning)
                                        .on_click(move |_, _, cx| {
                                            if let Some(view) = weak_check.upgrade() {
                                                view.update(cx, |this, cx| {
                                                    this.toggle_selected(&check_path, cx);
                                                });
                                            }
                                        }),
                                )
                                .child(
                                    Icon::new(row_icon)
                                        .w(icon_size)
                                        .h(icon_size)
                                        .flex_none()
                                        .text_color(if checked {
                                            tokens.colors.primary
                                        } else {
                                            tokens.colors.muted_foreground
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(spacing.xxs)
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(tokens.typography.md.size)
                                                .line_height(tokens.typography.md.line_height)
                                                .font_weight(tokens.typography.md.weight)
                                                .text_color(tokens.colors.foreground)
                                                .child(entry.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(tokens.typography.sm.size)
                                                .line_height(tokens.typography.sm.line_height)
                                                .text_color(tokens.colors.muted_foreground)
                                                .child(entry.detail.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(tokens.typography.sm.size)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.colors.foreground)
                                        .child(entry.size_label.clone()),
                                )
                                .child(
                                    Button::new(("cleanup-reveal", row_ix))
                                        .icon(IconName::FolderOpen)
                                        .ghost()
                                        .rounded_full()
                                        .with_size(Size::Small)
                                        .tooltip("Reveal in Stoa")
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, window, cx| {
                                                cx.stop_propagation();
                                                let on_reveal = this.on_reveal.clone();
                                                on_reveal(reveal_path.clone(), window, cx);
                                            },
                                        )),
                                )
                        })),
                )
                .child(Scrollbar::vertical(&self.scroll_handle))
                .into_any_element()
        };

        let footer = h_flex()
            .flex_shrink_0()
            .w_full()
            .px(spacing.lg)
            .py(spacing.md)
            .items_center()
            .justify_between()
            .gap(spacing.md)
            .border_t(spacing.hairline)
            .border_color(tokens.colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(tokens.typography.sm.size)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.colors.muted_foreground)
                    .child(self.selection_summary.clone()),
            )
            .child(
                Button::new("cleanup-trash-btn")
                    .primary()
                    .rounded_full()
                    .with_size(Size::Medium)
                    .icon(IconName::Delete)
                    .label(if self.cleaning {
                        "Cleaning…"
                    } else {
                        "Move to Trash"
                    })
                    .disabled(busy || !has_selected)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.confirm_cleanup(window, cx);
                    })),
            );

        div()
            .id("disk-cleanup-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .pt(spacing.md)
            .flex()
            .flex_col()
            .gap(spacing.md)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .child(render_panel_header(
                "disk-cleanup-back",
                SharedString::new_static("Disk Cleanup"),
                Some(self.subtitle.clone()),
                &tokens,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close(window, cx);
                }),
            ))
            .when_some(
                self.fs_used.zip(self.fs_summary.clone()),
                |col, (used, summary)| {
                    col.child(
                        div()
                            .flex_shrink_0()
                            .mx(spacing.md)
                            .px(spacing.lg)
                            .py(spacing.xs)
                            .flex()
                            .flex_col()
                            .gap(spacing.xs)
                            .child(render_usage_bar(used, &tokens))
                            .child(
                                div()
                                    .text_size(tokens.typography.sm.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(summary),
                            ),
                    )
                },
            )
            .child(scope_bar)
            .child(render_panel_search_field(
                &self.filter_input,
                Some(IconName::Search),
                &tokens,
            ))
            .child(toolbar)
            .child(body)
            .child(footer)
    }
}

fn is_safe_target(path: &Path, home: Option<&Path>) -> bool {
    if path.as_os_str().is_empty() || path == Path::new("/") {
        return false;
    }
    if let Some(home) = home
        && path == home
    {
        return false;
    }
    fs::symlink_metadata(path)
        .map(|meta| !meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn scan(scope: CleanupScope, current_dir: &Path, cancel: &AtomicBool) -> ScanOutput {
    let home = dirs::home_dir();
    let probe_path = match scope {
        CleanupScope::SafeCaches => home.as_deref().unwrap_or(current_dir),
        CleanupScope::LargeItems => current_dir,
    };
    let fs = file_info::fs_info(probe_path);
    let (fs_used, fs_summary) = match (fs.total_bytes, fs.available_bytes) {
        (Some(total), Some(available)) if total > 0 => {
            let used = (1.0 - available as f32 / total as f32).clamp(0.0, 1.0);
            let summary = SharedString::from(format!(
                "{} free of {}",
                format_size(available),
                format_size(total)
            ));
            (Some(used), Some(summary))
        }
        _ => (None, None),
    };

    let mut entries = match scope {
        CleanupScope::SafeCaches => scan_safe_caches(home.as_deref(), cancel),
        CleanupScope::LargeItems => scan_large_items(current_dir, home.as_deref(), cancel),
    };
    entries.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
    entries.truncate(MAX_ITEMS);
    ScanOutput {
        entries,
        fs_used,
        fs_summary,
    }
}

fn scan_safe_caches(home: Option<&Path>, cancel: &AtomicBool) -> Vec<CleanupEntry> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();

    if let Some(cache_root) = dirs::cache_dir()
        && let Ok(read) = fs::read_dir(&cache_root)
    {
        for entry in read.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return out;
            }
            let path = entry.path();
            if seen.insert(path.clone()) {
                let category = cache_category_label(&entry.file_name().to_string_lossy());
                candidates.push((path, category));
            }
        }
    }

    if let Some(home) = home {
        for (rel, label) in [
            (".cargo/registry/cache", "Cargo registry cache"),
            (".npm/_cacache", "npm package cache"),
        ] {
            let path = home.join(rel);
            if path.exists() && seen.insert(path.clone()) {
                candidates.push((path, label));
            }
        }
    }

    for (path, category) in candidates {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !is_safe_target(&path, home) {
            continue;
        }
        if let Some(entry) = measure_entry(&path, Some(category), cancel)
            && entry.size_bytes > 0
        {
            out.push(entry);
        }
    }
    out
}

fn scan_large_items(dir: &Path, home: Option<&Path>, cancel: &AtomicBool) -> Vec<CleanupEntry> {
    let Ok(root_meta) = fs::symlink_metadata(dir) else {
        return Vec::new();
    };
    let root_dev = root_meta.dev();
    let mut visited: usize = 0;
    let mut large_files: Vec<CleanupEntry> = Vec::new();
    let mut small_fallback_files: Vec<CleanupEntry> = Vec::new();
    let mut bloat_dirs: Vec<CleanupEntry> = Vec::new();

    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    while let Some((current, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) || visited >= MAX_LARGE_SCAN_ENTRIES {
            break;
        }
        if is_pseudo_root(&current) {
            continue;
        }
        let Ok(read) = fs::read_dir(&current) else {
            continue;
        };
        for item in read.flatten() {
            if cancel.load(Ordering::Relaxed) || visited >= MAX_LARGE_SCAN_ENTRIES {
                break;
            }
            visited += 1;
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() || meta.dev() != root_dev {
                continue;
            }
            if ft.is_dir() {
                let name = item.file_name();
                let name_lossy = name.to_string_lossy();
                if is_skip_descend_dir(&path, &name_lossy) {
                    continue;
                }
                if let Some(category) = bloat_dir_category(&path, &name_lossy) {
                    if is_safe_target(&path, home)
                        && let Some(entry) =
                            measure_entry_with_root(&path, dir, Some(category), cancel)
                        && entry.size_bytes >= MIN_BLOAT_DIR_BYTES
                    {
                        bloat_dirs.push(entry);
                    }
                    // Do not descend into bloat dirs (show them as one actionable item).
                    continue;
                }
                if depth < MAX_SCAN_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if ft.is_file() {
                let len = meta.len();
                if len >= MIN_LARGE_FILE_BYTES && is_safe_target(&path, home) {
                    large_files.push(build_file_entry(&path, dir, len));
                } else if len >= MIN_FALLBACK_FILE_BYTES
                    && small_fallback_files.len() < MAX_ITEMS
                    && is_safe_target(&path, home)
                {
                    small_fallback_files.push(build_file_entry(&path, dir, len));
                }
            }
        }
    }

    let mut out = bloat_dirs;
    if !large_files.is_empty() || !out.is_empty() {
        out.extend(large_files);
    } else {
        out.extend(small_fallback_files);
    }
    out
}

fn is_pseudo_root(path: &Path) -> bool {
    matches!(
        path.to_str(),
        Some("/proc" | "/sys" | "/dev" | "/run" | "/tmp")
    )
}

fn is_skip_descend_dir(path: &Path, name: &str) -> bool {
    matches!(name, ".git" | ".ssh" | ".gnupg" | ".pki")
        || is_pseudo_root(path)
}

fn bloat_dir_category(path: &Path, name: &str) -> Option<&'static str> {
    match name {
        "node_modules" => Some("Node modules"),
        "target" => path
            .parent()
            .is_some_and(|parent| parent.join("Cargo.toml").is_file())
            .then_some("Rust build target"),
        ".venv" | "venv" => Some("Python venv"),
        "__pycache__" => Some("Python bytecode"),
        ".next" | ".nuxt" => Some("Framework build cache"),
        ".gradle" => Some("Gradle cache"),
        ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => Some("Tool cache"),
        "files"
            if path
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|n| n == "Trash") =>
        {
            Some("Trash")
        }
        _ => None,
    }
}

fn large_file_category(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("iso" | "img" | "qcow2" | "vdi" | "vmdk" | "ova") => "Disk image",
        Some("mkv" | "mp4" | "mov" | "avi" | "webm" | "wmv" | "flv") => "Video",
        Some("zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar") => "Archive",
        Some("log") => "Log file",
        Some("bak" | "old" | "tmp" | "part") => "Temp / backup",
        Some("appimage" | "deb" | "rpm" | "flatpak") => "Installer / bundle",
        Some("bin" | "dmp" | "core") => "Binary / dump",
        _ => "Large file",
    }
}

fn relative_detail(path: &Path, root: &Path, category: Option<&'static str>) -> String {
    let shown = path
        .strip_prefix(root)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(display_path)
        .unwrap_or_else(|| display_path(path));
    match category {
        Some(cat) => format!("{cat} · {shown}"),
        None => shown,
    }
}

fn build_file_entry(path: &Path, root: &Path, size_bytes: u64) -> CleanupEntry {
    let name_str = path
        .file_name()
        .map(display_name_owned)
        .unwrap_or_else(|| display_path(path));
    let category = large_file_category(path);
    let detail_str = relative_detail(path, root, Some(category));
    let size_label = SharedString::from(format_size(size_bytes));
    let search_key = format!("{} {}", name_str.to_lowercase(), detail_str.to_lowercase());
    CleanupEntry {
        path: path.to_path_buf(),
        name: SharedString::from(name_str),
        detail: SharedString::from(detail_str),
        search_key,
        size_bytes,
        size_label,
        is_dir: false,
    }
}

fn measure_entry_with_root(
    path: &Path,
    root: &Path,
    category: Option<&'static str>,
    cancel: &AtomicBool,
) -> Option<CleanupEntry> {
    let meta = fs::symlink_metadata(path).ok()?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        return None;
    }
    let is_dir = ft.is_dir();
    let (size_bytes, truncated) = if is_dir {
        let stats = file_info::dir_stats_cancellable(path, cancel, MAX_ENTRIES_PER_ITEM);
        (stats.bytes, stats.truncated)
    } else {
        (meta.len(), false)
    };
    let name_str = path
        .file_name()
        .map(display_name_owned)
        .unwrap_or_else(|| display_path(path));
    let detail_str = relative_detail(path, root, category);
    let size_label = if truncated {
        SharedString::from(format!("{}+", format_size(size_bytes)))
    } else {
        SharedString::from(format_size(size_bytes))
    };
    let search_key = format!("{} {}", name_str.to_lowercase(), detail_str.to_lowercase());
    Some(CleanupEntry {
        path: path.to_path_buf(),
        name: SharedString::from(name_str),
        detail: SharedString::from(detail_str),
        search_key,
        size_bytes,
        size_label,
        is_dir,
    })
}

fn measure_entry(
    path: &Path,
    category: Option<&'static str>,
    cancel: &AtomicBool,
) -> Option<CleanupEntry> {
    measure_entry_with_root(path, Path::new(""), category, cancel)
}

fn cache_category_label(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower == "thumbnails" {
        "Thumbnail cache"
    } else if lower.contains("pip") || lower.contains("uv") || lower.contains("conda") {
        "Python cache"
    } else if lower.contains("yay") || lower.contains("paru") || lower.contains("pacman") {
        "Package cache"
    } else if lower.contains("go-build") || lower.contains("cargo") || lower.contains("rust") {
        "Build cache"
    } else if lower.contains("chrome")
        || lower.contains("chromium")
        || lower.contains("mozilla")
        || lower.contains("firefox")
        || lower.contains("brave")
        || lower.contains("zen")
    {
        "Browser cache"
    } else if lower.contains("shader") || lower.contains("mesa") || lower.contains("vulkan") {
        "Graphics cache"
    } else if lower.contains("fontconfig") {
        "Font cache"
    } else {
        "User cache"
    }
}
