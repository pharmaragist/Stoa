use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, EventEmitter, FocusHandle,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, px, transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _, Toggle, ToggleGroup};
use gpui_component::input::{
    Enter, Escape, IndentInline, Input, InputEvent, InputState, OutdentInline,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    Disableable as _, Icon, IconName, Selectable as _, SemanticThemeTokens,
    Sizable as _, Size,
};

use super::breadcrumb::BreadcrumbPath;
use super::state::NavCommand;
use super::suggestion::{Suggestion, suggest};
use super::{NavController, NavEvent, NavSnapshot};
use crate::actions::{
    CancelLocation, ConfirmLocation, GoBack, GoForward, GoToParent, NavigateToPath, OpenLocation,
};
use crate::list::ViewMode;

macro_rules! bind {
    ($el:expr, $cx:expr, $($action:ty => $command:expr),+ $(,)?) => {
        $el $(.on_action($cx.listener(|this: &mut NavBar, _: &$action, window, cx| {
            this.dispatch($command, window, cx)
        })))+
    };
}

fn guarded<R>(fallback: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

fn set<T: PartialEq>(field: &mut T, value: T) -> bool {
    let changed = *field != value;
    if changed {
        *field = value;
    }
    changed
}

fn icon(name: IconName, size: Size, color: Hsla) -> Icon {
    Icon::new(name).with_size(size).text_color(color)
}

fn node(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

#[derive(Clone)]
struct Crumb {
    path: PathBuf,
    label: SharedString,
}

struct Crumbs {
    full_path: SharedString,
    full: Vec<Crumb>,
    short: Vec<Crumb>,
}

fn build_crumbs(path: &Path, home: Option<&Path>) -> Crumbs {
    let full: Vec<Crumb> = BreadcrumbPath::parse_with_home(path, home)
        .segments
        .into_iter()
        .map(|segment| Crumb {
            path: segment.path,
            label: SharedString::from(segment.label),
        })
        .collect();
    let short = if full.len() > 1 {
        full.last().cloned().into_iter().collect()
    } else {
        full.clone()
    };
    Crumbs {
        full_path: SharedString::from(path.display().to_string()),
        full,
        short,
    }
}

struct Cycle {
    candidates: Vec<String>,
    index: usize,
}

impl Cycle {
    fn text(&self) -> &str {
        &self.candidates[self.index]
    }
}

pub struct NavBar {
    controller: NavController,
    location_input: Entity<InputState>,
    suggestions: Vec<Suggestion>,
    suggestion_index: usize,
    suggest_task: Option<Task<()>>,
    home: Option<PathBuf>,
    list_focus: Option<FocusHandle>,
    focus_handle: FocusHandle,
    cycle: Option<Cycle>,
    always_show_breadcrumbs: bool,
    search_active: bool,
    view_mode: ViewMode,
    crumbs: Crumbs,
    location_text: SharedString,
    location_suffix: Option<SharedString>,
    _blur_subscription: Subscription,
}

impl NavBar {
    pub fn new(
        path: PathBuf,
        home: Option<PathBuf>,
        always_show_breadcrumbs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let location_input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to folder…"));
        let _blur_subscription = cx.subscribe(
            &location_input,
            |this: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::Blur => this.dismiss_location(cx),
                InputEvent::Change => {
                    this.update_location_text(cx);
                    this.refresh_suggestions(cx);
                }
                _ => {}
            },
        );
        let crumbs = build_crumbs(&path, home.as_deref());
        Self {
            controller: NavController::new(path),
            location_input,
            suggestions: Vec::new(),
            suggestion_index: 0,
            suggest_task: None,
            home,
            list_focus: None,
            focus_handle: cx.focus_handle(),
            cycle: None,
            always_show_breadcrumbs,
            search_active: false,
            view_mode: ViewMode::default(),
            crumbs,
            location_text: SharedString::default(),
            location_suffix: None,
            _blur_subscription,
        }
    }

    fn rebuild_crumbs(&mut self) {
        self.crumbs = build_crumbs(self.controller.current(), self.home.as_deref());
    }

    fn update_location_text(&mut self, cx: &App) {
        let (text, suffix) = {
            let typed = self.location_input.read(cx).value();
            let suffix = self.ghost_suffix(&typed).map(SharedString::from);
            (typed, suffix)
        };
        self.location_text = text;
        self.location_suffix = suffix;
    }

    pub fn set_always_show_breadcrumbs(&mut self, value: bool, cx: &mut Context<Self>) {
        if set(&mut self.always_show_breadcrumbs, value) {
            cx.notify();
        }
    }

    pub fn set_search_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if set(&mut self.search_active, active) {
            cx.notify();
        }
    }

    pub fn set_view_mode(&mut self, view_mode: ViewMode, cx: &mut Context<Self>) {
        self.switch_mode(view_mode, cx);
    }

    pub fn current(&self) -> &Path {
        self.controller.current()
    }

    pub fn snapshot(&self) -> NavSnapshot {
        self.controller.snapshot()
    }

    pub fn history_state(&self) -> crate::nav::HistoryState<PathBuf> {
        self.controller.history_state()
    }

    pub fn restore_history(
        &mut self,
        state: crate::nav::HistoryState<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.controller.restore_history(state);
        self.rebuild_crumbs();
        cx.notify();
    }

    pub fn can_go_parent(&self) -> bool {
        self.controller.can_go_parent()
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn go_to(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<NavEvent> {
        let event = guarded(None, || self.controller.go_breadcrumb(path));
        if let Some(ref e) = event {
            self.rebuild_crumbs();
            cx.emit(e.clone());
            cx.notify();
        }
        event
    }

    pub fn apply(
        &mut self,
        command: NavCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NavEvent> {
        let event = match command {
            NavCommand::GoToParent => self.nav_and_focus(window, cx, |c| c.go_parent()),
            NavCommand::GoBack => self.nav_and_focus(window, cx, |c| c.back()),
            NavCommand::GoForward => self.nav_and_focus(window, cx, |c| c.forward()),
            NavCommand::NavigateToPath(path) => {
                self.nav_and_focus(window, cx, |c| c.go_breadcrumb(&path))
            }
            NavCommand::OpenLocation => self.open_location(window, cx),
            NavCommand::ConfirmLocation => self.commit_location(window, cx),
            NavCommand::CancelLocation => {
                self.dismiss_location(cx);
                self.focus_list(window, cx);
                None
            }
        };
        if event.is_some() {
            self.rebuild_crumbs();
        }
        event
    }

    fn dispatch(&mut self, command: NavCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(event) = self.apply(command, window, cx) {
            cx.emit(event);
        }
    }

    fn switch_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) -> bool {
        let changed = set(&mut self.view_mode, mode);
        if changed {
            cx.notify();
        }
        changed
    }

    fn nav_and_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut NavController) -> Option<NavEvent>,
    ) -> Option<NavEvent> {
        self.dismiss_location(cx);
        let event = guarded(None, || op(&mut self.controller));
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn clear_suggestions(&mut self) {
        self.suggestions.clear();
        self.suggestion_index = 0;
        self.suggest_task = None;
    }

    fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        let query = self.location_text.to_string();
        if query.trim().is_empty() {
            self.clear_suggestions();
            self.location_suffix = None;
            cx.notify();
            return;
        }
        let home = self.home.clone();
        self.suggest_task = Some(cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { suggest(&query, home.as_deref()) })
                .await;
            _ = this.update(cx, |this, cx| {
                this.suggestions = items;
                this.update_location_text(cx);
                cx.notify();
            });
        }));
    }

    fn dismiss_location(&mut self, cx: &mut Context<Self>) {
        self.cycle = None;
        self.clear_suggestions();
        if let Some(event) = guarded(None, || self.controller.cancel_location()) {
            self.update_location_text(cx);
            cx.emit(event);
            cx.notify();
        }
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        if let Some(handle) = &self.list_focus {
            guarded((), || window.focus(handle, cx));
        }
    }

    fn open_location(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        self.cycle = None;
        let event = guarded(None, || self.controller.open_location());
        let text = self.controller.location().text().to_string();
        guarded((), || {
            self.location_input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        });
        self.update_location_text(cx);
        if event.is_some() {
            cx.notify();
        }
        event
    }

    fn commit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        self.cycle = None;
        let text = guarded(None, || {
            Some(self.location_input.read(cx).value().to_string())
        })?;
        self.controller.set_location_text(text);
        let event = guarded(None, || {
            self.controller.commit_location(self.home.as_deref())
        });
        if event.is_some() {
            self.clear_suggestions();
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn ghost_suffix(&self, typed: &str) -> Option<String> {
        if typed.is_empty() || self.cycle.as_ref().is_some_and(|c| c.text() == typed) {
            return None;
        }
        let top = self.suggestions.first()?.completion_text();
        let head = top.get(..typed.len())?;
        (top.len() > typed.len() && head.eq_ignore_ascii_case(typed))
            .then(|| top[typed.len()..].to_owned())
    }

    fn complete(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.location_input.read(cx).value().to_string();
        match &mut self.cycle {
            Some(c) if c.text() == value => {
                let n = c.candidates.len();
                c.index = (c.index + if back { n - 1 } else { 1 }) % n;
            }
            _ => {
                let candidates: Vec<_> = self
                    .suggestions
                    .iter()
                    .map(|s| s.completion_text().to_owned())
                    .collect();
                if candidates.is_empty() {
                    self.cycle = None;
                    return;
                }
                let index = if back { candidates.len() - 1 } else { 0 };
                self.cycle = Some(Cycle { candidates, index });
            }
        }
        let Some(text) = self.cycle.as_ref().map(|c| c.text().to_owned()) else {
            return;
        };
        self.location_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.update_location_text(cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn nav_button(
        id: &'static str,
        name: IconName,
        enabled: bool,
        tooltip: &'static str,
        command: NavCommand,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .icon(name)
            .ghost()
            .with_size(Size::Medium)
            .w(px(38.))
            .h(px(38.))
            .rounded_full()
            .tooltip(tooltip)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.dispatch(command.clone(), window, cx);
            }))
    }

    fn search_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("nav-search")
            .icon(IconName::Search)
            .ghost()
            .with_size(Size::Medium)
            .w(px(38.))
            .h(px(38.))
            .rounded_full()
            .tooltip("Search")
            .selected(self.search_active)
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                cx.emit(NavEvent::ToggleSearch);
            }))
    }

    fn view_switcher(&self, cx: &mut Context<Self>) -> ToggleGroup {
        let weak = cx.entity().downgrade();
        ToggleGroup::new("nav-view-mode")
            .segmented()
            .single()
            .with_size(Size::Medium)
            .children([
                Toggle::new("nav-view-list")
                    .icon(IconName::Menu)
                    .tooltip("List view")
                    .checked(self.view_mode == ViewMode::List),
                Toggle::new("nav-view-grid")
                    .icon(IconName::LayoutDashboard)
                    .tooltip("Grid view")
                    .checked(self.view_mode == ViewMode::Grid),
            ])
            .on_click(move |checks, _, cx| {
                let Some(index) = checks.iter().position(|checked| *checked) else {
                    return;
                };
                let mode = if index == 0 {
                    ViewMode::List
                } else {
                    ViewMode::Grid
                };
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| {
                        if this.switch_mode(mode, cx) {
                            cx.emit(NavEvent::SetViewMode(mode));
                        }
                    });
                }
            })
    }

    fn location_bar(&self, t: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let roles = crate::theme::color_roles(cx);
        let typed = self.location_text.clone();
        let ghost = self.location_suffix.clone();
        let muted = t.colors.muted_foreground;
        let ghost_layer = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(t.typography.md.size)
            .when_some(ghost, |el, suffix| {
                el.child(div().text_color(transparent_black()).child(typed))
                    .child(div().text_color(muted.alpha(0.5)).child(suffix))
            });
        let close = Button::new("nav-location-close")
            .icon(IconName::Close)
            .ghost()
            .with_size(Size::Small)
            .w(px(28.))
            .h(px(28.))
            .rounded_full()
            .tooltip("Cancel")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.dispatch(NavCommand::CancelLocation, window, cx);
            }));
        let bar = node("nav-location")
            .key_context("location")
            .flex_1()
            .min_w_0()
            .h(px(38.))
            .pl(t.spacing.lg)
            .pr(t.spacing.xs)
            .flex()
            .items_center()
            .gap(t.spacing.sm)
            .rounded_full()
            .bg(roles.surface_container_high());
        let bar = bind!(
            bar,
            cx,
            ConfirmLocation => NavCommand::ConfirmLocation,
            CancelLocation => NavCommand::CancelLocation,
            Enter => NavCommand::ConfirmLocation,
            Escape => NavCommand::CancelLocation,
        )
        .capture_action(
            cx.listener(|this: &mut Self, _: &IndentInline, window, cx| {
                this.complete(false, window, cx)
            }),
        )
        .capture_action(
            cx.listener(|this: &mut Self, _: &OutdentInline, window, cx| {
                this.complete(true, window, cx)
            }),
        )
        .child(icon(IconName::Folder, Size::Medium, roles.on_surface_variant()).flex_shrink_0())
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(24.))
                .flex()
                .items_center()
                .child(ghost_layer)
                .child(
                    Input::new(&self.location_input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .with_size(Size::Small)
                        .px_0()
                        .w_full(),
                ),
        )
        .child(close);
        if self.suggestions.is_empty() {
            return bar;
        }
        let selected = self.suggestion_index.min(self.suggestions.len().min(8).saturating_sub(1));
        let hover_bg = roles.surface_container_highest().alpha(0.55);
        let rows = self
            .suggestions
            .iter()
            .take(8)
            .enumerate()
            .map(|(index, item)| {
                let target = item.completion_text().to_owned();
                let label = SharedString::from(target.clone());
                let is_selected = index == selected;
                let row_icon_color = if is_selected {
                    roles.primary()
                } else {
                    roles.on_surface_variant()
                };
                div()
                    .id(("nav-suggestion", index))
                    .w_full()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .gap(t.spacing.md)
                    .px(t.spacing.lg)
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(t.typography.md.size)
                    .line_height(t.typography.md.line_height)
                    .font_weight(if is_selected {
                        FontWeight::SEMIBOLD
                    } else {
                        t.typography.md.weight
                    })
                    .text_color(t.colors.foreground)
                    .when(is_selected, |el| el.bg(t.colors.selection))
                    .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.location_input.update(cx, |input, cx| {
                            input.set_value(target.clone(), window, cx);
                        });
                        this.dispatch(NavCommand::ConfirmLocation, window, cx);
                    }))
                    .child(icon(IconName::Folder, Size::Medium, row_icon_color).flex_shrink_0())
                    .child(div().flex_1().min_w_0().truncate().child(label))
            });
        div()
            .id("nav-location-wrap")
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let len = this.suggestions.len().min(8);
                if len == 0 {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "down" => {
                        cx.stop_propagation();
                        this.suggestion_index = (this.suggestion_index + 1).min(len - 1);
                        cx.notify();
                    }
                    "up" => {
                        cx.stop_propagation();
                        this.suggestion_index = this.suggestion_index.saturating_sub(1);
                        cx.notify();
                    }
                    "enter" => {
                        if let Some(item) = this.suggestions.get(this.suggestion_index.min(len - 1)) {
                            let target = item.completion_text().to_owned();
                            cx.stop_propagation();
                            this.location_input.update(cx, |input, cx| {
                                input.set_value(target, window, cx);
                            });
                            this.dispatch(NavCommand::ConfirmLocation, window, cx);
                        }
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.clear_suggestions();
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .child(bar)
            .child(
                gpui::deferred(
                    div()
                        .id("nav-suggestions-popup")
                        .absolute()
                        .top(px(46.))
                        .left_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .gap(t.spacing.xs)
                        .p(t.spacing.sm)
                        .rounded(t.radius.xl)
                        .bg(roles.surface_container_high())
                        .border_1()
                        .border_color(roles.outline_variant().alpha(0.35))
                        .shadow_lg()
                        .children(rows),
                )
                .with_priority(1),
            )
    }

    fn breadcrumbs(
        &self,
        window: &Window,
        t: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let show_full =
            self.always_show_breadcrumbs || self.focus_handle.contains_focused(window, cx);
        let segments = if show_full {
            &self.crumbs.full
        } else {
            &self.crumbs.short
        };
        let total = segments.len();
        let full_path = self.crumbs.full_path.clone();
        let (soft, strong, fg, mfg) = (
            t.colors.muted.alpha(0.75),
            t.colors.muted,
            t.colors.foreground,
            t.colors.muted_foreground,
        );
        let mut trail = div()
            .id("nav-breadcrumbs")
            .key_context("list")
            .flex_1()
            .min_w_0()
            .h(px(38.))
            .flex()
            .items_center()
            .gap(px(4.))
            .overflow_hidden();

        for (idx, segment) in segments.iter().enumerate() {
            let is_last = idx + 1 == total;
            let is_home = self.home.as_deref() == Some(segment.path.as_path());
            let (path, tip) = (segment.path.clone(), full_path.clone());
            if idx > 0 {
                trail = trail.child(
                    icon(IconName::ChevronRight, Size::XSmall, mfg.alpha(0.35)).flex_shrink_0(),
                );
            }
            let crumb = node(("nav-crumb", idx))
                .h(px(32.))
                .px(px(14.))
                .rounded_full()
                .flex()
                .items_center()
                .gap(px(7.))
                .cursor_pointer()
                .text_size(t.typography.md.size)
                .map(|el| {
                    if is_last {
                        el.flex_shrink_0()
                            .bg(t.colors.muted.alpha(0.45))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                    } else {
                        el.min_w_0().text_color(mfg)
                    }
                })
                .when(!show_full, |el| {
                    el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .hover(move |s| s.bg(soft).text_color(fg))
                .active(move |s| s.bg(strong))
                .when(is_last || is_home, |el| {
                    el.child(
                        icon(
                            IconName::Folder,
                            Size::Small,
                            if is_last { t.colors.accent } else { mfg },
                        )
                        .flex_shrink_0(),
                    )
                })
                .child(div().truncate().child(segment.label.clone()));
            trail = trail.child(crumb.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let command = if is_last {
                    NavCommand::OpenLocation
                } else {
                    NavCommand::NavigateToPath(path.clone())
                };
                this.dispatch(command, window, cx);
            })));
        }

        let space = node("nav-open-space")
            .flex_1()
            .min_w(px(if show_full { 32. } else { 0. }))
            .h_full()
            .cursor_text();
        trail.child(space.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.dispatch(NavCommand::OpenLocation, window, cx);
        })))
    }
}

