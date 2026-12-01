use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, ClickEvent, Context, Div,
    DragMoveEvent, ElementId, Empty, EventEmitter, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div, px, svg,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, SemanticThemeTokens, Sizable as _, Size,
};

use crate::actions;
use crate::dnd::DndPayload;
use crate::nav::NavSnapshot;
use crate::settings::SettingsStore;
use crate::system_icons;

use super::model::{
    PinDrag, SidebarEvent, SidebarRow, activate_event, default_pins_path, load_rows, save_pins,
    unpin_event,
};

const HEADING_HEIGHT: Pixels = px(34.);
const ROW_HEIGHT_SINGLE: Pixels = px(40.);
const ROW_HEIGHT_DETAIL: Pixels = px(52.);
const LIST_GAP: Pixels = px(2.);
const PILL_SPRING_DURATION: Duration = Duration::from_millis(380);

fn spring_ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (-7.5 * t).exp() * (9.5 * t).cos()
}

fn normalize_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Clone, Copy, PartialEq)]
struct PillRect {
    y: Pixels,
    h: Pixels,
}

struct DisplayRow {
    source: Arc<SidebarRow>,
    label: SharedString,
    detail: Option<SharedString>,
    icon_path: SharedString,
    id: ElementId,
    unpin_id: Option<ElementId>,
    group: SharedString,
    emphasized: bool,
}

impl DisplayRow {
    fn new(section: &'static str, index: usize, row: SidebarRow) -> Self {
        let label = SharedString::from(row.label());
        let detail = row
            .detail()
            .map(str::to_owned)
            .or_else(|| match &row {
                SidebarRow::Pin { path } => path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_string_lossy().into_owned()),
                _ => None,
            })
            .map(SharedString::from);

        let icon_path = SharedString::new_static(match &row {
            SidebarRow::Place { label, .. } => match *label {
                "Home" => system_icons::SIDEBAR_USER_HOME_ICON,
                "Desktop" => system_icons::SIDEBAR_FRAME_ICON,
                "Documents" => system_icons::SIDEBAR_FOLDER_DOCUMENTS_ICON,
                "Downloads" => system_icons::SIDEBAR_FOLDER_DOWNLOAD_ICON,
                "Music" => system_icons::SIDEBAR_FOLDER_MUSIC_ICON,
                "Pictures" => system_icons::SIDEBAR_GALLERY_ICON,
                "Videos" => system_icons::SIDEBAR_FOLDER_VIDEOS_ICON,
                "Trash" => system_icons::SIDEBAR_TRASH_ICON,
                _ => system_icons::SIDEBAR_FOLDER_ICON,
            },
            SidebarRow::Drive { .. } => system_icons::SIDEBAR_HARD_DRIVE_ICON,
            SidebarRow::Pin { .. } => system_icons::SIDEBAR_STAR_ICON,
        });

        let emphasized = matches!(row, SidebarRow::Place { .. });
        let unpin_id = matches!(row, SidebarRow::Pin { .. })
            .then(|| SidebarView::row_id(section, index, "unpin"));

        Self {
            source: Arc::new(row),
            label,
            detail,
            icon_path,
            id: SidebarView::row_id(section, index, "row"),
            unpin_id,
            group: SharedString::from(format!("sidebar-{section}-{index}")),
            emphasized,
        }
    }

    fn path(&self) -> Option<&Path> {
        self.source.path()
    }
}

fn same_rows(left: &[DisplayRow], right: &[DisplayRow]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| a.source == b.source)
}

fn payload_paths(payload: &DndPayload) -> Vec<PathBuf> {
    payload.items().iter().map(|i| i.path.clone()).collect()
}

#[derive(Clone, Copy)]
struct ResizeGesture {
    start_x: Pixels,
    start_width: f32,
}

struct ResizeDrag;

pub struct SidebarView {
    places: Vec<DisplayRow>,
    drives: Vec<DisplayRow>,
    pins: Vec<DisplayRow>,
    nav: NavSnapshot,
    config_path: PathBuf,
    settings: Option<SettingsStore>,
    resize: Option<ResizeGesture>,
    load_generation: u64,
    pin_write_generation: Arc<AtomicU64>,
    pin_write_lock: Arc<Mutex<()>>,
    active_pills: Vec<PillRect>,
    prev_pills: Vec<PillRect>,
    exiting_pills: Vec<PillRect>,
    pill_generation: u64,
    pill_anim_started: Option<Instant>,
    last_pill_path: PathBuf,
    last_row_count: usize,
}

