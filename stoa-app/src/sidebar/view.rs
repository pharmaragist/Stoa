use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, ClickEvent, ClipboardItem, Context,
    Div, DragMoveEvent, ElementId, Empty, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, div, linear_color_stop, linear_gradient, px, relative, svg,
    transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, IconName, SemanticThemeTokens, Sizable as _, Size};

use crate::display::format_size;
use crate::dnd::DndPayload;
use crate::extensions::ExtensionRegistry;
use crate::nav::NavSnapshot;
use crate::settings::SettingsStore;
use crate::system_icons;

use super::model::{
    PinDrag, SidebarEvent, SidebarRow, activate_event, default_pins_path, load_rows, save_pins,
    unpin_event,
};

const HEADING_HEIGHT: Pixels = px(40.);
const ROW_HEIGHT: Pixels = px(44.);
const DRIVE_ROW_HEIGHT: Pixels = px(64.);
const TAIL_HEIGHT: Pixels = px(40.);
const UNPIN_ZONE_HEIGHT: Pixels = px(48.);
const LIST_GAP: Pixels = px(2.);
const BUTTON_SIZE: Pixels = px(28.);
const PILL_SPRING_DURATION: Duration = Duration::from_millis(380);
const PILL_EXIT_DURATION: Duration = Duration::from_millis(220);
const DRIVE_POLL: Duration = Duration::from_secs(15);
const ANCESTOR_MIN_DEPTH: usize = 4;
const DEFAULT_WIDTH_UNITS: f32 = 6.;
const NETWORK_FS: [&str; 6] = ["nfs", "cifs", "smb", "sshfs", "fuse.sshfs", "davfs"];

fn spring_ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (-7.5 * t).exp() * (9.5 * t).cos()
}

#[derive(Clone, PartialEq)]
struct DriveInfo {
    total: u64,
    available: u64,
    removable: bool,
    network: bool,
    free_text: SharedString,
}

