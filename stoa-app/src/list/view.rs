use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::ops::Range;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use blake3::Hasher;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    ImageSource, Overflow, Pixels, Resource, ScrollDelta, ScrollEvent, ScrollStrategy,
    SharedString, Stateful, WeakEntity, Window, div, img, size,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::{
    ActiveTheme, SemanticThemeTokens, SpacingTokens, VirtualListScrollHandle, v_virtual_list,
};
use stoa_core::api::{Backend, CoreResult, Entry, EntryKind, ListOptions, SortDirection, SortKey};
use stoa_core::listing::list_window;

use crate::actions::{
    ExtendSelectionDown, ExtendSelectionUp, MoveDown, MoveToFirst, MoveToLast, MoveUp, Open,
    SelectAll,
};
use crate::display::{
    display_name, format_modified_compact, format_size, mime_essence, type_label,
};
use crate::dnd::{DndController, DndItem, DndPayload, draggable_row, drop_target_viewport};
use crate::settings::{SettingsSnapshot, SettingsStore};
use crate::thumbnail::{ThumbnailCache, ThumbnailInfo, ThumbnailKey, supports_mime};

use super::display::{
    DisplayOptions, EffectiveDisplayMode, ViewMode, grid_columns, grid_icon_path as tile_icon_path,
    icon_path as row_icon_path,
};
use super::selection::{EntryKey, Selection, sort_entries};

const DEFAULT_FIRST_ROWS: usize = 50;

/// Everything a visible row needs to render, built once when the listing or
/// presentation changes so `render_rows` only assembles elements.
#[derive(Clone)]
struct PreparedRow {
    key: EntryKey,
    /// Lossless hex encoding of the exact entry path, used with `key.id` to
    /// keep GPUI element ids unique when ids collide.
    path_key: SharedString,
    /// Prebuilt image resource: `img` wraps a clone without re-parsing the
    /// path or allocating a fresh string on every visible row every frame.
    icon_resource: Resource,
    /// Full-color-only variant used by grid tiles; list icons may fall back to
    /// symbolic artwork, but large tiles must never do that.
    grid_icon_resource: Resource,
    name: SharedString,
    size: SharedString,
    modified: SharedString,
    kind_label: SharedString,
    /// Exact mtime used by the XDG thumbnail cache metadata.
    mtime: i64,
    /// Directory drop target, precomputed so renders only clone an `Arc`.
    into: Option<Arc<Path>>,
    /// Drag value for this row when it is not part of the selection, so an
    /// unselected row can be dragged without waiting for a click to select it.
    drag_payload: DndPayload,
}

/// Cheap identity check for a cached display string set. Exact names and
/// paths stay in `Entry`; only derived text is cached here.
#[derive(Clone, PartialEq)]
struct RowFingerprint {
    name: OsString,
    kind: EntryKind,
    size: u64,
    modified: i64,
}

impl RowFingerprint {
    fn new(entry: &Entry) -> Self {
        Self {
            name: entry.name.clone(),
            kind: entry.kind,
            size: entry.size,
            modified: entry.modified,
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
    kind_label: SharedString,
    into: Option<Arc<Path>>,
    drag_payload: DndPayload,
}

/// Display strings shared by full listings, first-row previews and filtered
/// subsets. Held behind a mutex so background loads can populate it without
/// doing formatting or MIME lookups on the foreground again.
#[derive(Default)]
struct RowCache {
    rows: HashMap<EntryKey, CachedRow>,
}

// Enough for two full 100k-row listings. On overflow, rows for the listing
// being prepared are kept so unchanged refreshes still reuse their text.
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
                        kind_label: row.kind_label.clone(),
                        mtime: row.fingerprint.modified,
                        into: row.into.clone(),
                        drag_payload: DndPayload::new([DndItem::from_entry(entry)]),
                    });
                if let Some(row) = reused {
                    return row;
                }
                let mime = mime_essence(&entry.path);
                let icon_path = row_icon_path(entry.kind, &mime, &entry.name.to_string_lossy());
                let grid_icon_path = tile_icon_path(entry.kind, &mime, &entry.name.to_string_lossy());
                let (icon_resource, grid_icon_resource) =
                    if entry.path.extension().and_then(|ext| ext.to_str()) == Some("desktop") {
                        if let Some(icon) = crate::system_icons::desktop_icon(&entry.path) {
                            if std::path::Path::new(&icon).is_absolute() {
                                let path = std::path::PathBuf::from(icon);
                                (Resource::Path(std::sync::Arc::from(path.clone())), Resource::Path(std::sync::Arc::from(path)))
                            } else {
                                let path = SharedString::from(format!("system-icons/full/{}", icon));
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
                    size: SharedString::from(if entry.kind == EntryKind::Directory {
                        String::new()
                    } else {
                        format_size(entry.size)
                    }),
                    modified: SharedString::from(format_modified_compact(entry.modified)),
                    kind_label: SharedString::from(type_label(entry)),
                    into: (entry.kind == EntryKind::Directory)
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
                    kind_label: cached.kind_label.clone(),
                    mtime: entry.modified,
                    into: cached.into.clone(),
                    drag_payload: cached.drag_payload.clone(),
                };
                self.rows.insert(key, cached);
                prepared
            })
            .collect()
    }
}

