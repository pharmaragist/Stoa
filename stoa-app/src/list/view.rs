use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::ops::Range;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use blake3::Hasher;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    Overflow, Pixels, Point, Resource, ScrollDelta, ScrollEvent, ScrollStrategy, SharedString,
    WeakEntity, Window, canvas, div, fill, img, point, px, size,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::{
    ActiveTheme, SemanticThemeTokens, SpacingTokens, VirtualListScrollHandle, v_virtual_list,
};
use stoa_core::api::{Backend, CoreResult, Entry, EntryKind, ListOptions, SortDirection, SortKey};

use crate::chrome::{ContextMenuBindings, MenuTarget, with_dynamic_context_menu, with_target_context_menu};
use crate::actions::{
    ExtendSelectionDown, ExtendSelectionUp, MoveDown, MoveLeft, MoveRight, MoveToFirst, MoveToLast,
    MoveUp, Open, SelectAll, ToggleSelection,
};
use crate::display::{display_name, format_modified_compact, format_size, mime_essence};
use crate::dnd::{DndController, DndItem, DndPayload, draggable_row, drop_target_viewport};
use crate::settings::{SettingsSnapshot, SettingsStore};
use crate::thumbnail::{ThumbnailCache, ThumbnailInfo, ThumbnailKey, supports_mime};

use super::display::{
    DisplayOptions, EffectiveDisplayMode, ViewMode, grid_columns, grid_icon_path as tile_icon_path,
    icon_path as row_icon_path,
};
use super::selection::{EntryKey, Selection, sort_entries};
use super::sort_memory::SortMemory;

const HIDDEN_ENTRY_OPACITY: f32 = 0.5;
const CUT_ENTRY_OPACITY: f32 = 0.35;
const BAND_DRAG_THRESHOLD: f32 = 4.0;
const BAND_FILL_OPACITY: f32 = 0.18;
const BAND_BORDER_WIDTH: f32 = 2.0;
const FOLDER_EMBLEM_RATIO: f32 = 0.45;
const SYMLINK_BADGE_RATIO: f32 = 0.45;

/// A mouse selection band anchored at the press point. The band only paints and
/// selects after the pointer moves past the drag threshold, so plain empty-area
/// clicks keep acting like clicks.
#[derive(Clone, Copy)]
struct SelectionBand {
    anchor: Point<Pixels>,
    current: Point<Pixels>,
    additive: bool,
    dragging: bool,
}

impl SelectionBand {
    fn rect(self) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(
                self.anchor.x.min(self.current.x),
                self.anchor.y.min(self.current.y),
            ),
            point(
                self.anchor.x.max(self.current.x),
                self.anchor.y.max(self.current.y),
            ),
        )
    }

    fn moved_past_threshold(self) -> bool {
        let dx = (self.current.x - self.anchor.x).as_f32();
        let dy = (self.current.y - self.anchor.y).as_f32();
        dx.abs() > BAND_DRAG_THRESHOLD || dy.abs() > BAND_DRAG_THRESHOLD
    }
}

#[derive(Clone)]
struct PreparedRow {
    key: EntryKey,
    path_key: SharedString,
    icon_resource: Resource,
    grid_icon_resource: Resource,
    name: SharedString,
    size: SharedString,
    modified: SharedString,
    created: SharedString,
    accessed: SharedString,
    kind_label: SharedString,
    mime: SharedString,
    mtime: i64,
    symlink: bool,
    into: Option<Arc<Path>>,
    drag_payload: DndPayload,
}

#[derive(Clone, PartialEq)]
struct RowFingerprint {
    name: OsString,
    kind: EntryKind,
    link_target: Option<EntryKind>,
    size: u64,
    modified: i64,
    created: i64,
    accessed: i64,
}

impl RowFingerprint {
    fn new(entry: &Entry) -> Self {
        Self {
            name: entry.name.clone(),
            kind: entry.kind,
            link_target: entry.link_target,
            size: entry.size,
            modified: entry.modified,
            created: entry.created,
            accessed: entry.accessed,
        }
    }
}

#[derive(Clone)]
struct CachedRow {
    fingerprint: RowFingerprint,
    path_key: SharedString,
    icon_resource: Resource,
    grid_icon_resource: Resource,
    name: SharedString,
    size: SharedString,
    modified: SharedString,
    created: SharedString,
    accessed: SharedString,
    kind_label: SharedString,
    mime: SharedString,
    symlink: bool,
    into: Option<Arc<Path>>,
    drag_payload: DndPayload,
}

#[derive(Default)]
struct RowCache {
    rows: HashMap<EntryKey, CachedRow>,
}

const ROW_CACHE_LIMIT: usize = 200_000;