fn read_drives() -> HashMap<PathBuf, DriveInfo> {
    sysinfo::Disks::new_with_refreshed_list()
        .iter()
        .map(|disk| {
            let fs = disk.file_system().to_string_lossy().to_lowercase();
            let total = disk.total_space();
            let available = disk.available_space();
            let free_text = SharedString::from(format!(
                "{} free of {}",
                format_size(available),
                format_size(total)
            ));
            (
                disk.mount_point().to_path_buf(),
                DriveInfo {
                    total,
                    available,
                    removable: disk.is_removable(),
                    network: NETWORK_FS.iter().any(|n| fs.starts_with(n)),
                    free_text,
                },
            )
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Places,
    Drives,
    Extension(usize),
    Pinned,
}

struct ExtensionSectionDisplay {
    plugin: SharedString,
    title: SharedString,
    heading_id: ElementId,
    rows: Vec<DisplayRow>,
}

#[derive(Clone, Copy)]
enum Item {
    Heading(Section),
    Row(Section, usize),
    Tail,
}

#[derive(Clone, Copy, PartialEq)]
struct PillRect {
    y: Pixels,
    h: Pixels,
    strong: bool,
}

struct DisplayRow {
    source: Arc<SidebarRow>,
    label: SharedString,
    icon_path: SharedString,
    id: ElementId,
    unpin_id: Option<ElementId>,
    eject_id: Option<ElementId>,
    group: SharedString,
}

fn row_key(row: &SidebarRow, index: usize) -> u64 {
    let mut hasher = DefaultHasher::new();
    match row {
        SidebarRow::Extension { plugin, id, .. } => {
            plugin.hash(&mut hasher);
            id.hash(&mut hasher);
        }
        _ => match row.path() {
            Some(path) => path.hash(&mut hasher),
            None if !row.label().is_empty() => row.label().hash(&mut hasher),
            None => index.hash(&mut hasher),
        },
    }
    hasher.finish()
}

fn element_id(section_key: &str, key: u64, part: &str) -> ElementId {
    ElementId::Name(SharedString::from(format!(
        "sidebar-{section_key}-{key:x}-{part}"
    )))
}

impl DisplayRow {
    fn new(section: Section, section_key: &str, index: usize, row: SidebarRow) -> Self {
        let key = row_key(&row, index);
        let label = SharedString::from(row.label());

        let icon_path = match &row {
            SidebarRow::Place { label, .. } => SharedString::new_static(match label.as_str() {
                "Home" => system_icons::SIDEBAR_USER_HOME_ICON,
                "Desktop" => system_icons::SIDEBAR_FRAME_ICON,
                "Documents" => system_icons::SIDEBAR_FOLDER_DOCUMENTS_ICON,
                "Templates" => system_icons::SIDEBAR_FOLDER_TEMPLATES_ICON,
                "Downloads" => system_icons::SIDEBAR_FOLDER_DOWNLOAD_ICON,
                "Music" => system_icons::SIDEBAR_FOLDER_MUSIC_ICON,
                "Pictures" => system_icons::SIDEBAR_GALLERY_ICON,
                "Videos" => system_icons::SIDEBAR_FOLDER_VIDEOS_ICON,
                "Trash" => system_icons::SIDEBAR_TRASH_ICON,
                _ => system_icons::SIDEBAR_FOLDER_ICON,
            }),
            SidebarRow::Drive { .. } => {
                SharedString::new_static(system_icons::SIDEBAR_HARD_DRIVE_ICON)
            }
            SidebarRow::Pin { .. } => {
                SharedString::new_static(system_icons::SIDEBAR_FOLDER_ICON)
            }
            SidebarRow::Extension { icon, .. } => SharedString::from(icon.clone()),
        };

        Self {
            source: Arc::new(row),
            label,
            icon_path,
            id: element_id(section_key, key, "row"),
            unpin_id: (section == Section::Pinned)
                .then(|| element_id(section_key, key, "unpin")),
            eject_id: (section == Section::Drives)
                .then(|| element_id(section_key, key, "eject")),
            group: SharedString::from(format!("sidebar-{section_key}-{key:x}")),
        }
    }

    fn path(&self) -> Option<&Path> {
        self.source.path()
    }
}

fn same_rows(left: &[DisplayRow], right: &[DisplayRow]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| a.source == b.source)
}

#[derive(Clone, Copy)]
struct ResizeGesture {
    start_x: Pixels,
    start_width: f32,
}

struct ResizeDrag;

pub struct SidebarView {
    registry: Arc<ExtensionRegistry>,
    places: Vec<DisplayRow>,
    drives: Vec<DisplayRow>,
    extensions: Vec<ExtensionSectionDisplay>,
    pins: Vec<DisplayRow>,
    drive_info: HashMap<PathBuf, DriveInfo>,
    collapsed: HashSet<Section>,
    missing: HashSet<PathBuf>,

    nav: NavSnapshot,
    config_path: PathBuf,
    settings: Option<SettingsStore>,
    resize: Option<ResizeGesture>,

    load_generation: u64,
    pin_write_generation: Arc<AtomicU64>,
    pin_write_lock: Arc<Mutex<()>>,

    selected: Option<(Section, usize, bool)>,
    pill: Option<PillRect>,
    prev_pill: Option<PillRect>,
    exiting_pill: Option<PillRect>,
    pill_generation: u64,
    pill_anim_started: Option<Instant>,

    focus_handle: FocusHandle,
    focused: Option<(Section, usize)>,
    pin_drag_active: bool,
}

impl SidebarView {
    pub fn new(
        _window: &mut Window,
        registry: Arc<ExtensionRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            registry,
            places: Vec::new(),
            drives: Vec::new(),
            extensions: Vec::new(),
            pins: Vec::new(),
            drive_info: HashMap::new(),
            collapsed: HashSet::new(),
            missing: HashSet::new(),
            nav: NavSnapshot {
                path: PathBuf::new(),
                can_go_parent: false,
                can_go_back: false,
                can_go_forward: false,
                location_open: false,
            },
            config_path: default_pins_path(),
            settings: None,
            resize: None,
            load_generation: 0,
            pin_write_generation: Arc::new(AtomicU64::new(0)),
            pin_write_lock: Arc::new(Mutex::new(())),
            selected: None,
            pill: None,
            prev_pill: None,
            exiting_pill: None,
            pill_generation: 0,
            pill_anim_started: None,
            focus_handle: cx.focus_handle(),
            focused: None,
            pin_drag_active: false,
        };
        this.reload(cx);
        cx.observe_global::<system_icons::IconTheme>(|_, cx| cx.notify())
            .detach();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                let info = cx
                    .background_executor()
                    .spawn(async { read_drives() })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let mounts_changed = this.drive_info.len() != info.len()
                        || this.drive_info.keys().any(|k| !info.contains_key(k));
                    if this.drive_info != info {
                        this.drive_info = info;
                        this.sync_pill();
                        cx.notify();
                    }
                    if mounts_changed {
                        this.reload(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(DRIVE_POLL).await;
            }
        })
        .detach();
        this
    }

    pub fn set_settings(&mut self, settings: SettingsStore) {
        self.settings = Some(settings);
    }

    pub fn set_nav_state(&mut self, snapshot: NavSnapshot, cx: &mut Context<Self>) {
        let changed = self.nav.path != snapshot.path;
        self.nav = snapshot;
        if changed {
            self.sync_pill();
            cx.notify();
        }
    }

    fn sections(&self) -> Vec<Section> {
        let mut sections = vec![Section::Places, Section::Drives];
        sections.extend((0..self.extensions.len()).map(Section::Extension));
        sections.push(Section::Pinned);
        sections
    }

    fn rows(&self, section: Section) -> &[DisplayRow] {
        match section {
            Section::Places => &self.places,
            Section::Drives => &self.drives,
            Section::Extension(index) => self
                .extensions
                .get(index)
                .map_or(&[], |extension| extension.rows.as_slice()),
            Section::Pinned => &self.pins,
        }
    }

    fn section_title(&self, section: Section) -> SharedString {
        match section {
            Section::Places => SharedString::new_static("Places"),
            Section::Drives => SharedString::new_static("Drives"),
            Section::Extension(index) => self
                .extensions
                .get(index)
                .map_or_else(|| SharedString::new_static("Extensions"), |extension| extension.title.clone()),
            Section::Pinned => SharedString::new_static("Pinned"),
        }
    }

    fn is_collapsed(&self, section: Section) -> bool {
        self.collapsed.contains(&section)
    }

    fn drive_info_for(&self, section: Section, row: &DisplayRow) -> Option<DriveInfo> {
        (section == Section::Drives)
            .then(|| row.path().and_then(|p| self.drive_info.get(p)).cloned())
            .flatten()
    }

    /// Cached drives and devices for the collapsed actions strip, reusing the
    /// sidebar's background-polled drive list instead of polling in `render`.
    pub fn quick_drives(&self) -> Vec<(SharedString, SharedString, PathBuf)> {
        self.drives
            .iter()
            .filter_map(|row| {
                let path = row.path()?.to_path_buf();
                let info = self.drive_info.get(&path);
                let icon_path = match info {
                    Some(i) if i.network => {
                        SharedString::new_static(system_icons::SIDEBAR_NETWORK_DRIVE_ICON)
                    }
                    Some(i) if i.removable => {
                        SharedString::new_static(system_icons::SIDEBAR_USB_DRIVE_ICON)
                    }
                    _ => row.icon_path.clone(),
                };
                Some((row.label.clone(), icon_path, path))
            })
            .collect()
    }

    fn item_height(&self, item: Item) -> Pixels {
        match item {
            Item::Heading(_) => HEADING_HEIGHT,
            Item::Row(section, index) => {
                if self
                    .drive_info_for(section, &self.rows(section)[index])
                    .is_some()
                {
                    DRIVE_ROW_HEIGHT
                } else {
                    ROW_HEIGHT
                }
            }
            Item::Tail => TAIL_HEIGHT,
        }
    }

    fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        for section in self.sections() {
            let rows = self.rows(section);
            if rows.is_empty() {
                continue;
            }
            items.push(Item::Heading(section));
            if self.is_collapsed(section) {
                continue;
            }
            items.extend((0..rows.len()).map(|i| Item::Row(section, i)));
            if section == Section::Pinned {
                items.push(Item::Tail);
            }
        }
        items
    }

    fn visible_rows(&self) -> Vec<(Section, usize)> {
        self.items()
            .into_iter()
            .filter_map(|item| match item {
                Item::Row(s, i) => Some((s, i)),
                _ => None,
            })
            .collect()
    }

    fn is_blocked_from_pinning(&self, candidate: &Path) -> bool {
        self.sections()
            .into_iter()
            .flat_map(|s| self.rows(s))
            .filter_map(DisplayRow::path)
            .any(|existing| existing == candidate)
    }

    fn find_selected(&self) -> Option<(Section, usize, bool)> {
        let target = self.nav.path.as_path();
        if target.as_os_str().is_empty() {
            return None;
        }
        let mut best: Option<(Section, usize, bool, usize)> = None;
        for section in self.sections() {
            for (index, row) in self.rows(section).iter().enumerate() {
                let Some(path) = row.path() else { continue };
                let exact = path == target;
                let depth = path.components().count();
                if !exact && (depth < ANCESTOR_MIN_DEPTH || !target.starts_with(path)) {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((_, _, best_exact, best_depth)) => {
                        (exact && !best_exact) || (exact == best_exact && depth > best_depth)
                    }
                };
                if better {
                    best = Some((section, index, exact, depth));
                }
            }
        }
        best.map(|(s, i, e, _)| (s, i, e))
    }

    fn pill_rect(&self, section: Section, index: usize, strong: bool) -> Option<PillRect> {
        let mut y = px(0.);
        for item in self.items() {
            let h = self.item_height(item);
            if let Item::Row(s, i) = item
                && s == section
                && i == index
            {
                return Some(PillRect { y, h, strong });
            }
            y += h + LIST_GAP;
        }
        None
    }

    fn sync_pill(&mut self) {
        self.selected = self.find_selected();
        let next = self
            .selected
            .and_then(|(s, i, exact)| self.pill_rect(s, i, exact));
        if next == self.pill {
            return;
        }
        self.pill_generation = self.pill_generation.wrapping_add(1);
        self.pill_anim_started = Some(Instant::now());
        if next.is_some() {
            self.exiting_pill = None;
            self.prev_pill = self.pill;
        } else {
            self.exiting_pill = self.pill;
            self.prev_pill = None;
        }
        self.pill = next;
    }

    fn render_pills(&self, tokens: &SemanticThemeTokens, reduced: bool) -> Vec<AnyElement> {
        let margin = tokens.spacing.sm;
        let fill = tokens.colors.selection;
        let radius = tokens.radius.full;
        let generation = self.pill_generation;
        let animating = !reduced
            && self
                .pill_anim_started
                .is_some_and(|t| t.elapsed() < PILL_SPRING_DURATION);
        let id = |name: &'static str| ElementId::NamedInteger(name.into(), generation);
        let mut elements = Vec::new();

        if animating && let Some(pill) = self.exiting_pill {
            elements.push(
                div()
                    .id(id("sidebar-pill-exit"))
                    .absolute()
                    .top(pill.y)
                    .h(pill.h)
                    .rounded(radius)
                    .bg(fill)
                    .with_animation(
                        id("pill-exit"),
                        Animation::new(PILL_EXIT_DURATION).with_easing(spring_ease),
                        move |el, delta| {
                            let inset = px(6. * delta);
                            el.opacity((1. - delta).clamp(0., 1.))
                                .left(margin + inset)
                                .right(margin + inset)
                        },
                    )
                    .into_any_element(),
            );
        }

        if let Some(target) = self.pill {
            let base = div()
                .id(id("sidebar-pill"))
                .absolute()
                .left(margin)
                .right(margin)
                .rounded(radius)
                .bg(if target.strong { fill } else { fill.alpha(0.5) });

            elements.push(match (animating, self.prev_pill) {
                (true, Some(from)) => base
                    .with_animation(
                        id("pill-slide"),
                        Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                        move |el, delta| {
                            el.top(from.y + (target.y - from.y) * delta)
                                .h(from.h + (target.h - from.h) * delta)
                        },
                    )
                    .into_any_element(),
                (true, None) => base
                    .top(target.y)
                    .h(target.h)
                    .with_animation(
                        id("pill-enter"),
                        Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                        move |el, delta| {
                            let inset = px(6. * (1. - delta));
                            el.opacity(delta.clamp(0., 1.))
                                .left(margin + inset)
                                .right(margin + inset)
                        },
                    )
                    .into_any_element(),
                _ => base.top(target.y).h(target.h).into_any_element(),
            });
        }
        elements
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let generation = self.load_generation.wrapping_add(1);
        self.load_generation = generation;
        let config_path = self.config_path.clone();
        let guard_path = config_path.clone();
        let registry = self.registry.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move { load_rows(&config_path, &registry) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.load_generation == generation && this.config_path == guard_path {
                    this.apply_rows(rows, cx);
                }
            });
        })
        .detach();
    }

    fn apply_rows(&mut self, rows: super::model::SidebarRows, cx: &mut Context<Self>) {
        let places = Self::build_rows(Section::Places, "place", rows.places);
        let drives = Self::build_rows(Section::Drives, "drive", rows.drives);
        let extensions: Vec<ExtensionSectionDisplay> = rows
            .extensions
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let key = section.plugin.clone();
                let rows = Self::build_rows(Section::Extension(index), &key, section.rows);
                ExtensionSectionDisplay {
                    plugin: SharedString::from(section.plugin.clone()),
                    title: SharedString::from(section.title),
                    heading_id: ElementId::Name(SharedString::from(format!(
                        "sidebar-heading-{}",
                        section.plugin
                    ))),
                    rows,
                }
            })
            .collect();
        let pins = Self::build_rows(Section::Pinned, "pin", rows.pins);
        let same_extensions = self.extensions.len() == extensions.len()
            && self
                .extensions
                .iter()
                .zip(&extensions)
                .all(|(left, right)| {
                    left.plugin == right.plugin
                        && left.title == right.title
                        && same_rows(&left.rows, &right.rows)
                });
        if same_rows(&self.places, &places)
            && same_rows(&self.drives, &drives)
            && same_extensions
            && same_rows(&self.pins, &pins)
        {
            return;
        }
        self.places = places;
        self.drives = drives;
        self.extensions = extensions;
        self.pins = pins;
        self.sync_pill();
        self.refresh_missing(cx);
        cx.notify();
    }

    fn build_rows(section: Section, key: &str, rows: Vec<SidebarRow>) -> Vec<DisplayRow> {
        rows.into_iter()
            .enumerate()
            .map(|(i, row)| DisplayRow::new(section, key, i, row))
            .collect()
    }

    fn refresh_missing(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .pins
            .iter()
            .filter_map(|r| r.path().map(Path::to_path_buf))
            .collect();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let missing: HashSet<PathBuf> = cx
                .background_executor()
                .spawn(async move { paths.into_iter().filter(|p| !p.exists()).collect() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.missing != missing {
                    this.missing = missing;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn pin(&mut self, path: impl Into<PathBuf>, cx: &mut Context<Self>) {
        self.pin_many(vec![path.into()], cx);
    }

    pub fn unpin(&mut self, path: &Path, cx: &mut Context<Self>) {
        let before = self.pins.len();
        self.pins.retain(|row| row.path() != Some(path));
        if self.pins.len() != before {
            self.commit_pins(cx);
        }
    }

    pub fn pin_many(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut changed = false;
        for path in paths {
            if path.is_dir() && !self.is_blocked_from_pinning(&path) {
                let index = self.pins.len();
                self.pins.push(DisplayRow::new(
                    Section::Pinned,
                    "pin",
                    index,
                    SidebarRow::Pin { path },
                ));
                changed = true;
            }
        }
        if changed {
            self.collapsed.remove(&Section::Pinned);
            self.commit_pins(cx);
        }
    }

    pub fn reorder_pin(&mut self, path: &Path, to: &Path, cx: &mut Context<Self>) {
        if path == to {
            return;
        }
        let Some(from) = self.pins.iter().position(|r| r.path() == Some(path)) else {
            return;
        };
        let moved = self.pins.remove(from);
        let Some(target) = self.pins.iter().position(|r| r.path() == Some(to)) else {
            self.pins.insert(from, moved);
            return;
        };
        self.pins.insert(target, moved);
        self.commit_pins(cx);
    }

    pub fn move_pin_to_end(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(from) = self.pins.iter().position(|r| r.path() == Some(path)) else {
            return;
        };
        if from + 1 == self.pins.len() {
            return;
        }
        let moved = self.pins.remove(from);
        self.pins.push(moved);
        self.commit_pins(cx);
    }

    fn commit_pins(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let paths: Vec<PathBuf> = self
            .pins
            .iter()
            .filter_map(|r| r.path().map(Path::to_path_buf))
            .collect();
        let generation = self.pin_write_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let latest = self.pin_write_generation.clone();
        let lock = self.pin_write_lock.clone();
        let config_path = self.config_path.clone();
        cx.background_executor()
            .spawn(async move {
                let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                if latest.load(Ordering::Acquire) == generation {
                    save_pins(&config_path, &paths);
                }
            })
            .detach();
        self.sync_pill();
        self.refresh_missing(cx);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return;
        }
        let last = rows.len() - 1;
        let current = self.focused.and_then(|f| rows.iter().position(|r| *r == f));

        let next = match event.keystroke.key.as_str() {
            "down" => Some(current.map_or(0, |i| (i + 1).min(last))),
            "up" => Some(current.map_or(0, |i| i.saturating_sub(1))),
            "home" => Some(0),
            "end" => Some(last),
            "enter" => {
                if let Some(i) = current {
                    let (section, index) = rows[i];
                    cx.emit(activate_event(&self.rows(section)[index].source));
                }
                None
            }
            "delete" | "backspace" => {
                if let Some(i) = current
                    && rows[i].0 == Section::Pinned
                    && let Some(ev) = unpin_event(&self.rows(Section::Pinned)[rows[i].1].source)
                {
                    cx.emit(ev);
                }
                None
            }
            _ => return,
        };

        if let Some(i) = next {
            self.focused = Some(rows[i]);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn static_id(name: &'static str) -> ElementId {
        ElementId::Name(SharedString::new_static(name))
    }

    fn accept_pin_drops(
        element: Stateful<Div>,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        Self::accept_pin_drops_styled(element, tokens, false, cx)
    }

    fn accept_pin_drops_styled(
        element: Stateful<Div>,
        tokens: &SemanticThemeTokens,
        sidebar_gradient: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let accent = tokens.colors.primary;
        let fill = if sidebar_gradient {
            linear_gradient(
                0.0,
                linear_color_stop(accent.alpha(0.24), 0.0),
                linear_color_stop(accent.alpha(0.0), 0.35),
            )
        } else {
            accent.alpha(0.10).into()
        };
        element
            // Highlight only for payloads that can actually be pinned: a
            // directory drag. Internal file drags get no highlight and emit
            // no request.
            .drag_over::<DndPayload>(move |s, payload, _, _| {
                if payload.items().iter().any(|item| item.is_dir) {
                    s.bg(fill)
                } else {
                    s
                }
            })
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(fill))
            .on_drop::<DndPayload>(cx.listener(|_, payload: &DndPayload, _, cx| {
                let paths: Vec<PathBuf> = payload
                    .items()
                    .iter()
                    .filter(|item| item.is_dir)
                    .map(|item| item.path.clone())
                    .collect();
                if !paths.is_empty() {
                    cx.emit(SidebarEvent::PinPaths(paths));
                }
            }))
            .on_drop::<ExternalPaths>(cx.listener(|_, paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                if !paths.is_empty() {
                    cx.emit(SidebarEvent::PinPaths(paths));
                }
            }))
    }

    fn insertion_line(group: SharedString, inset: Pixels, tokens: &SemanticThemeTokens) -> Div {
        let accent = tokens.colors.primary;
        div()
            .absolute()
            .top(px(-2.))
            .left(inset)
            .right(inset)
            .h(px(2.))
            .rounded(px(1.))
            .bg(transparent_black())
            .group_drag_over::<PinDrag>(group, move |s| s.bg(accent))
    }

    fn heading(
        &self,
        section: Section,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let collapsed = self.is_collapsed(section);
        let element = div()
            .id(match section {
                Section::Places => Self::static_id("sidebar-heading-place"),
                Section::Drives => Self::static_id("sidebar-heading-drive"),
                Section::Pinned => Self::static_id("sidebar-heading-pin"),
                Section::Extension(index) => self.extensions.get(index).map_or_else(
                    || Self::static_id("sidebar-heading-extension"),
                    |extension| extension.heading_id.clone(),
                ),
            })
            .h(HEADING_HEIGHT)
            .flex_shrink_0()
            .mx(tokens.spacing.sm)
            .px(tokens.spacing.lg)
            .rounded(tokens.radius.full)
            .flex()
            .items_center()
            .gap(tokens.spacing.sm)
            .text_size(tokens.typography.sm.size)
            .line_height(tokens.typography.sm.line_height)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tokens.colors.muted_foreground)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.collapsed.remove(&section) {
                    this.collapsed.insert(section);
                }
                this.sync_pill();
                cx.notify();
            }))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .with_size(Size::Small)
                .text_color(tokens.colors.muted_foreground),
            )
            .child(self.section_title(section));

        if section == Section::Pinned {
            Self::accept_pin_drops(element, tokens, cx)
        } else {
            element
        }
    }

    fn tail(tokens: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let group = SharedString::new_static("sidebar-pin-tail");
        let element = div()
            .id(Self::static_id("sidebar-pin-tail"))
            .group(group.clone())
            .relative()
            .h(TAIL_HEIGHT)
            .flex_shrink_0()
            .mx(tokens.spacing.sm)
            .rounded(tokens.radius.full)
            .child(Self::insertion_line(group, tokens.spacing.lg, tokens))
            .on_drop::<PinDrag>(cx.listener(|this, drag: &PinDrag, _, cx| {
                this.pin_drag_active = false;
                this.move_pin_to_end(&drag.path, cx);
            }));
        Self::accept_pin_drops(element, tokens, cx)
    }

    fn unpin_zone(tokens: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let destructive = tokens.colors.destructive;
        div()
            .id(Self::static_id("sidebar-unpin-zone"))
            .h(UNPIN_ZONE_HEIGHT)
            .flex_shrink_0()
            .mx(tokens.spacing.sm)
            .mb(tokens.spacing.sm)
            .rounded(tokens.radius.full)
            .border_1()
            .border_dashed()
            .border_color(destructive.alpha(0.5))
            .flex()
            .items_center()
            .justify_center()
            .text_size(tokens.typography.xs.size)
            .text_color(destructive)
            .child("Drop here to unpin")
            .drag_over::<PinDrag>(move |s, _, _, _| {
                s.bg(destructive.alpha(0.14)).border_color(destructive)
            })
            .on_drop::<PinDrag>(cx.listener(|this, drag: &PinDrag, _, cx| {
                this.pin_drag_active = false;
                cx.emit(SidebarEvent::Unpin(drag.path.clone()));
            }))
    }

    fn resize_handle(&self, tokens: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let unit = tokens.spacing.xxl;
        div()
            .id(Self::static_id("sidebar-resize-handle"))
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(6.))
            .cursor_col_resize()
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2
                    && let Some(settings) = this.settings.clone()
                {
                    let mut next = settings.snapshot();
                    next.sidebar_width = DEFAULT_WIDTH_UNITS;
                    settings.update(next);
                    settings.queue_write(cx.background_executor());
                    cx.emit(SidebarEvent::Resized);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, event: &MouseDownEvent, _, _| {
                    if let Some(settings) = &this.settings {
                        this.resize = Some(ResizeGesture {
                            start_x: event.position.x,
                            start_width: settings.snapshot().sidebar_width,
                        });
                    }
                }),
            )
            .on_drag(ResizeDrag, |_, _, _, app| app.new(|_| Empty))
            .on_drag_move(cx.listener(
                move |this: &mut Self, event: &DragMoveEvent<ResizeDrag>, _, cx| {
                    let (Some(gesture), Some(settings)) = (this.resize, this.settings.clone())
                    else {
                        return;
                    };
                    let before = settings.snapshot().sidebar_width;
                    let mut next = settings.snapshot();
                    next.sidebar_width =
                        gesture.start_width + (event.event.position.x - gesture.start_x) / unit;
                    settings.update(next);
                    if settings.snapshot().sidebar_width != before {
                        settings.queue_write(cx.background_executor());
                        cx.emit(SidebarEvent::Resized);
                    }
                },
            ))
    }

    fn row(
        &self,
        section: Section,
        index: usize,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let display = &self.rows(section)[index];
        let is_pin = section == Section::Pinned;
        let info = self.drive_info_for(section, display);

        let current = self
            .selected
            .is_some_and(|(s, i, _)| s == section && i == index);
        let exact = current && self.selected.is_some_and(|(_, _, e)| e);
        let missing = display.path().is_some_and(|p| self.missing.contains(p));

        let text_color = if missing {
            tokens.colors.muted_foreground
        } else {
            tokens.colors.foreground
        };
        let icon_color = if missing {
            tokens.colors.muted_foreground
        } else if current {
            tokens.colors.primary
        } else {
            tokens.colors.foreground
        };
        let icon_size = tokens.typography.lg.size;
        let icon_path = match &info {
            Some(i) if i.network => {
                SharedString::new_static(system_icons::SIDEBAR_NETWORK_DRIVE_ICON)
            }
            Some(i) if i.removable => {
                SharedString::new_static(system_icons::SIDEBAR_USB_DRIVE_ICON)
            }
            _ => display.icon_path.clone(),
        };

        let free_text = info.as_ref().map(|i| i.free_text.clone());
        let used = info.as_ref().map_or(0., |i| {
            if i.total == 0 {
                0.
            } else {
                1. - i.available as f32 / i.total as f32
            }
        });
        let bar_color = if used > 0.9 {
            tokens.colors.destructive
        } else {
            tokens.colors.primary
        };

        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.))
            .child(
                div()
                    .truncate()
                    .text_size(tokens.typography.md.size)
                    .font_weight(tokens.typography.md.weight)
                    .text_color(text_color)
                    .child(display.label.clone()),
            )
            .when_some(free_text, |text, free| {
                text.child(
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded(tokens.radius.full)
                        .bg(tokens.colors.muted.alpha(0.6))
                        .child(
                            div()
                                .h_full()
                                .w(relative(used.clamp(0., 1.)))
                                .rounded(tokens.radius.full)
                                .bg(bar_color),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(tokens.typography.xs.size)
                        .text_color(tokens.colors.muted_foreground)
                        .child(free),
                )
            });

        let navigate = Arc::clone(&display.source);
        let source = Arc::clone(&display.source);

        let mut container = div()
            .id(display.id.clone())
            .group(display.group.clone())
            .relative()
            .h(self.item_height(Item::Row(section, index)))
            .flex_shrink_0()
            .mx(tokens.spacing.sm)
            .px(tokens.spacing.lg)
            .flex()
            .items_center()
            .gap(tokens.spacing.md)
            .rounded(tokens.radius.full)
            .when(!exact, |row| {
                row.hover(|s| s.bg(tokens.colors.muted.alpha(0.5)))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focused = Some((section, index));
                window.focus(&this.focus_handle, cx);
                cx.emit(activate_event(&navigate));
            }))
            .child(
                div()
                    .w(icon_size)
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        svg()
                            .path(icon_path)
                            .w(icon_size)
                            .h(icon_size)
                            .text_color(icon_color),
                    ),
            )
            .child(text)
            .when(missing, |row| {
                row.child(
                    Icon::new(IconName::TriangleAlert)
                        .with_size(Size::Small)
                        .text_color(tokens.colors.destructive),
                )
            });

        if is_pin {
            container = Self::accept_pin_drops(container, tokens, cx);
        }

        if is_pin && let Some(path) = display.path().map(Path::to_path_buf) {
            let reorder_to = path.clone();
            let weak = cx.entity().downgrade();
            container = container
                .child(Self::insertion_line(
                    display.group.clone(),
                    tokens.spacing.lg,
                    tokens,
                ))
                .on_drag(PinDrag { path }, move |_, _, _, app| {
                    let _ = weak.update(app, |this, cx| {
                        this.pin_drag_active = true;
                        cx.notify();
                    });
                    app.new(|_| Empty)
                })
                .on_drop::<PinDrag>(cx.listener(move |this, drag: &PinDrag, _, cx| {
                    this.pin_drag_active = false;
                    this.reorder_pin(&drag.path, &reorder_to, cx);
                }));
        }

        if let Some(unpin_id) = &display.unpin_id {
            let unpin_source = Arc::clone(&display.source);
            container = container.child(
                Button::new(unpin_id.clone())
                    .icon(IconName::Close)
                    .ghost()
                    .with_size(Size::Small)
                    .w(BUTTON_SIZE)
                    .h(BUTTON_SIZE)
                    .rounded_full()
                    .tooltip("Unpin")
                    .opacity(0.)
                    .group_hover(display.group.clone(), |s| s.opacity(1.))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(ev) = unpin_event(&unpin_source) {
                            cx.emit(ev);
                        }
                    })),
            );
        }

        let eject_path = info
            .as_ref()
            .filter(|i| i.removable)
            .and_then(|_| display.path().map(Path::to_path_buf));
        if let (Some(eject_id), Some(path)) = (&display.eject_id, eject_path.clone()) {
            container = container.child(
                Button::new(eject_id.clone())
                    .ghost()
                    .with_size(Size::Small)
                    .w(BUTTON_SIZE)
                    .h(BUTTON_SIZE)
                    .rounded_full()
                    .tooltip("Eject")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::Eject(path.clone()));
                    }))
                    .child(
                        svg()
                            .path(SharedString::new_static(system_icons::SIDEBAR_EJECT_ICON))
                            .w(px(16.))
                            .h(px(16.))
                            .text_color(tokens.colors.muted_foreground),
                    ),
            );
        }

        let weak = cx.entity().downgrade();
        let path = display.path().map(Path::to_path_buf);
        let is_drive = section == Section::Drives;
        container.context_menu(move |menu, _window, _cx| {
            let open_weak = weak.clone();
            let open_source = Arc::clone(&source);
            let mut menu = menu.item(PopupMenuItem::new("Open").on_click(move |_, _, cx| {
                let _ = open_weak.update(cx, |_, cx| cx.emit(activate_event(&open_source)));
            }));

            if let Some(path) = path.clone() {
                menu = menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                }));
            }

            if is_drive && let Some(path) = path.clone() {
                let cleanup_weak = weak.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("Disk Cleanup").on_click(move |_, _, cx| {
                        let _ = cleanup_weak
                            .update(cx, |_, cx| cx.emit(SidebarEvent::DiskCleanup(path.clone())));
                    }),
                );
            }

            if let Some(path) = eject_path.clone() {
                let eject_weak = weak.clone();
                menu =
                    menu.separator()
                        .item(PopupMenuItem::new("Eject").on_click(move |_, _, cx| {
                            let _ = eject_weak
                                .update(cx, |_, cx| cx.emit(SidebarEvent::Eject(path.clone())));
                        }));
            }

            if is_pin {
                let unpin_weak = weak.clone();
                let unpin_source = Arc::clone(&source);
                menu =
                    menu.separator()
                        .item(PopupMenuItem::new("Unpin").on_click(move |_, _, cx| {
                            if let Some(ev) = unpin_event(&unpin_source) {
                                let _ = unpin_weak.update(cx, |_, cx| cx.emit(ev));
                            }
                        }));
            }
            menu
        })
    }
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl Focusable for SidebarView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SidebarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);

        if !cx.has_active_drag() {
            self.pin_drag_active = false;
        }

        let mut list = div()
            .id(Self::static_id("sidebar-scroll"))
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(LIST_GAP)
            .pb(tokens.spacing.sm)
            .children(self.render_pills(
                &tokens,
                cx.theme().motion_tokens().duration_normal.is_zero(),
            ));

        for item in self.items() {
            match item {
                Item::Heading(section) => list = list.child(self.heading(section, &tokens, cx)),
                Item::Row(section, index) => {
                    list = list.child(self.row(section, index, &tokens, cx))
                }
                Item::Tail => list = list.child(Self::tail(&tokens, cx)),
            }
        }

        let drop_layer = Self::accept_pin_drops_styled(
            div()
                .id(Self::static_id("sidebar-drop-layer"))
                .absolute()
                .inset_0(),
            &tokens,
            true,
            cx,
        );

        div()
            .id(Self::static_id("sidebar"))
            .key_context("Sidebar")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .pt(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .child(drop_layer)
            .child(list)
            .when(self.pin_drag_active, |el| {
                el.child(Self::unpin_zone(&tokens, cx))
            })
            .child(self.resize_handle(&tokens, cx))
    }
}