impl SidebarView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            places: Vec::new(),
            drives: Vec::new(),
            pins: Vec::new(),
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
            active_pills: Vec::new(),
            prev_pills: Vec::new(),
            exiting_pills: Vec::new(),
            pill_generation: 0,
            pill_anim_started: None,
            last_pill_path: PathBuf::new(),
            last_row_count: 0,
        };
        this.reload(cx);
        this
    }

    pub fn set_settings(&mut self, settings: SettingsStore) {
        self.settings = Some(settings);
    }

    pub fn set_nav_state(&mut self, snapshot: NavSnapshot, cx: &mut Context<Self>) {
        let changed = self.nav.path != snapshot.path
            || self.nav.can_go_back != snapshot.can_go_back
            || self.nav.can_go_forward != snapshot.can_go_forward
            || self.nav.can_go_parent != snapshot.can_go_parent;
        self.nav = snapshot;
        if changed {
            cx.notify();
        }
    }

    fn is_blocked_from_pinning(&self, candidate: &Path) -> bool {
        let normalized = normalize_path(candidate);
        self.places
            .iter()
            .chain(&self.drives)
            .chain(&self.pins)
            .filter_map(DisplayRow::path)
            .any(|existing| existing == candidate || normalize_path(existing) == normalized)
    }

    fn row_height(has_detail: bool) -> Pixels {
        if has_detail {
            ROW_HEIGHT_DETAIL
        } else {
            ROW_HEIGHT_SINGLE
        }
    }

    fn compute_pills(&self) -> Vec<PillRect> {
        let target = self.nav.path.as_path();
        if target.as_os_str().is_empty() {
            return Vec::new();
        }

        let mut pills = Vec::new();
        let mut y = px(0.);

        for (idx, section) in [&self.places, &self.drives, &self.pins]
            .into_iter()
            .enumerate()
        {
            if idx > 0 && section.is_empty() {
                continue;
            }
            y += HEADING_HEIGHT + LIST_GAP;
            for row in section {
                let h = Self::row_height(row.detail.is_some());
                if row.path() == Some(target) {
                    pills.push(PillRect { y, h });
                }
                y += h + LIST_GAP;
            }
        }
        pills
    }

    fn sync_pills(&mut self) {
        let next = self.compute_pills();
        let total_rows = self.places.len() + self.drives.len() + self.pins.len();

        if self.last_pill_path != self.nav.path || self.last_row_count != total_rows {
            self.last_pill_path = self.nav.path.clone();
            self.last_row_count = total_rows;
            if next != self.active_pills {
                self.pill_generation = self.pill_generation.wrapping_add(1);
                self.pill_anim_started = Some(Instant::now());
                if next.is_empty() {
                    self.exiting_pills = std::mem::take(&mut self.active_pills);
                    self.prev_pills.clear();
                } else {
                    self.exiting_pills.clear();
                    self.prev_pills = std::mem::replace(&mut self.active_pills, next);
                }
            }
        } else {
            self.active_pills = next;
            self.exiting_pills.clear();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let generation = self.load_generation.wrapping_add(1);
        self.load_generation = generation;
        let config_path = self.config_path.clone();
        let guard_path = config_path.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move { load_rows(&config_path) })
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
        let places = Self::build_rows("place", rows.places);
        let drives = Self::build_rows("drive", rows.drives);
        let pins = Self::build_rows("pin", rows.pins);
        if same_rows(&self.places, &places)
            && same_rows(&self.drives, &drives)
            && same_rows(&self.pins, &pins)
        {
            return;
        }
        self.places = places;
        self.drives = drives;
        self.pins = pins;
        cx.notify();
    }

    fn build_rows(section: &'static str, rows: Vec<SidebarRow>) -> Vec<DisplayRow> {
        rows.into_iter()
            .enumerate()
            .map(|(i, row)| DisplayRow::new(section, i, row))
            .collect()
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
            if !self.is_blocked_from_pinning(&path) {
                let index = self.pins.len();
                self.pins
                    .push(DisplayRow::new("pin", index, SidebarRow::Pin { path }));
                changed = true;
            }
        }
        if changed {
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
        let Some(mut target) = self.pins.iter().position(|r| r.path() == Some(to)) else {
            return;
        };
        let mut rows = std::mem::take(&mut self.pins);
        let moved = rows.remove(from);
        if from < target {
            target = target.saturating_sub(1);
        }
        rows.insert(target, moved);
        self.pins = Self::build_rows(
            "pin",
            rows.into_iter().map(|r| (*r.source).clone()).collect(),
        );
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
        cx.notify();
    }

    fn row_id(section: &'static str, index: usize, part: &'static str) -> ElementId {
        ElementId::Name(SharedString::from(format!(
            "sidebar-{section}-{index}-{part}"
        )))
    }

    fn static_id(name: &'static str) -> ElementId {
        ElementId::Name(SharedString::new_static(name))
    }

    fn resize_handle(&self, tokens: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let unit = tokens.spacing.xxl;
        div()
            .id(Self::static_id("sidebar-resize-handle"))
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(tokens.spacing.sm)
            .cursor_col_resize()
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

    fn sidebar_drop_highlight(
        element: Stateful<Div>,
        tokens: &SemanticThemeTokens,
    ) -> Stateful<Div> {
        let fill = tokens.colors.primary.alpha(0.08);
        let outline = tokens.colors.primary.alpha(0.65);
        let border = px(1.5);
        element
            .drag_over::<DndPayload>(move |s, _, _, _| {
                s.bg(fill).border(border).border_color(outline)
            })
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.bg(fill).border(border).border_color(outline)
            })
            .drag_over::<PinDrag>(move |s, _, _, _| s.bg(fill).border(border).border_color(outline))
    }

    fn pin_row_drop_highlight(
        element: Stateful<Div>,
        tokens: &SemanticThemeTokens,
    ) -> Stateful<Div> {
        let fill = tokens.colors.primary.alpha(0.14);
        let accent = tokens.colors.primary;
        let line = px(2.);
        element
            .drag_over::<PinDrag>(move |s, _, _, _| s.bg(fill).border_t(line).border_color(accent))
            .drag_over::<DndPayload>(move |s, _, _, _| {
                s.bg(fill).border_t(line).border_color(accent)
            })
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.bg(fill).border_t(line).border_color(accent)
            })
    }

    fn nav_button(
        name: &'static str,
        icon: IconName,
        label: &'static str,
        enabled: bool,
        event: SidebarEvent,
        action: &dyn gpui::Action,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let variant = ButtonCustomVariant::new(cx)
            .foreground(tokens.colors.foreground)
            .hover(tokens.colors.muted.alpha(0.5))
            .active(tokens.colors.selection);

        Button::new(Self::static_id(name))
            .icon(Icon::new(icon).text_color(if enabled {
                tokens.colors.foreground
            } else {
                tokens.colors.muted_foreground
            }))
            .accessibility_label(SharedString::new_static(label))
            .tooltip_with_action(SharedString::new_static(label), action, None)
            .custom(variant)
            .rounded(tokens.radius.full)
            .with_size(Size::Large)
            .disabled(!enabled)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(event.clone())))
    }

    fn nav_controls(
        nav: &NavSnapshot,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .px(tokens.spacing.md)
            .pt(tokens.spacing.sm)
            .pb(tokens.spacing.xs)
            .flex()
            .items_center()
            .gap(tokens.spacing.xs)
            .child(Self::nav_button(
                "sidebar-nav-back",
                IconName::ArrowLeft,
                "Back",
                nav.can_go_back,
                SidebarEvent::GoBack,
                &actions::GoBack,
                tokens,
                cx,
            ))
            .child(Self::nav_button(
                "sidebar-nav-forward",
                IconName::ArrowRight,
                "Forward",
                nav.can_go_forward,
                SidebarEvent::GoForward,
                &actions::GoForward,
                tokens,
                cx,
            ))
            .child(Self::nav_button(
                "sidebar-nav-parent",
                IconName::ArrowUp,
                "Parent folder",
                nav.can_go_parent,
                SidebarEvent::GoToParent,
                &actions::GoToParent,
                tokens,
                cx,
            ))
    }

    fn heading(label: &'static str, tokens: &SemanticThemeTokens) -> impl IntoElement {
        div()
            .h(HEADING_HEIGHT)
            .flex_shrink_0()
            .px(tokens.spacing.lg)
            .pt(tokens.spacing.xs)
            .flex()
            .items_center()
            .text_size(tokens.typography.sm.size)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tokens.colors.muted_foreground)
            .child(SharedString::new_static(label))
    }

    fn render_pills(&self, tokens: &SemanticThemeTokens) -> Vec<AnyElement> {
        let margin = tokens.spacing.sm;
        let fill = tokens.colors.selection;
        let radius = tokens.radius.full;
        let generation = self.pill_generation;
        let is_animating = self
            .pill_anim_started
            .is_some_and(|t| t.elapsed() < PILL_SPRING_DURATION);

        let mut elements = Vec::new();

        if is_animating {
            for (idx, pill) in self.exiting_pills.iter().copied().enumerate() {
                elements.push(
                    div()
                        .id(ElementId::Name(SharedString::from(format!(
                            "sidebar-pill-exit-{generation}-{idx}"
                        ))))
                        .absolute()
                        .top(pill.y)
                        .h(pill.h)
                        .rounded(radius)
                        .bg(fill)
                        .with_animation(
                            SharedString::from(format!("pill-exit-{generation}-{idx}")),
                            Animation::new(Duration::from_millis(220)).with_easing(spring_ease),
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
        }

        for (idx, target) in self.active_pills.iter().copied().enumerate() {
            let pill_el = div()
                .id(ElementId::Name(SharedString::from(format!(
                    "sidebar-pill-active-{generation}-{idx}"
                ))))
                .absolute()
                .left(margin)
                .right(margin)
                .rounded(radius)
                .bg(fill);

            if !is_animating {
                elements.push(pill_el.top(target.y).h(target.h).into_any_element());
                continue;
            }

            let origin = self
                .prev_pills
                .get(idx)
                .copied()
                .or_else(|| self.prev_pills.last().copied());

            let animated = match origin {
                Some(from) => pill_el.with_animation(
                    SharedString::from(format!("pill-slide-{generation}-{idx}")),
                    Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                    move |el, delta| {
                        el.top(from.y + (target.y - from.y) * delta)
                            .h(from.h + (target.h - from.h) * delta)
                    },
                ),
                None => pill_el.top(target.y).h(target.h).with_animation(
                    SharedString::from(format!("pill-enter-{generation}-{idx}")),
                    Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                    move |el, delta| {
                        let inset = px(6. * (1. - delta));
                        el.opacity(delta.clamp(0., 1.))
                            .left(margin + inset)
                            .right(margin + inset)
                    },
                ),
            };
            elements.push(animated.into_any_element());
        }

        elements
    }

    fn row(
        &self,
        display: &DisplayRow,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = display
            .path()
            .is_some_and(|path| path == self.nav.path.as_path());
        let source = Arc::clone(&display.source);
        let navigate = Arc::clone(&display.source);
        let unpin = Arc::clone(&display.source);
        let text_color = if selected {
            tokens.colors.primary
        } else {
            tokens.colors.foreground
        };
        let icon_size = tokens.typography.md.size;

        let mut text = div()
            .flex_1()
            .min_w(tokens.spacing.xxl)
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .truncate()
                    .text_size(if display.emphasized {
                        tokens.typography.md.size
                    } else {
                        tokens.typography.sm.size
                    })
                    .font_weight(if display.emphasized {
                        tokens.typography.md.weight
                    } else {
                        tokens.typography.sm.weight
                    })
                    .text_color(text_color)
                    .child(display.label.clone()),
            );

        if let Some(detail) = &display.detail {
            text = text.child(
                div()
                    .truncate()
                    .text_size(tokens.typography.xs.size)
                    .text_color(if selected {
                        tokens.colors.primary.alpha(0.85)
                    } else {
                        tokens.colors.muted_foreground
                    })
                    .child(detail.clone()),
            );
        }

        let mut container = div()
            .id(display.id.clone())
            .group(display.group.clone())
            .h(Self::row_height(display.detail.is_some()))
            .flex_shrink_0()
            .mx(tokens.spacing.sm)
            .px(tokens.spacing.md)
            .flex()
            .items_center()
            .gap(tokens.spacing.md)
            .rounded(tokens.radius.full)
            .when(!selected, |row| {
                row.hover(|style| style.bg(tokens.colors.muted.alpha(0.5)))
            })
            .on_click(
                cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(activate_event(&navigate))),
            )
            .child(
                div()
                    .w(icon_size)
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        svg()
                            .path(display.icon_path.clone())
                            .w(icon_size)
                            .h(icon_size)
                            .text_color(text_color),
                    ),
            )
            .child(text);

        if display.unpin_id.is_some()
            && let Some(path) = display.path().map(Path::to_path_buf)
        {
            let reorder_to = path.clone();
            container = Self::pin_row_drop_highlight(
                container
                    .on_drag(PinDrag { path }, |_, _, _, app| app.new(|_| Empty))
                    .on_drop::<PinDrag>(cx.listener(move |_, drag: &PinDrag, _, cx| {
                        if drag.path != reorder_to {
                            cx.emit(SidebarEvent::ReorderPin {
                                path: drag.path.clone(),
                                to: reorder_to.clone(),
                            });
                        }
                    }))
                    .on_drop::<DndPayload>(cx.listener(|_, payload: &DndPayload, _, cx| {
                        let paths = payload_paths(payload);
                        if !paths.is_empty() {
                            cx.emit(SidebarEvent::PinPaths(paths));
                        }
                    }))
                    .on_drop::<ExternalPaths>(cx.listener(|_, paths: &ExternalPaths, _, cx| {
                        let paths = paths.paths().to_vec();
                        if !paths.is_empty() {
                            cx.emit(SidebarEvent::PinPaths(paths));
                        }
                    })),
                tokens,
            );
        }

        if let Some(unpin_id) = &display.unpin_id {
            let unpin_group = display.group.clone();
            container = container
                .on_aux_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                    if event.is_secondary()
                        && let Some(ev) = unpin_event(&unpin)
                    {
                        cx.emit(ev);
                    }
                }))
                .child(
                    div()
                        .id(unpin_id.clone())
                        .w(tokens.spacing.lg)
                        .h(tokens.spacing.lg)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(tokens.radius.full)
                        .opacity(0.)
                        .group_hover(unpin_group, |style| style.opacity(1.))
                        .hover(|style| {
                            style
                                .bg(tokens.colors.destructive.alpha(0.14))
                                .text_color(tokens.colors.destructive)
                        })
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ev) = unpin_event(&source) {
                                cx.emit(ev);
                            }
                        }))
                        .child(
                            Icon::new(IconName::Close)
                                .with_size(Size::Small)
                                .text_color(tokens.colors.muted_foreground),
                        ),
                );
        }
        container
    }
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl Render for SidebarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        self.sync_pills();

        let body = div()
            .id(Self::static_id("sidebar"))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .on_drop::<DndPayload>(cx.listener(|_, payload: &DndPayload, _, cx| {
                let paths = payload_paths(payload);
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
            .on_drop::<PinDrag>(cx.listener(|_, drag: &PinDrag, _, cx| {
                cx.emit(SidebarEvent::Unpin(drag.path.clone()));
            }));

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
            .children(self.render_pills(&tokens));

        for (idx, (title, rows)) in [
            ("Places", &self.places),
            ("Drives", &self.drives),
            ("Pinned", &self.pins),
        ]
        .into_iter()
        .enumerate()
        {
            if idx > 0 && rows.is_empty() {
                continue;
            }
            list = list.child(Self::heading(title, &tokens));
            for display in rows {
                list = list.child(self.row(display, &tokens, cx));
            }
        }

        Self::sidebar_drop_highlight(body, &tokens)
            .child(Self::nav_controls(&self.nav, &tokens, cx))
            .child(list)
            .child(self.resize_handle(&tokens, cx))
    }
}
