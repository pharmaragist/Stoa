use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, ElementId, EventEmitter, FocusHandle, Focusable, Pixels, ScrollStrategy,
    SharedString, Stateful, Window, div, size,
};
use gpui_component::{ActiveTheme, SpacingTokens, VirtualListScrollHandle, v_virtual_list};
use stoa_core::api::{Backend, Entry, EntryKind, ListOptions, SortDirection, SortKey};
use stoa_core::listing::list_window;

use crate::actions::{
    ExtendSelectionDown, ExtendSelectionUp, MoveDown, MoveToFirst, MoveToLast, MoveUp, Open,
    SelectAll,
};

use super::display::DisplayOptions;
use super::selection::{EntryKey, Selection, display_name, sort_entries};

const DEFAULT_FIRST_ROWS: usize = 50;

fn kind_glyph(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Directory => "▸",
        EntryKind::File => "•",
        EntryKind::Symlink => "↗",
        EntryKind::Other => "?",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListColumn {
    Name,
    Size,
    Modified,
    Kind,
}

impl ListColumn {
    fn sort_key(self) -> SortKey {
        match self {
            Self::Name => SortKey::Name,
            Self::Size => SortKey::Size,
            Self::Modified => SortKey::Modified,
            Self::Kind => SortKey::Kind,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Kind => "Type",
        }
    }

    fn width(self, spacing: &SpacingTokens) -> Option<Pixels> {
        match self {
            Self::Name => None,
            Self::Size => Some(spacing.xl * 4),
            Self::Modified => Some(spacing.xxl * 6),
            Self::Kind => Some(spacing.xxl * 5),
        }
    }
}

#[derive(Clone, Debug)]
pub enum FileListEvent {
    SelectionChanged,
    OpenPath(PathBuf),
    ListingFailed(String),
}

pub struct FileList {
    backend: Arc<dyn Backend>,
    focus_handle: FocusHandle,
    scroll_handle: VirtualListScrollHandle,
    path: PathBuf,
    options: ListOptions,
    display: DisplayOptions,
    entries: Vec<Entry>,
    item_sizes: Rc<Vec<gpui::Size<Pixels>>>,
    row_height: Pixels,
    selection: Selection,
    error: Option<String>,
}

impl FileList {
    pub fn new(path: PathBuf, backend: Arc<dyn Backend>, cx: &mut Context<Self>) -> Self {
        Self {
            backend,
            focus_handle: cx.focus_handle(),
            scroll_handle: VirtualListScrollHandle::new(),
            path,
            options: ListOptions::default(),
            display: DisplayOptions::default(),
            entries: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            row_height: Self::row_height(&DisplayOptions::default(), cx),
            selection: Selection::default(),
            error: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn options(&self) -> &ListOptions {
        &self.options
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn selected_entries(&self) -> Vec<Entry> {
        self.selection.selected_entries(&self.entries)
    }

    pub fn focused_entry(&self) -> Option<&Entry> {
        let key = self.selection.focused()?;
        self.entries
            .iter()
            .find(|entry| EntryKey::from_entry(entry) == *key)
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        self.load_first_rows(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_all(cx);
    }

    pub fn set_options(&mut self, options: ListOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.load_first_rows(cx);
    }

    pub fn set_display_options(&mut self, display: DisplayOptions, cx: &mut Context<Self>) {
        self.display = display;
        self.load_first_rows(cx);
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool, cx: &mut Context<Self>) {
        self.options.show_hidden = show_hidden;
        self.load_first_rows(cx);
    }

    pub fn set_sort_key(&mut self, sort_key: SortKey, cx: &mut Context<Self>) {
        if self.options.sort_key == sort_key {
            self.options.sort_direction = match self.options.sort_direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            };
        } else {
            self.options.sort_key = sort_key;
            self.options.sort_direction = SortDirection::Ascending;
        }
        self.load_first_rows(cx);
    }

    pub fn set_sort_column(&mut self, column: ListColumn, cx: &mut Context<Self>) {
        self.set_sort_key(column.sort_key(), cx);
    }

    pub fn set_entries(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let mut entries = entries;
        sort_entries(&mut entries, &self.options);
        self.selection.reconcile(&entries);
        self.entries = entries;
        self.item_sizes = Rc::new(vec![
            size(Pixels::ZERO, self.row_height);
            self.entries.len()
        ]);
        self.error = None;
        cx.notify();
    }

    pub fn move_focus(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.selection.move_by(&self.entries, delta, extend);
        self.scroll_to_focus();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn move_to_index(&mut self, index: usize, extend: bool, cx: &mut Context<Self>) {
        self.selection.move_to(&self.entries, index, extend);
        self.scroll_to_focus();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn click_index(
        &mut self,
        index: usize,
        toggle: bool,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        self.selection
            .click_at(&self.entries, index, toggle, extend);
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(&self.entries);
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear_selection();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn activate_focused(&self, cx: &mut Context<Self>) {
        if let Some(entry) = self.focused_entry() {
            cx.emit(FileListEvent::OpenPath(entry.path.clone()));
        }
    }

    pub fn activate_index(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get(index) {
            cx.emit(FileListEvent::OpenPath(entry.path.clone()));
        }
    }

    fn load_first_rows(&mut self, cx: &mut Context<Self>) {
        match list_window(&self.path, &self.options, 0, DEFAULT_FIRST_ROWS) {
            Ok(entries) => self.set_entries(entries, cx),
            Err(error) => self.set_error(error.to_string(), cx),
        }
    }

    fn load_all(&mut self, cx: &mut Context<Self>) {
        match self.backend.list(&self.path, &self.options) {
            Ok(entries) => self.set_entries(entries, cx),
            Err(error) => self.set_error(error.to_string(), cx),
        }
    }

    fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    fn scroll_to_focus(&self) {
        if let Some(index) = self.selection.focus_index() {
            self.scroll_handle
                .scroll_to_item(index, ScrollStrategy::Top);
        }
    }

    fn row_height(display: &DisplayOptions, cx: &App) -> Pixels {
        let tokens = cx.theme().semantic_tokens();
        display.row_height(&tokens)
    }

    fn sync_row_height(&mut self, cx: &App) {
        let row_height = Self::row_height(&self.display, cx);
        if row_height != self.row_height {
            self.row_height = row_height;
            self.item_sizes = Rc::new(vec![size(Pixels::ZERO, row_height); self.entries.len()]);
        }
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let mut rows = Vec::with_capacity(range.end.saturating_sub(range.start));
        for index in range {
            let Some(entry) = self.entries.get(index) else {
                continue;
            };
            let key = EntryKey::from_entry(entry);
            let selected = self.selection.contains(&key);
            let focused = self.selection.focused() == Some(&key);
            let (background, foreground) = if selected {
                (tokens.colors.primary, tokens.colors.primary_foreground)
            } else if focused {
                (tokens.colors.secondary, tokens.colors.secondary_foreground)
            } else if index % 2 == 1 {
                (tokens.colors.muted.alpha(0.35), tokens.colors.foreground)
            } else {
                (tokens.colors.background, tokens.colors.foreground)
            };
            let name = display_name(&entry.name).into_owned();
            let size = if entry.kind == EntryKind::Directory {
                String::new()
            } else {
                humansize::format_size(entry.size, humansize::DECIMAL)
            };
            let modified = format_modified(entry.modified);
            let kind = type_label(entry);
            let icon_size = self.display.icon_size(&tokens);
            let icon_color = match entry.kind {
                EntryKind::Directory => tokens.colors.primary,
                EntryKind::Symlink => tokens.colors.accent,
                EntryKind::Other => tokens.colors.destructive,
                EntryKind::File => tokens.colors.muted_foreground,
            };
            let mut name_cell = div().flex().items_center().gap(spacing.xs);
            if self.display.show_icons() {
                name_cell = name_cell.child(
                    div()
                        .flex_shrink_0()
                        .text_size(icon_size)
                        .text_color(icon_color)
                        .child(kind_glyph(entry.kind)),
                );
            } else if self.display.show_thumbnails() {
                name_cell = name_cell.child(
                    div()
                        .w(icon_size)
                        .h(icon_size)
                        .flex_shrink_0()
                        .rounded(tokens.radius.sm)
                        .bg(tokens.colors.muted),
                );
            }
            name_cell = name_cell.child(div().truncate().child(name));
            let row = div()
                .id(ElementId::NamedInteger(
                    SharedString::new_static("entry"),
                    entry.id,
                ))
                .w_full()
                .h(self.row_height)
                .flex()
                .items_center()
                .bg(background)
                .text_color(foreground)
                .text_size(tokens.typography.sm.size)
                .truncate()
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    let modifiers = event.modifiers();
                    this.click_index(index, modifiers.control, modifiers.shift, cx);
                    if event.click_count() >= 2 {
                        this.activate_index(index, cx);
                    }
                }))
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if !event.is_secondary() {
                        return;
                    }
                    this.focus_handle.focus(window, cx);
                    let modifiers = event.modifiers();
                    this.click_index(index, modifiers.control, modifiers.shift, cx);
                }))
                .child(self.cell(ListColumn::Name, name_cell, spacing))
                .child(self.cell(ListColumn::Size, SharedString::from(size), spacing))
                .child(self.cell(ListColumn::Modified, SharedString::from(modified), spacing))
                .child(self.cell(ListColumn::Kind, SharedString::from(kind), spacing));
            rows.push(row);
        }
        rows
    }

    fn cell<E: IntoElement>(&self, column: ListColumn, content: E, spacing: &SpacingTokens) -> Div {
        let cell = div().truncate().px(spacing.sm).child(content);
        match column.width(spacing) {
            Some(width) => cell.w(width).flex_shrink_0(),
            None => cell.flex_1().min_w(spacing.xxl * 2),
        }
    }
}

impl EventEmitter<FileListEvent> for FileList {}

impl Focusable for FileList {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_row_height(cx);
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let mut header = div()
            .flex()
            .items_center()
            .h(self.row_height)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.muted_foreground);
        for column in [
            ListColumn::Name,
            ListColumn::Size,
            ListColumn::Modified,
            ListColumn::Kind,
        ] {
            let active = self.options.sort_key == column.sort_key();
            let indicator = if active {
                match self.options.sort_direction {
                    SortDirection::Ascending => "↑",
                    SortDirection::Descending => "↓",
                }
            } else {
                ""
            };
            let content = div()
                .flex()
                .items_center()
                .gap(tokens.spacing.xs)
                .child(column.label())
                .child(indicator.to_string());
            let cell = self
                .cell(column, content, spacing)
                .id(("sort", column as usize))
                .text_size(tokens.typography.sm.size)
                .text_color(if active {
                    tokens.colors.foreground
                } else {
                    tokens.colors.muted_foreground
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_sort_column(column, cx);
                }));
            header = header.child(cell);
        }

        let rows = v_virtual_list(
            cx.entity(),
            "list-entries",
            self.item_sizes.clone(),
            move |this, range: Range<usize>, _window, cx| this.render_rows(range, cx),
        )
        .with_scroll_handle(&self.scroll_handle)
        .track_scroll(&self.scroll_handle)
        .flex_1();

        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.colors.background)
            .text_color(tokens.colors.foreground)
            .id("list-body")
            .key_context("list")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this: &mut Self, _: &MoveDown, _, cx| {
                this.move_focus(1, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveUp, _, cx| {
                this.move_focus(-1, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveToFirst, _, cx| {
                this.move_to_index(0, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveToLast, _, cx| {
                this.move_to_index(this.entries.len().saturating_sub(1), false, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &ExtendSelectionDown, _, cx| {
                    this.move_focus(1, true, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &ExtendSelectionUp, _, cx| {
                    this.move_focus(-1, true, cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &SelectAll, _, cx| {
                this.select_all(cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &Open, _, cx| {
                this.activate_focused(cx);
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
            }))
            .child(header)
            .child(rows);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .px(tokens.spacing.sm)
                    .py(tokens.spacing.xs)
                    .text_color(tokens.colors.destructive)
                    .child(error.clone()),
            );
        }
        body
    }
}

fn format_modified(timestamp: i64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        datetime.year(),
        datetime.month() as u8,
        datetime.day(),
        datetime.hour(),
        datetime.minute()
    )
}

fn type_label(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Directory => "Folder".to_string(),
        EntryKind::Symlink => "Symbolic link".to_string(),
        EntryKind::Other => "Other".to_string(),
        EntryKind::File => mime_guess::from_path(&entry.path)
            .first_or_octet_stream()
            .essence_str()
            .to_string(),
    }
}