impl RowCache {
    fn prepare(&mut self, entries: &[Entry]) -> Vec<PreparedRow> {
        let limit = ROW_CACHE_LIMIT.max(entries.len());
        if self.rows.len().saturating_add(entries.len()) > limit {
            let current: HashSet<EntryKey> = entries.iter().map(EntryKey::from_entry).collect();
            self.rows.retain(|key, _| current.contains(key));
            if self.rows.len().saturating_add(entries.len()) > limit {
                self.rows.clear();
            }
        }
        entries
            .iter()
            .map(|entry| {
                let key = EntryKey::from_entry(entry);
                let fingerprint = RowFingerprint::new(entry);
                let reused = self
                    .rows
                    .get(&key)
                    .filter(|row| row.fingerprint == fingerprint)
                    .map(|row| PreparedRow {
                        key: key.clone(),
                        path_key: row.path_key.clone(),
                        icon_resource: row.icon_resource.clone(),
                        grid_icon_resource: row.grid_icon_resource.clone(),
                        name: row.name.clone(),
                        size: row.size.clone(),
                        modified: row.modified.clone(),
                        created: row.created.clone(),
                        accessed: row.accessed.clone(),
                        kind_label: row.kind_label.clone(),
                        mime: row.mime.clone(),
                        mtime: row.fingerprint.modified,
                        symlink: row.fingerprint.kind == EntryKind::Symlink,
                        into: row.into.clone(),
                        drag_payload: DndPayload::new([DndItem::from_entry(entry)]),
                    });
                if let Some(row) = reused {
                    return row;
                }
                let mime = mime_essence(&entry.path);
                let visual_kind = entry.visual_kind();
                let icon_path = row_icon_path(visual_kind, &mime, &entry.name.to_string_lossy());
                let grid_icon_path =
                    tile_icon_path(visual_kind, &mime, &entry.name.to_string_lossy());
                let (icon_resource, grid_icon_resource) =
                    if entry.path.extension().and_then(|ext| ext.to_str()) == Some("desktop") {
                        if let Some(icon) = crate::system_icons::desktop_icon(&entry.path) {
                            if std::path::Path::new(&icon).is_absolute() {
                                let path = std::path::PathBuf::from(icon);
                                (
                                    Resource::Path(std::sync::Arc::from(path.clone())),
                                    Resource::Path(std::sync::Arc::from(path)),
                                )
                            } else {
                                let path =
                                    SharedString::from(format!("system-icons/full/{}", icon));
                                (Resource::Embedded(path.clone()), Resource::Embedded(path))
                            }
                        } else {
                            (
                                Resource::Embedded(icon_path),
                                Resource::Embedded(grid_icon_path),
                            )
                        }
                    } else {
                        (
                            Resource::Embedded(icon_path),
                            Resource::Embedded(grid_icon_path),
                        )
                    };
                let cached = CachedRow {
                    fingerprint,
                    path_key: path_key(&entry.path),
                    icon_resource,
                    grid_icon_resource,
                    name: SharedString::from(display_name(&entry.name).into_owned()),
                    size: SharedString::from(if entry.is_dir() {
                        String::new()
                    } else {
                        format_size(entry.size)
                    }),
                    modified: SharedString::from(format_modified_compact(entry.modified)),
                    created: SharedString::from(format_modified_compact(entry.created)),
                    accessed: SharedString::from(format_modified_compact(entry.accessed)),
                    kind_label: SharedString::from(if visual_kind == EntryKind::File {
                        mime.clone()
                    } else {
                        crate::display::kind_label(visual_kind).to_owned()
                    }),
                    mime: SharedString::from(mime),
                    // A broken link keeps its own symlink glyph, so only a
                    // resolved link needs the corner emblem.
                    symlink: entry.kind == EntryKind::Symlink && entry.link_target.is_some(),
                    into: entry
                        .is_dir()
                        .then(|| Arc::<Path>::from(entry.path.as_path())),
                    drag_payload: DndPayload::new([DndItem::from_entry(entry)]),
                };
                let prepared = PreparedRow {
                    key: key.clone(),
                    path_key: cached.path_key.clone(),
                    icon_resource: cached.icon_resource.clone(),
                    grid_icon_resource: cached.grid_icon_resource.clone(),
                    name: cached.name.clone(),
                    size: cached.size.clone(),
                    modified: cached.modified.clone(),
                    created: cached.created.clone(),
                    accessed: cached.accessed.clone(),
                    kind_label: cached.kind_label.clone(),
                    mime: cached.mime.clone(),
                    mtime: entry.modified,
                    symlink: cached.symlink,
                    into: cached.into.clone(),
                    drag_payload: cached.drag_payload.clone(),
                };
                self.rows.insert(key, cached);
                prepared
            })
            .collect()
    }
}

struct PreparedListing {
    entries: Arc<Vec<Entry>>,
    prepared: Vec<PreparedRow>,
    item_sizes: Vec<gpui::Size<Pixels>>,
    fingerprint: [u8; 32],
    index: HashMap<EntryKey, usize>,
}

