use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, ElementId, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Pixels,
    ScrollStrategy, SharedString, Stateful, Window, div, px, rems, size,
};
use gpui_component::{ActiveTheme, VirtualListScrollHandle, v_virtual_list};
use stoa_core::api::{Backend, Entry, EntryKind, ListOptions, SortDirection, SortKey};

use super::selection::{EntryKey, Selection, display_name, sort_entries};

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

    fn width_rems(self) -> Option<f32> {
        match self {
            Self::Name => None,
            Self::Size => Some(6.5),
            Self::Modified => Some(11.5),
            Self::Kind => Some(9.5),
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
            entries: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            row_height: Self::row_height(cx),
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
        self.load(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    pub fn set_options(&mut self, options: ListOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.load(cx);
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool, cx: &mut Context<Self>) {
        self.options.show_hidden = show_hidden;
        self.load(cx);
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
        self.load(cx);
    }

    pub fn set_sort_column(&mut self, column: ListColumn, cx: &mut Context<Self>) {
        self.set_sort_key(column.sort_key(), cx);
    }

    pub fn set_entries(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let mut entries = entries;
        sort_entries(&mut entries, &self.options);
        self.selection.reconcile(&entries);
        self.entries = entries;
        self.item_sizes = Rc::new(vec![size(px(0.), self.row_height); self.entries.len()]);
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

    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.control
            && !modifiers.alt
            && !modifiers.platform
            && key.eq_ignore_ascii_case("a")
        {
            window.prevent_default();
            self.select_all(cx);
            return;
        }
        if modifiers.alt || modifiers.platform || modifiers.control {
            return;
        }
        let delta = match key {
            "down" | "j" => 1,
            "up" | "k" => -1,
            _ => 0,
        };
        if delta != 0 {
            window.prevent_default();
            self.move_focus(delta, modifiers.shift, cx);
            return;
        }
        if key == "enter" {
            window.prevent_default();
            self.activate_focused(cx);
            return;
        }
        if key == "home" {
            window.prevent_default();
            self.move_to_index(0, modifiers.shift, cx);
            return;
        }
        if key == "end" {
            window.prevent_default();
            self.move_to_index(self.entries.len().saturating_sub(1), modifiers.shift, cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        match self.backend.list(&self.path, &self.options) {
            Ok(entries) => self.set_entries(entries, cx),
            Err(error) => {
                let message = error.to_string();
                self.error = Some(message.clone());
                cx.emit(FileListEvent::ListingFailed(message));
                cx.notify();
            }
        }
    }

    fn scroll_to_focus(&self) {
        if let Some(index) = self.selection.focus_index() {
            self.scroll_handle
                .scroll_to_item(index, ScrollStrategy::Top);
        }
    }

    fn row_height(cx: &App) -> Pixels {
        let tokens = cx.theme().semantic_tokens();
        tokens.typography.sm.line_height + tokens.spacing.xs
    }

    fn sync_row_height(&mut self, cx: &App) {
        let row_height = Self::row_height(cx);
        if row_height != self.row_height {
            self.row_height = row_height;
            self.item_sizes = Rc::new(vec![size(px(0.), row_height); self.entries.len()]);
        }
    }

    fn on_key_down_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_key_down(event, window, cx);
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let tokens = cx.theme().semantic_tokens();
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
            let row = div()
                .id(ElementId::named_usize("entry", index))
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
                }))
                .child(self.render_cell(ListColumn::Name, name))
                .child(self.render_cell(ListColumn::Size, size))
                .child(self.render_cell(ListColumn::Modified, modified))
                .child(self.render_cell(ListColumn::Kind, kind));
            rows.push(row);
        }
        rows
    }

    fn render_cell(&self, column: ListColumn, value: String) -> Div {
        let cell = div().truncate().child(SharedString::from(value));
        match column.width_rems() {
            Some(width) => cell.w(rems(width)),
            None => cell.flex_1().min_w(rems(8.)),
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
        let mut header = div()
            .flex()
            .items_center()
            .h(self.row_height)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.muted_foreground)
            .border_b(tokens.spacing.xxs)
            .border_color(tokens.colors.border);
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
            let mut cell = div()
                .id(("sort", column as usize))
                .flex()
                .items_center()
                .gap(rems(0.25))
                .px(rems(0.5))
                .text_size(tokens.typography.sm.size)
                .text_color(if active {
                    tokens.colors.foreground
                } else {
                    tokens.colors.muted_foreground
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_sort_column(column, cx);
                }))
                .child(column.label())
                .child(indicator.to_string());
            cell = match column.width_rems() {
                Some(width) => cell.w(rems(width)),
                None => cell.flex_1().min_w(rems(8.)),
            };
            header = header.child(cell);
        }

        let rows = v_virtual_list(
            cx.entity(),
            "list-entries",
            self.item_sizes.clone(),
            move |this, range: Range<usize>, _window, cx| this.render_rows(range, cx),
        )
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
            .on_key_down(cx.listener(Self::on_key_down_event))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
            }))
            .child(header)
            .child(rows);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .px(rems(0.5))
                    .py(rems(0.25))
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