/// The whole result of a background load: exact entries, their prepared rows
/// and the item-size vector are built together so the three stay aligned.
struct PreparedListing {
    entries: Arc<Vec<Entry>>,
    prepared: Vec<PreparedRow>,
    item_sizes: Vec<gpui::Size<Pixels>>,
    /// Exact-content digest so unchanged relists can be skipped in O(1).
    fingerprint: [u8; 32],
    /// Exact-key index built off the foreground alongside the sorted entries.
    index: HashMap<EntryKey, usize>,
}

/// Encodes the path bytes as lowercase hex so the id stays exact even for
/// non-UTF-8 paths.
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
    /// Presentation settings changed through the list, e.g. Ctrl+scroll.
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
    /// O(1) guard for unchanged relists; exact fields are hashed off-frame.
    fingerprint: [u8; 32],
    /// Exact key to index lookup so selection work is O(selected), not O(listing).
    index: HashMap<EntryKey, usize>,
    row_cache: Arc<Mutex<RowCache>>,
    thumbnails: Entity<ThumbnailCache>,
    /// Thumbnail identities memoized only for rows that have actually been
    /// rendered, so large listings do not hash every file up front.
    thumbnail_info: HashMap<EntryKey, Option<ThumbnailInfo>>,
    prepared: Rc<Vec<PreparedRow>>,
    item_sizes: Rc<Vec<gpui::Size<Pixels>>>,
    row_height: Pixels,
    /// Current responsive tile count. One virtual item is one band of this
    /// many entries in grid mode, so focus and scroll mapping share it.
    grid_columns: usize,
    selection: Selection,
    error: Option<String>,
    generation: u64,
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
            grid_columns: 1,
            selection: Selection::default(),
            error: None,
            generation: 0,
        }
    }

    /// Shares the settings store with the list and seeds its presentation.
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

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[Entry] {
        self.entries.as_slice()
    }

    /// Cheap shared snapshot for host views that currently clone the whole
    /// listing just to borrow it or compare it. The entries themselves stay
    /// exact `OsString`/`PathBuf` data.
    pub fn entries_shared(&self) -> Arc<Vec<Entry>> {
        self.entries.clone()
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

    /// Builds the selected set from the exact-key index; cost is proportional
    /// to the selection, not to a 100k-entry listing.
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
        self.load_first_rows(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_all(cx);
    }

    pub fn set_options(&mut self, options: ListOptions, cx: &mut Context<Self>) {
        if self.options == options {
            return;
        }
        self.options = options;
        self.load_first_rows(cx);
    }

    pub fn set_display_options(&mut self, display: DisplayOptions, cx: &mut Context<Self>) {
        if self.display == display {
            return;
        }
        let layout_changed = self.display.view_mode() != display.view_mode();
        self.display = display;
        self.sync_row_height(cx);
        if layout_changed {
            self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        }
        // Scale and leading-visual preference affect only row height and
        // render-time icon choice. Prepared text is reusable, so Ctrl+scroll
        // never rebuilds 100k rows on the foreground.
        cx.notify();
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool, cx: &mut Context<Self>) {
        if self.options.show_hidden == show_hidden {
            return;
        }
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

    pub fn set_entries(&mut self, entries: Arc<Vec<Entry>>, cx: &mut Context<Self>) {
        // External entries (e.g. filter results) supersede any in-flight load.
        // They arrive already shared and sorted, so no per-entry clone is needed.
        self.begin_load();
        let listing = self.prepare_listing(entries);
        self.apply_entries(listing, cx);
    }

    /// Refreshes the drag payload only when the selected entries change.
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

    fn load_first_rows(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let options = self.options.clone();
        self.spawn_listing(
            cx,
            move || list_window(&path, &options, 0, DEFAULT_FIRST_ROWS),
            true,
        );
    }

    fn load_all(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let path = self.path.clone();
        let options = self.options.clone();
        self.spawn_listing(cx, move || backend.list(&path, &options), false);
    }

    /// Content digest over exact fields, including order and non-UTF-8 path
    /// bytes. Built with the listing so the foreground compare is O(1).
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
        }
        *hasher.finalize().as_bytes()
    }

    /// Prepares display strings, exact-key index and uniform item sizes from
    /// an already sorted, shared listing. The shared ownership lets filter
    /// results move into the list without cloning every entry on the foreground.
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

    /// Sorts a freshly listed directory off the foreground, then publishes one
    /// shared snapshot that the list, status and filter can all borrow.
    fn build_listing(
        mut entries: Vec<Entry>,
        options: &ListOptions,
        row_height: Pixels,
        row_cache: &Arc<Mutex<RowCache>>,
    ) -> PreparedListing {
        sort_entries(&mut entries, options);
        Self::listing_from_sorted(Arc::new(entries), row_height, row_cache)
    }

    /// Entries supplied by the host (filter results) are already sorted and
    /// shared; only the row cache is touched here.
    fn prepare_listing(&self, entries: Arc<Vec<Entry>>) -> PreparedListing {
        Self::listing_from_sorted(entries, self.row_height, &self.row_cache)
    }

    /// Runs a listing on the background executor and applies it only if no
    /// newer load has superseded it. Every accepted result notifies the host
    /// (via the existing semantic events) because listings are now asynchronous;
    /// the first-rows path also schedules the full listing afterwards.
    fn spawn_listing<F>(&mut self, cx: &mut Context<Self>, work: F, schedule_full: bool)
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
                            // The host derives filter/status state from this event.
                            cx.emit(FileListEvent::SelectionChanged);
                        }
                        if schedule_full {
                            // First rows stay visible until the full load lands.
                            this.load_all(cx);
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

    /// Returns whether observable state changed.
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

    /// Reuses the current Rc when the incoming uniform sizes match instead of
    /// publishing a fresh identical buffer on every unchanged relist.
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

    /// Recomputes grid columns from the last measured viewport. Until the first
    /// layout the window width minus the sidebar is the fallback; afterwards
    /// the scroll handle's own bounds give the exact view area.
    fn sync_grid_columns(&mut self, window: &Window, cx: &App) {
        if self.display.view_mode() != ViewMode::Grid {
            return;
        }
        let tokens = cx.theme().semantic_tokens();
        let measured = self.scroll_handle.base_handle().bounds().size.width;
        let available = if measured > Pixels::ZERO {
            measured
        } else {
            let sidebar = self
                .settings
                .as_ref()
                .map(|settings| tokens.spacing.xxl * settings.snapshot().sidebar_width)
                .unwrap_or(Pixels::ZERO);
            window.viewport_size().width - sidebar
        };
        let columns = grid_columns(
            available - tokens.spacing.lg,
            self.display.grid_tile_width(&tokens),
            tokens.spacing.md,
        );
        if columns != self.grid_columns {
            self.grid_columns = columns;
            self.sync_item_sizes();
        }
    }

    fn icon(icon_resource: Resource, icon_size: Pixels, slot: Pixels) -> Div {
        // `Icon::text_color` alpha-masks SVG into a tinted sprite. The pinned
        // `img` element loads the virtual path through the AssetSource and
        // paints the theme artwork directly. The slot keeps list columns and
        // square grid tiles aligned at every scale.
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
        _row: &PreparedRow,
        thumbnail: Option<ThumbnailInfo>,
        icon_resource: Resource,
        icon_size: Pixels,
        slot: Pixels,
        cx: &App,
    ) -> Option<Div> {
        match self.display.effective_mode() {
            EffectiveDisplayMode::Icons => Some(Self::icon(icon_resource, icon_size, slot)),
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
                let fallback = icon_resource;
                Some(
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
                                .with_fallback(move || {
                                    Self::fallback_icon(fallback.clone(), icon_size, slot)
                                }),
                        ),
                )
            }
            EffectiveDisplayMode::None => None,
        }
    }

    /// Requests a thumbnail only for a row the virtual list is about to draw.
    /// Thumbnail identity is memoized here, on first render, so listings do
    /// not hash every file up front. The cache deduplicates keys and does all
    /// filesystem work off-frame.
    fn request_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.display.show_thumbnails() {
            return;
        }
        let Some(row) = self.prepared.get(index).cloned() else {
            return;
        };
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let info = self
            .thumbnail_info
            .entry(row.key.clone())
            .or_insert_with(|| {
                let mime = mime_essence(&entry.path);
                (entry.kind == EntryKind::File && supports_mime(&mime)).then(|| ThumbnailInfo {
                    key: ThumbnailKey::new(&entry.path),
                    source: Arc::<Path>::from(entry.path.as_path()),
                    mime: SharedString::from(mime),
                })
            })
            .clone();
        let Some(info) = info else {
            return;
        };
        self.thumbnails.update(cx, |cache, cx| {
            cache.request(&info.key, &info.source, row.mtime, info.mime.as_ref(), cx);
        });
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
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
                &row,
                thumbnail,
                row.icon_resource.clone(),
                icon_size,
                slot,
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
                .child(self.cell(ListColumn::Kind, row.kind_label.clone(), spacing));
            rows.push(self.interactive_cell(cx, index, &row, content, &tokens, self.row_height));
        }
        rows
    }

    fn render_grid_rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let icon_size = self.display.grid_icon_size(&tokens);
        let tile_width = self.display.grid_tile_width(&tokens);
        let columns = self.grid_columns.max(1);
        let mut bands = Vec::with_capacity(range.end.saturating_sub(range.start));
        for band_index in range {
            let mut band = div()
                .id(("grid-band", band_index))
                .w_full()
                .h(self.row_height)
                .flex()
                .gap(spacing.md);
            for column in 0..columns {
                let index = band_index * columns + column;
                let Some(row) = self.prepared.get(index).cloned() else {
                    continue;
                };
                self.request_thumbnail(index, cx);
                let thumbnail = self.thumbnail_info.get(&row.key).cloned().flatten();
                // Fixed tile width keeps columns stable; content is centered
                // within each tile so labels sit under the icon.
                let mut tile = div()
                    .w(tile_width)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_start()
                    .gap(spacing.sm)
                    .px(spacing.sm)
                    .py(spacing.sm);
                if let Some(visual) = self.leading_visual(
                    &row,
                    thumbnail,
                    row.grid_icon_resource.clone(),
                    icon_size,
                    icon_size,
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
                band = band.child(
                    self.interactive_cell(cx, index, &row, tile, &tokens, self.row_height)
                        .w(tile_width),
                );
            }
            bands.push(band);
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
    ) -> Stateful<Div> {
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
            // Alternating bands are a list-only reading aid; grid tiles stay uniform.
            let stripe = if !grid && index.is_multiple_of(2) {
                tokens.colors.surface
            } else {
                tokens.colors.background
            };
            (stripe, tokens.colors.foreground, true)
        };
        let element = div()
            .id(ElementId::NamedInteger(row.path_key.clone(), row.key.id))
            .w_full()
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
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.is_secondary() {
                    return;
                }
                this.focus_handle.focus(window, cx);
                let modifiers = event.modifiers();
                this.click_index(index, modifiers.control, modifiers.shift, cx);
            }))
            .child(content);
        // Directory cells are drop destinations in their own right. The exact
        // path was prepared with the row, so render only clones an `Arc`.
        let into = row.into.clone();
        // A drag gesture never produces a click, so an unselected cell cannot
        // rely on the selection payload. Selected cells drag the whole selection.
        let payload = if selected {
            &self.dnd_payload
        } else {
            &row.drag_payload
        };
        draggable_row(element, &self.dnd, payload, into, tokens)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_row_height(cx);
        self.sync_grid_columns(window, cx);
        let tokens = cx.theme().semantic_tokens();
        let spacing = &tokens.spacing;
        let header_height = tokens.typography.md.line_height + spacing.sm;
        let mut header = div()
            .flex()
            .items_center()
            .h(header_height)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.muted_foreground)
            .border_b(tokens.spacing.hairline)
            .border_color(tokens.colors.border);
        for column in [
            ListColumn::Name,
            ListColumn::Size,
            ListColumn::Modified,
            ListColumn::Kind,
        ] {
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
                .child(column.label())
                .child(indicator);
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

        let mut rows = v_virtual_list(
            cx.entity(),
            "list-entries",
            self.item_sizes.clone(),
            move |this, range: Range<usize>, _window, cx| this.render_rows(range, cx),
        )
        .with_scroll_handle(&self.scroll_handle)
        .track_scroll(&self.scroll_handle);
        // `with_scroll_handle` keeps cross-axis measurement off the frame path
        // but rebuilds the base without overflow; restore vertical scrolling.
        rows.style().overflow.x = Some(Overflow::Hidden);
        rows.style().overflow.y = Some(Overflow::Scroll);
        // The scrollbar overlays only the rows viewport, not the header or the
        // error line, and reuses the virtual list's handle so dragging the
        // thumb scrolls the same offset the range callback reads.
        let rows = div().relative().flex_1().child(rows.flex_1()).child(
            Scrollbar::vertical(&self.scroll_handle)
                .id("view-scrollbar")
                .viewport_from_layout()
                .mode(ScrollbarMode::Always),
        );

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
            .on_scroll(
                cx.listener(|this: &mut Self, event: &ScrollEvent, window, cx| {
                    if !event.modifiers.control {
                        return;
                    }
                    // Body is the virtual list's parent, so stopping here keeps
                    // Ctrl+scroll from moving the list while ordinary scroll passes through.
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
                    // The host owns the settings fan-out to both retained children.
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
        drop_target_viewport(body, &self.dnd, &tokens)
    }
}