impl EventEmitter<NavEvent> for NavBar {}

impl Render for NavBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::theme::semantic_tokens(cx);
        let nav = self.controller.snapshot();
        let middle = if self.controller.location().is_open() {
            self.location_bar(&t, cx)
        } else {
            self.breadcrumbs(window, &t, cx)
        };
        let root = div()
            .id("nav-bar")
            .key_context("global")
            .track_focus(&self.focus_handle)
            .w_full()
            .h(px(48.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(t.colors.foreground);
        bind!(
            root,
            cx,
            GoToParent => NavCommand::GoToParent,
            GoBack => NavCommand::GoBack,
            GoForward => NavCommand::GoForward,
            OpenLocation => NavCommand::OpenLocation,
        )
        .on_action(
            cx.listener(|this: &mut Self, a: &NavigateToPath, window, cx| {
                this.dispatch(NavCommand::NavigateToPath(a.path.clone()), window, cx)
            }),
        )
        .child(
            div()
                .id("finder-nav-controls")
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(Self::nav_button(
                    "nav-back",
                    IconName::ChevronLeft,
                    nav.can_go_back,
                    "Back",
                    NavCommand::GoBack,
                    cx,
                ))
                .child(Self::nav_button(
                    "nav-forward",
                    IconName::ChevronRight,
                    nav.can_go_forward,
                    "Forward",
                    NavCommand::GoForward,
                    cx,
                )),
        )
        .child(middle)
        .child(self.view_switcher(cx))
        .child(self.search_button(cx))
    }
}