fn path_key(path: &Path) -> SharedString {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    SharedString::from(encoded)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListColumn {
    Name,
    Size,
    Modified,
    Created,
    Accessed,
    Kind,
}

impl ListColumn {
    fn sort_key(self) -> SortKey {
        match self {
            Self::Name => SortKey::Name,
            Self::Size => SortKey::Size,
            Self::Modified => SortKey::Modified,
            Self::Created => SortKey::Created,
            Self::Accessed => SortKey::Accessed,
            Self::Kind => SortKey::Kind,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Created => "Created",
            Self::Accessed => "Accessed",
            Self::Kind => "Type",
        }
    }

    fn width(self, spacing: &SpacingTokens) -> Option<Pixels> {
        match self {
            Self::Name => None,
            Self::Size => Some(spacing.xl * 4),
            Self::Modified => Some(spacing.xxl * 6),
            Self::Created => Some(spacing.xxl * 6),
            Self::Accessed => Some(spacing.xxl * 6),
            Self::Kind => Some(spacing.xxl * 5),
        }
    }
}

#[derive(Clone, Debug)]
pub enum FileListEvent {
    SelectionChanged,
    OpenPath(PathBuf),
    ListingFailed(String),
    SettingsChanged(SettingsSnapshot),
}

pub struct FileList {
    backend: Arc<dyn Backend>,
    dnd: Entity<DndController>,
    dnd_payload: DndPayload,
    settings: Option<SettingsStore>,
    focus_handle: FocusHandle,
    scroll_handle: VirtualListScrollHandle,
    path: PathBuf,
    options: ListOptions,
    display: DisplayOptions,
    entries: Arc<Vec<Entry>>,
    fingerprint: [u8; 32],
    index: HashMap<EntryKey, usize>,
    row_cache: Arc<Mutex<RowCache>>,
    thumbnails: Entity<ThumbnailCache>,
    thumbnail_info: HashMap<EntryKey, Option<ThumbnailInfo>>,
    prepared: Rc<Vec<PreparedRow>>,
    item_sizes: Rc<Vec<gpui::Size<Pixels>>>,
    row_height: Pixels,
    content_width: Pixels,
    grid_columns: usize,
    sort_memory: Option<SortMemory>,
    selection: Selection,
    cut_paths: HashSet<PathBuf>,
    band: Option<SelectionBand>,
    error: Option<String>,
    generation: u64,
    menu: Option<ContextMenuBindings>,
}

impl FileList {
    pub fn new(
        path: PathBuf,
        backend: Arc<dyn Backend>,
        dnd: Entity<DndController>,
        cx: &mut Context<Self>,
    ) -> Self {
        let thumbnails = cx.new(|_| ThumbnailCache::new());
        cx.subscribe(&thumbnails, |_, _, _, cx| cx.notify())
            .detach();
        cx.observe_global::<crate::system_icons::IconTheme>(|_, cx| cx.notify())
            .detach();
        Self {
            backend,
            dnd,
            dnd_payload: DndPayload::default(),
            settings: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: VirtualListScrollHandle::new(),
            path,
            options: ListOptions::default(),
            display: DisplayOptions::default(),
            entries: Arc::new(Vec::new()),
            fingerprint: [0; 32],
            index: HashMap::new(),
            row_cache: Arc::new(Mutex::new(RowCache::default())),
            thumbnails,
            thumbnail_info: HashMap::new(),
            prepared: Rc::new(Vec::new()),
            item_sizes: Rc::new(Vec::new()),
            row_height: Self::row_height(&DisplayOptions::default(), cx),
            content_width: Pixels::ZERO,
            grid_columns: 1,
            sort_memory: None,
            selection: Selection::default(),
            cut_paths: HashSet::new(),
            band: None,
            error: None,
            generation: 0,
            menu: None,
        }
    }

    /// The workspace owns the keymap and open-with providers, so it hands the
    /// resolved menu bindings to the list instead of the list reaching for them.
    pub fn set_context_menu(&mut self, bindings: ContextMenuBindings) {
        self.menu = Some(bindings);
    }

    pub fn set_settings(&mut self, settings: SettingsStore, cx: &mut Context<Self>) {
        let snapshot = settings.snapshot();
        self.settings = Some(settings);
        self.set_display_options(
            DisplayOptions::new(
                snapshot.show_icons,
                snapshot.show_thumbnails,
                snapshot.icon_size_scale(),
                snapshot.view_mode,
            ),
            cx,
        );
    }

    pub fn set_sort_memory(&mut self, memory: SortMemory) {
        self.sort_memory = Some(memory);
    }

    /// The workspace owns the sidebar split, so it reports the exact width the
    /// list was given instead of letting the list infer it from a stale layout.
    pub fn set_content_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.content_width == width {
            return;
        }
        self.content_width = width;
        if self.sync_grid_columns(cx) {
            cx.notify();
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[Entry] {
        self.entries.as_slice()
    }

    pub fn entries_shared(&self) -> Arc<Vec<Entry>> {
        self.entries.clone()
    }

    pub fn options(&self) -> &ListOptions {
        &self.options
    }

    /// Remembered sort order for a folder, if one has been stored.
    pub fn sort_preference(&self, folder: &Path) -> Option<(SortKey, SortDirection)> {
        self.sort_memory
            .as_ref()?
            .preference(folder)
            .map(|preference| (preference.key, preference.direction))
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn selected_entries(&self) -> Vec<Entry> {
        self.selection
            .keys()
            .filter_map(|key| self.index.get(key))
            .filter_map(|index| self.entries.get(*index))
            .cloned()
            .collect()
    }

    pub fn focused_entry(&self) -> Option<&Entry> {
        let index = self.selection.focus_index()?;
        self.entries.get(index)
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        if let Some(memory) = &self.sort_memory {
            memory.apply(&self.path, &mut self.options);
        }
        self.load_all(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_all(cx);
    }

    pub fn set_display_options(&mut self, display: DisplayOptions, cx: &mut Context<Self>) {
        if self.display == display {
            return;
        }
        let layout_changed = self.display.view_mode() != display.view_mode();
        self.display = display;
        self.sync_row_height(cx);
        self.sync_grid_columns(cx);
        if layout_changed {
            self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool, cx: &mut Context<Self>) {
        if self.options.show_hidden == show_hidden {
            return;
        }
        self.options.show_hidden = show_hidden;
        self.load_all(cx);
    }

    /// Dim the given paths until the cut is consumed by a paste or another
    /// clipboard operation, the same way file managers mark cut entries.
    /// The clipboard holds one cut set at a time, so this replaces the marks.
    pub fn set_cut_paths(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let paths = paths.into_iter().collect::<HashSet<_>>();
        if self.cut_paths == paths {
            return;
        }
        self.cut_paths = paths;
        cx.notify();
    }

    pub fn has_cut(&self) -> bool {
        !self.cut_paths.is_empty()
    }

    pub fn clear_cut(&mut self, cx: &mut Context<Self>) {
        if self.cut_paths.is_empty() {
            return;
        }
        self.cut_paths.clear();
        cx.notify();
    }

    pub fn set_sort_key(&mut self, sort_key: SortKey, cx: &mut Context<Self>) {
        if self.options.sort_key == sort_key {
            return;
        }
        self.options.sort_key = sort_key;
        self.options.sort_direction = SortDirection::Ascending;
        self.remember_sort(cx);
        self.load_all(cx);
    }

    pub fn set_sort_column(&mut self, column: ListColumn, cx: &mut Context<Self>) {
        if self.options.sort_key == column.sort_key() {
            let sort_direction = self.options.sort_direction.toggle();
            self.set_sort_direction(sort_direction, cx);
        } else {
            self.set_sort_key(column.sort_key(), cx);
        }
    }

    pub fn set_sort_direction(&mut self, sort_direction: SortDirection, cx: &mut Context<Self>) {
        if self.options.sort_direction == sort_direction {
            return;
        }
        self.options.sort_direction = sort_direction;
        self.remember_sort(cx);
        self.load_all(cx);
    }

    fn remember_sort(&self, cx: &App) {
        if let Some(memory) = &self.sort_memory {
            memory.remember(&self.path, &self.options, cx.background_executor());
        }
    }

    pub fn set_entries(&mut self, entries: Arc<Vec<Entry>>, cx: &mut Context<Self>) {
        self.begin_load();
        let listing = self.prepare_listing(entries);
        self.apply_entries(listing, cx);
    }

    fn sync_dnd_payload(&mut self) {
        let payload = DndPayload::new(
            self.selection
                .keys()
                .filter_map(|key| self.index.get(key))
                .filter_map(|index| self.entries.get(*index))
                .map(crate::dnd::DndItem::from_entry),
        );
        if payload != self.dnd_payload {
            self.dnd_payload = payload;
        }
    }

    fn item_bounds(&self, index: usize, tokens: &SemanticThemeTokens) -> Option<Bounds<Pixels>> {
        let viewport = self.scroll_handle.bounds();
        if viewport.size.width <= Pixels::ZERO || viewport.size.height <= Pixels::ZERO {
            return None;
        }
        let offset = self.scroll_handle.offset();
        let grid = self.display.view_mode() == ViewMode::Grid;
        let columns = self.grid_columns.max(1);
        let (column, row) = if grid {
            (index % columns, index / columns)
        } else {
            (0, index)
        };
        let (left, width) = if grid {
            let tile = self.display.grid_tile_width(tokens);
            let pitch = tile + self.display.grid_gap(tokens);
            (viewport.left() + pitch * column as f32, tile)
        } else {
            (viewport.left(), viewport.size.width)
        };
        let height = if grid {
            self.display.grid_tile_height(tokens)
        } else {
            self.row_height
        };
        Some(Bounds {
            origin: point(
                left + offset.x,
                viewport.top() + offset.y + self.row_height * row as f32,
            ),
            size: size(width, height),
        })
    }

    /// The entry under a window-space point, if any. Empty space returns `None`
    /// so the caller can start a selection band instead of a row interaction.
    fn item_at(&self, position: Point<Pixels>, tokens: &SemanticThemeTokens) -> Option<usize> {
        let viewport = self.scroll_handle.bounds();
        if !viewport.contains(&position) {
            return None;
        }
        let offset = self.scroll_handle.offset();
        let x = position.x - viewport.left() - offset.x;
        let y = position.y - viewport.top() - offset.y;
        if x < Pixels::ZERO || y < Pixels::ZERO {
            return None;
        }
        let row = (y / self.row_height) as usize;
        let index = if self.display.view_mode() == ViewMode::Grid {
            let columns = self.grid_columns.max(1);
            let tile = self.display.grid_tile_width(tokens);
            let pitch = tile + self.display.grid_gap(tokens);
            let column = (x / pitch) as usize;
            if column >= columns || x - pitch * column as f32 > tile {
                return None;
            }
            row * columns + column
        } else {
            row
        };
        (index < self.entries.len()
            && self
                .item_bounds(index, tokens)
                .is_some_and(|bounds| bounds.contains(&position)))
        .then_some(index)
    }

    /// Every entry the band rectangle actually touches. Tiles in a grid share a
    /// row but not adjacent indices, so this cannot be reduced to an index range.
    fn band_indices(&self, rect: Bounds<Pixels>, tokens: &SemanticThemeTokens) -> Vec<usize> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let viewport = self.scroll_handle.bounds();
        let rect = rect.intersect(&viewport);
        if rect.size.width <= Pixels::ZERO || rect.size.height <= Pixels::ZERO {
            return Vec::new();
        }
        let offset = self.scroll_handle.offset();
        let top = rect.top() - viewport.top() - offset.y;
        let bottom = rect.bottom() - viewport.top() - offset.y;
        let first_row = ((top / self.row_height).floor().max(0.0)) as usize;
        let mut last_row = (((bottom - px(0.5)) / self.row_height).floor().max(0.0)) as usize;
        let grid = self.display.view_mode() == ViewMode::Grid;
        let columns = self.grid_columns.max(1);
        let last_index = self.entries.len() - 1;
        last_row = last_row.min(if grid {
            last_index / columns
        } else {
            last_index
        });
        if first_row > last_row {
            return Vec::new();
        }
        let mut indices = Vec::new();
        for row in first_row..=last_row {
            let start = if grid { row * columns } else { row };
            let end = if grid {
                (start + columns).min(self.entries.len())
            } else {
                (row + 1).min(self.entries.len())
            };
            for index in start..end {
                if self
                    .item_bounds(index, tokens)
                    .is_some_and(|bounds| bounds.intersects(&rect))
                {
                    indices.push(index);
                }
            }
        }
        indices
    }

    fn apply_band(&mut self, indices: &[usize], additive: bool, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        if indices.is_empty() {
            if additive {
                return;
            }
            self.selection.clear_selection();
        } else {
            self.selection
                .select_indices(self.entries.as_slice(), indices, additive);
        }
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    fn begin_band(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let tokens = cx.theme().semantic_tokens();
        if self.item_at(event.position, &tokens).is_some() {
            return;
        }
        self.focus_handle.focus(window, cx);
        let additive = event.modifiers.control || event.modifiers.shift;
        if !additive {
            self.clear_selection(cx);
        }
        self.band = Some(SelectionBand {
            anchor: event.position,
            current: event.position,
            additive,
            dragging: false,
        });
    }

    fn drag_band(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut band) = self.band else {
            return;
        };
        if !event.dragging() {
            return;
        }
        band.current = event.position;
        band.dragging |= band.moved_past_threshold();
        self.band = Some(band);
        if band.dragging {
            let tokens = cx.theme().semantic_tokens();
            let indices = self.band_indices(band.rect(), &tokens);
            self.apply_band(&indices, band.additive, cx);
        }
        cx.notify();
    }

    fn end_band(&mut self, cx: &mut Context<Self>) {
        if self.band.take().is_some() {
            cx.notify();
        }
    }

    pub fn move_focus(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection
            .move_by(self.entries.as_slice(), delta, extend);
        if self.selection.mark() == before {
            return;
        }
        self.scroll_to_focus();
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    /// Move one visual row: one entry in list mode, one grid row in grid mode.
    pub fn move_vertical(&mut self, direction: isize, extend: bool, cx: &mut Context<Self>) {
        let step = match self.display.view_mode() {
            ViewMode::List => 1,
            ViewMode::Grid => self.grid_columns.max(1) as isize,
        };
        self.move_focus(direction * step, extend, cx);
    }

    pub fn toggle_focused(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.selection.focus_index() {
            self.click_index(index, true, false, cx);
        }
    }

    pub fn move_to_index(&mut self, index: usize, extend: bool, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection
            .move_to(self.entries.as_slice(), index, extend);
        if self.selection.mark() == before {
            return;
        }
        self.scroll_to_focus();
        self.sync_dnd_payload();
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
        let before = self.selection.mark();
        self.selection
            .click_at(self.entries.as_slice(), index, toggle, extend);
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    /// Moves keyboard focus without changing which entries are selected, used
    /// when a right click lands on an item that is already part of the
    /// selection.
    pub fn focus_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection.set_focus(self.entries.as_slice(), index);
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection.select_all(self.entries.as_slice());
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection.clear_selection();
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
        cx.emit(FileListEvent::SelectionChanged);
        cx.notify();
    }

    pub fn restore_keys(&mut self, keys: Vec<EntryKey>, cx: &mut Context<Self>) {
        let before = self.selection.mark();
        self.selection.restore_keys(self.entries.as_slice(), keys);
        if self.selection.mark() == before {
            return;
        }
        self.sync_dnd_payload();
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

    fn begin_load(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn load_all(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let path = self.path.clone();
        let options = self.options.clone();
        self.spawn_listing(cx, move || backend.list(&path, &options));
    }

    fn listing_fingerprint(entries: &[Entry]) -> [u8; 32] {
        let mut hasher = Hasher::new();
        for entry in entries {
            let kind = match entry.kind {
                EntryKind::File => 0,
                EntryKind::Directory => 1,
                EntryKind::Symlink => 2,
                EntryKind::Other => 3,
            };
            hasher.update(&entry.id.to_le_bytes());
            hasher.update(entry.name.as_encoded_bytes());
            hasher.update(&[0]);
            hasher.update(entry.path.as_os_str().as_encoded_bytes());
            hasher.update(&[0]);
            hasher.update(&[kind]);
            hasher.update(&entry.size.to_le_bytes());
            hasher.update(&entry.modified.to_le_bytes());
            hasher.update(&entry.created.to_le_bytes());
            hasher.update(&entry.accessed.to_le_bytes());
        }
        *hasher.finalize().as_bytes()
    }

    fn listing_from_sorted(
        entries: Arc<Vec<Entry>>,
        row_height: Pixels,
        row_cache: &Arc<Mutex<RowCache>>,
    ) -> PreparedListing {
        let prepared = row_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .prepare(&entries);
        let item_sizes = vec![size(Pixels::ZERO, row_height); entries.len()];
        let fingerprint = Self::listing_fingerprint(&entries);
        let index = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (EntryKey::from_entry(entry), index))
            .collect();
        PreparedListing {
            entries,
            prepared,
            item_sizes,
            fingerprint,
            index,
        }
    }

    fn build_listing(
        mut entries: Vec<Entry>,
        options: &ListOptions,
        row_height: Pixels,
        row_cache: &Arc<Mutex<RowCache>>,
    ) -> PreparedListing {
        sort_entries(&mut entries, options);
        Self::listing_from_sorted(Arc::new(entries), row_height, row_cache)
    }

    fn prepare_listing(&self, entries: Arc<Vec<Entry>>) -> PreparedListing {
        Self::listing_from_sorted(entries, self.row_height, &self.row_cache)
    }

    fn spawn_listing<F>(&mut self, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce() -> CoreResult<Vec<Entry>> + Send + 'static,
    {
        let generation = self.begin_load();
        let path = self.path.clone();
        let options = self.options.clone();
        let guard_options = options.clone();
        let row_height = self.row_height;
        let row_cache = self.row_cache.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result: CoreResult<PreparedListing> = cx
                .background_executor()
                .spawn(async move {
                    let entries = work()?;
                    Ok(Self::build_listing(
                        entries, &options, row_height, &row_cache,
                    ))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation
                    || this.path != path
                    || this.options != guard_options
                {
                    return;
                }
                match result {
                    Ok(listing) => {
                        let changed = this.apply_entries(listing, cx);
                        if changed {
                            cx.emit(FileListEvent::SelectionChanged);
                        }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if this.apply_error(message.clone(), cx) {
                            cx.emit(FileListEvent::ListingFailed(message));
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn apply_entries(&mut self, listing: PreparedListing, cx: &mut Context<Self>) -> bool {
        if self.fingerprint == listing.fingerprint && self.error.is_none() {
            return false;
        }
        self.selection.reconcile(listing.entries.as_slice());
        self.index = listing.index;
        self.fingerprint = listing.fingerprint;
        self.thumbnail_info.clear();
        self.entries = listing.entries;
        self.install_item_sizes(listing.item_sizes);
        self.prepared = Rc::new(listing.prepared);
        self.sync_dnd_payload();
        self.error = None;
        cx.notify();
        true
    }

    fn install_item_sizes(&mut self, sizes: Vec<gpui::Size<Pixels>>) {
        if self.display.view_mode() == ViewMode::List {
            let reusable = self.item_sizes.len() == sizes.len()
                && self
                    .item_sizes
                    .first()
                    .is_none_or(|size| size.height == self.row_height)
                && sizes
                    .first()
                    .is_none_or(|size| size.height == self.row_height);
            if !reusable {
                self.item_sizes = Rc::new(sizes);
            }
        }
        self.sync_item_sizes();
    }

    fn apply_error(&mut self, message: String, cx: &mut Context<Self>) -> bool {
        if self.error.as_deref() == Some(message.as_str()) {
            return false;
        }
        self.error = Some(message);
        cx.notify();
        true
    }

    fn scroll_to_focus(&self) {
        if let Some(index) = self.selection.focus_index() {
            let item = match self.display.view_mode() {
                ViewMode::List => index,
                ViewMode::Grid => index / self.grid_columns.max(1),
            };
            self.scroll_handle.scroll_to_item(item, ScrollStrategy::Top);
        }
    }

    fn virtual_item_count(&self) -> usize {
        match self.display.view_mode() {
            ViewMode::List => self.entries.len(),
            ViewMode::Grid => self.entries.len().div_ceil(self.grid_columns.max(1)),
        }
    }

    fn row_height(display: &DisplayOptions, cx: &App) -> Pixels {
        let tokens = cx.theme().semantic_tokens();
        match display.view_mode() {
            ViewMode::List => display.row_height(&tokens),
            ViewMode::Grid => display.grid_row_height(&tokens),
        }
    }

    fn sync_item_sizes(&mut self) {
        let count = self.virtual_item_count();
        let same = self.item_sizes.len() == count
            && self
                .item_sizes
                .first()
                .is_none_or(|size| size.height == self.row_height);
        if !same {
            self.item_sizes = Rc::new(vec![size(Pixels::ZERO, self.row_height); count]);
        }
    }

    fn sync_row_height(&mut self, cx: &App) {
        let row_height = Self::row_height(&self.display, cx);
        if row_height != self.row_height {
            self.row_height = row_height;
            self.sync_item_sizes();
        }
    }

    /// Recomputes the column count from the width the workspace gave the list.
    /// Returns whether the grid changed, so callers can request a frame.
    fn sync_grid_columns(&mut self, cx: &App) -> bool {
        if self.display.view_mode() != ViewMode::Grid {
            return false;
        }
        let tokens = cx.theme().semantic_tokens();
        let gap = self.display.grid_gap(&tokens);
        let columns = grid_columns(
            self.content_width - gap,
            self.display.grid_tile_width(&tokens),
            gap,
        );
        if columns == self.grid_columns {
            return false;
        }
        self.grid_columns = columns;
        self.sync_item_sizes();
        true
    }

    fn icon(icon_resource: Resource, icon_size: Pixels, slot: Pixels) -> Div {
        div()
            .w(slot)
            .h(slot)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(ImageSource::Resource(icon_resource))
                    .w(icon_size)
                    .h(icon_size),
            )
    }

    fn fallback_icon(resource: Resource, icon_size: Pixels, slot: Pixels) -> AnyElement {
        div()
            .w(slot)
            .h(slot)
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(ImageSource::Resource(resource))
                    .w(icon_size)
                    .h(icon_size),
            )
            .into_any_element()
    }

    fn leading_visual(
        &self,
        thumbnail: Option<ThumbnailInfo>,
        icon_resource: Resource,
        icon_size: Pixels,
        slot: Pixels,
        symlink: bool,
        tokens: &SemanticThemeTokens,
        cx: &App,
    ) -> Option<Div> {
        let visual = match self.display.effective_mode() {
            EffectiveDisplayMode::Icons => Self::icon(icon_resource, icon_size, slot),
            EffectiveDisplayMode::Thumbnails => {
                let Some(info) = thumbnail else {
                    return self
                        .display
                        .icon_fallback()
                        .then(|| Self::icon(icon_resource, icon_size, slot));
                };
                let Some(source) = self.thumbnails.read(cx).resource(&info.key) else {
                    return self
                        .display
                        .icon_fallback()
                        .then(|| Self::icon(icon_resource, icon_size, slot));
                };
                let radius = tokens.radius.md;
                if info.mime.as_ref() == "inode/directory" {
                    // Dolphin-style: keep the folder glyph and sit the preview
                    // on it as a small, borderless, rounded emblem.
                    let emblem = (icon_size * FOLDER_EMBLEM_RATIO).max(px(10.));
                    let inset = ((slot - icon_size) * 0.5).max(Pixels::ZERO) + px(1.);
                    div()
                        .relative()
                        .w(slot)
                        .h(slot)
                        .flex_shrink_0()
                        .child(Self::icon(icon_resource, icon_size, slot))
                        .child(
                            div()
                                .absolute()
                                .bottom(inset)
                                .right(inset)
                                .w(emblem)
                                .h(emblem)
                                .overflow_hidden()
                                .rounded(radius)
                                .child(
                                    img(ImageSource::Resource(source))
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .rounded(radius),
                                ),
                        )
                } else {
                    let fallback = icon_resource;
                    div()
                        .w(slot)
                        .h(slot)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(ImageSource::Resource(source))
                                .w(icon_size)
                                .h(icon_size)
                                .rounded(radius)
                                .with_fallback(move || {
                                    Self::fallback_icon(fallback.clone(), icon_size, slot)
                                }),
                        )
                }
            }
            EffectiveDisplayMode::None => return None,
        };
        if !symlink {
            return Some(visual);
        }
        let badge = (icon_size * SYMLINK_BADGE_RATIO).max(px(10.));
        let inset = ((slot - icon_size) * 0.5).max(Pixels::ZERO) + px(1.);
        Some(
            div()
                .relative()
                .w(slot)
                .h(slot)
                .flex_shrink_0()
                .child(visual)
                .child(
                    div()
                        .absolute()
                        .bottom(inset)
                        .right(inset)
                        .w(badge)
                        .h(badge)
                        .rounded(tokens.radius.sm)
                        .bg(tokens.colors.background)
                        .child(
                            img(ImageSource::Resource(crate::system_icons::icon_resource(
                                crate::system_icons::FILE_SYMLINK_ICON,
                            )))
                            .w(badge)
                            .h(badge),
                        ),
                ),
        )
    }

    fn request_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.display.show_thumbnails() {
            return;
        }
        let Some(row) = self.prepared.get(index) else {
            return;
        };
        // Once the cache knows this key there is nothing to do on later frames;
        // skipping the entity update keeps drag frames cheap.
        if let Some(Some(info)) = self.thumbnail_info.get(&row.key)
            && self.thumbnails.read(cx).contains(&info.key)
        {
            return;
        }
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let info = match self.thumbnail_info.get(&row.key) {
            Some(Some(info)) => info.clone(),
            Some(None) => return,
            None => {
                let supported = match entry.kind {
                    EntryKind::Directory => true,
                    EntryKind::File => supports_mime(&row.mime),
                    _ => false,
                };
                let info = supported.then(|| ThumbnailInfo {
                    key: ThumbnailKey::new(&entry.path),
                    source: Arc::<Path>::from(entry.path.as_path()),
                    mime: row.mime.clone(),
                });
                self.thumbnail_info.insert(row.key.clone(), info.clone());
                let Some(info) = info else {
                    return;
                };
                info
            }
        };
        self.thumbnails.update(cx, |cache, cx| {
            cache.request(&info.key, &info.source, row.mtime, info.mime.as_ref(), cx);
        });
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.display.view_mode() == ViewMode::Grid {
            return self.render_grid_rows(range, cx);
        }
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let icon_size = self.display.icon_size(&tokens);
        let slot = if icon_size > tokens.spacing.lg {
            icon_size
        } else {
            tokens.spacing.lg
        };
        let mut rows = Vec::with_capacity(range.end.saturating_sub(range.start));
        for index in range {
            let Some(row) = self.prepared.get(index).cloned() else {
                continue;
            };
            self.request_thumbnail(index, cx);
            let thumbnail = self.thumbnail_info.get(&row.key).cloned().flatten();
            let mut name_cell = div().flex().items_center().gap(spacing.sm);
            if let Some(visual) = self.leading_visual(
                thumbnail,
                row.icon_resource.clone(),
                icon_size,
                slot,
                row.symlink,
                &tokens,
                cx,
            ) {
                name_cell = name_cell.child(visual);
            }
            name_cell = name_cell.child(div().truncate().child(row.name.clone()));
            let content = div()
                .w_full()
                .flex()
                .items_center()
                .child(self.cell(ListColumn::Name, name_cell, spacing))
                .child(self.cell(ListColumn::Size, row.size.clone(), spacing))
                .child(self.cell(ListColumn::Modified, row.modified.clone(), spacing))
                .child(self.cell(ListColumn::Created, row.created.clone(), spacing))
                .child(self.cell(ListColumn::Accessed, row.accessed.clone(), spacing))
                .child(self.cell(ListColumn::Kind, row.kind_label.clone(), spacing));
            let mut opacity = 1.0;
            if row.name.starts_with('.') {
                opacity *= HIDDEN_ENTRY_OPACITY;
            }
            if self.cut_paths.contains(&row.key.path) {
                opacity *= CUT_ENTRY_OPACITY;
            }
            let content = if opacity < 1.0 {
                content.opacity(opacity)
            } else {
                content
            };
            rows.push(self.interactive_cell(
                cx,
                index,
                &row,
                content,
                &tokens,
                self.row_height,
                None,
            ));
        }
        rows
    }

    fn render_grid_rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let icon_size = self.display.grid_icon_size(&tokens);
        let tile_width = self.display.grid_tile_width(&tokens);
        let tile_height = self.display.grid_tile_height(&tokens);
        let grid_gap = self.display.grid_gap(&tokens);
        let columns = self.grid_columns.max(1);
        let mut bands = Vec::with_capacity(range.end.saturating_sub(range.start));
        for band_index in range {
            let mut band = div()
                .id(("grid-band", band_index))
                .w_full()
                .h(self.row_height)
                .flex()
                .gap(grid_gap);
            for column in 0..columns {
                let index = band_index * columns + column;
                let Some(row) = self.prepared.get(index).cloned() else {
                    continue;
                };
                self.request_thumbnail(index, cx);
                let thumbnail = self.thumbnail_info.get(&row.key).cloned().flatten();
                let mut tile = div()
                    .w(tile_width)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_start()
                    .gap(spacing.sm)
                    .px(spacing.md)
                    .py(spacing.md);
                if let Some(visual) = self.leading_visual(
                    thumbnail,
                    row.grid_icon_resource.clone(),
                    icon_size,
                    icon_size,
                    row.symlink,
                    &tokens,
                    cx,
                ) {
                    tile = tile.child(visual);
                }
                tile = tile.child(
                    div().w_full().flex().justify_center().child(
                        div()
                            .truncate()
                            .text_size(tokens.typography.sm.size)
                            .child(row.name.clone()),
                    ),
                );
                let mut opacity = 1.0;
                if row.name.starts_with('.') {
                    opacity *= HIDDEN_ENTRY_OPACITY;
                }
                if self.cut_paths.contains(&row.key.path) {
                    opacity *= CUT_ENTRY_OPACITY;
                }
                let tile = if opacity < 1.0 {
                    tile.opacity(opacity)
                } else {
                    tile
                };
                band = band.child(
                    self.interactive_cell(
                        cx,
                        index,
                        &row,
                        tile,
                        &tokens,
                        tile_height,
                        Some(tile_width),
                    ),
                );
            }
            bands.push(band.into_any_element());
        }
        bands
    }

    fn interactive_cell(
        &self,
        cx: &mut Context<Self>,
        index: usize,
        row: &PreparedRow,
        content: Div,
        tokens: &SemanticThemeTokens,
        height: Pixels,
        width: Option<Pixels>,
    ) -> AnyElement {
        let grid = self.display.view_mode() == ViewMode::Grid;
        let selected = self.selection.contains(&row.key);
        let focused = self.selection.focused() == Some(&row.key);
        let (background, foreground, hoverable) = if selected {
            (tokens.colors.selection, tokens.colors.foreground, false)
        } else if focused {
            (
                tokens.colors.secondary,
                tokens.colors.secondary_foreground,
                false,
            )
        } else {
            let stripe = if !grid && index.is_multiple_of(2) {
                tokens.colors.surface
            } else {
                tokens.colors.background
            };
            (stripe, tokens.colors.foreground, true)
        };
        let element = div()
            .id(ElementId::NamedInteger(row.path_key.clone(), row.key.id))
            .when_some(width, |cell, width| cell.w(width))
            .when(width.is_none(), |cell| cell.w_full())
            .h(height)
            .flex()
            .items_center()
            .bg(background)
            .text_color(foreground)
            .text_size(tokens.typography.md.size)
            .truncate()
            .when(grid, |cell| cell.rounded(tokens.radius.md))
            .when(hoverable, |cell| {
                cell.hover(|style| style.bg(tokens.colors.muted))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
                let modifiers = event.modifiers();
                this.click_index(index, modifiers.control, modifiers.shift, cx);
                if event.click_count() >= 2 {
                    this.activate_index(index, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    let modifiers = event.modifiers;
                    // Keep an existing multi-selection intact when it is
                    // right-clicked; only move focus to the clicked row.
                    if !modifiers.control && !modifiers.shift && selected {
                        this.focus_index(index, cx);
                    } else {
                        this.click_index(index, modifiers.control, modifiers.shift, cx);
                    }
                }),
            )
            .child(content);
        let into = row.into.clone();
        let payload = if selected {
            &self.dnd_payload
        } else {
            &row.drag_payload
        };
        let row_element = draggable_row(
            element,
            &self.dnd,
            payload,
            into,
            Some(row.icon_resource.clone()),
            tokens,
        );
        let Some(bindings) = self.menu.clone() else {
            return row_element.into_any_element();
        };
        let list = cx.weak_entity();
        with_dynamic_context_menu(row_element, bindings, move |cx| {
            list.upgrade()
                .map(|list| MenuTarget::for_selection(list.read(cx).selection().len()))
                .unwrap_or(MenuTarget::Background)
        })
        .into_any_element()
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
        // GPUI drops `active_drag` on mouse-up even when no target accepted
        // it. Clear the controller's transient drag state at the same point so
        // hover feedback cannot stay stuck after a cancelled drag.
        if !cx.has_active_drag() && self.dnd.read(cx).is_drag_active() {
            self.dnd.update(cx, |controller, cx| {
                controller.cancel(cx);
            });
        }
        self.sync_row_height(cx);
        // A KDE font change alters the type scale, so tile width and column
        // count move with it even when the window itself did not resize.
        self.sync_grid_columns(cx);
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let header_height = tokens.typography.md.line_height + spacing.sm;
        let columns = [
            ListColumn::Name,
            ListColumn::Size,
            ListColumn::Modified,
            ListColumn::Created,
            ListColumn::Accessed,
            ListColumn::Kind,
        ];
        let mut header = div()
            .flex()
            .items_center()
            .h(header_height)
            .text_color(tokens.colors.muted_foreground)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            );
        for (i, column) in columns.into_iter().enumerate() {
            if i > 0 {
                header = header.child(
                    div()
                        .w(tokens.spacing.hairline)
                        .h(header_height * 0.5)
                        .flex_shrink_0()
                        .self_center()
                        .bg(tokens.colors.border),
                );
            }
            let active = self.options.sort_key == column.sort_key();
            let indicator: &'static str = if active {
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
                .when(!indicator.is_empty(), |el| el.child(indicator))
                .child(column.label());
            let cell = self
                .cell(column, content, spacing)
                .id(("sort", column as usize))
                .text_size(tokens.typography.xs.size)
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

        let mut rows = v_virtual_list(
            cx.entity(),
            "list-entries",
            self.item_sizes.clone(),
            move |this, range: Range<usize>, _window, cx| this.render_rows(range, cx),
        )
        .with_scroll_handle(&self.scroll_handle)
        .track_scroll(&self.scroll_handle);
        rows.style().overflow.x = Some(Overflow::Hidden);
        rows.style().overflow.y = Some(Overflow::Scroll);
        let mut viewport = div()
            .relative()
            .flex_1()
            .child(rows.flex_1())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.begin_band(event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.drag_band(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.end_band(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.end_band(cx);
                }),
            );
        if let Some(band) = self.band.filter(|band| band.dragging) {
            let rect = band.rect();
            let fill_color = tokens.colors.selection.opacity(BAND_FILL_OPACITY);
            let edge_color = tokens.colors.selection;
            let radius = tokens.radius.md;
            viewport = viewport.child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, _| {
                        let rect = rect.intersect(&bounds);
                        if rect.size.width <= Pixels::ZERO || rect.size.height <= Pixels::ZERO {
                            return;
                        }
                        window.paint_quad(
                            fill(rect, fill_color)
                                .corner_radii(radius)
                                .border_widths(px(BAND_BORDER_WIDTH))
                                .border_color(edge_color),
                        );
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        let rows = viewport.child(
            Scrollbar::vertical(&self.scroll_handle)
                .id("view-scrollbar")
                .viewport_from_layout()
                .mode(ScrollbarMode::Always),
        );
        // Empty list space belongs to the list, not to a row: right-clicking
        // there shows background actions only.
        let rows = match self.menu.clone() {
            Some(bindings) => with_target_context_menu(rows, bindings, MenuTarget::Background)
                .into_any_element(),
            None => rows.into_any_element(),
        };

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
                this.move_vertical(1, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveUp, _, cx| {
                this.move_vertical(-1, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveRight, _, cx| {
                this.move_focus(1, false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &MoveLeft, _, cx| {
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
                    this.move_vertical(1, true, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &ExtendSelectionUp, _, cx| {
                    this.move_vertical(-1, true, cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &SelectAll, _, cx| {
                this.select_all(cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &ToggleSelection, _, cx| {
                this.toggle_focused(cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &Open, _, cx| {
                this.activate_focused(cx);
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
            }))
            .on_scroll(
                cx.listener(|this: &mut Self, event: &ScrollEvent, window, cx| {
                    if !event.modifiers.control {
                        return;
                    }
                    let direction = match event.delta {
                        ScrollDelta::Pixels(delta) if delta.y > Pixels::ZERO => -1,
                        ScrollDelta::Pixels(delta) if delta.y < Pixels::ZERO => 1,
                        ScrollDelta::Lines(delta) if delta.y > 0.0 => -1,
                        ScrollDelta::Lines(delta) if delta.y < 0.0 => 1,
                        _ => return,
                    };
                    cx.stop_propagation();
                    window.prevent_default();
                    let Some(settings) = this.settings.clone() else {
                        return;
                    };
                    let snapshot = settings.step_icon_size_scale(direction);
                    settings.queue_write_debounced(cx.background_executor());
                    cx.emit(FileListEvent::SettingsChanged(snapshot));
                }),
            );
        if self.display.view_mode() == ViewMode::List {
            body = body.child(header);
        }
        body = body.child(rows);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .px(tokens.spacing.sm)
                    .py(tokens.spacing.xs)
                    .text_color(tokens.colors.destructive)
                    .child(error.clone()),
            );
        }
        drop_target_viewport(body, &self.dnd)
    }
}
