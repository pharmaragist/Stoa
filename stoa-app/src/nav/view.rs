use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, App, AppContext as _, ClickEvent, Context, Div, ElementId,
    Entity, EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
    transparent_black,
};
use gpui_component::input::{
    Enter, Escape, IndentInline, Input, InputEvent, InputState, OutdentInline,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, IconName, SemanticThemeTokens, Sizable as _, Size};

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

fn spring(t: f32) -> f32 {
    let (w, z) = (14.0_f32, 0.72_f32);
    let wd = w * (1.0 - z * z).sqrt();
    1.0 - (-z * w * t).exp() * ((wd * t).cos() + z * w / wd * (wd * t).sin())
}

fn icon(name: IconName, size: Size, color: Hsla) -> Icon {
    Icon::new(name).with_size(size).text_color(color)
}

fn node(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn pill(id: impl Into<ElementId>, hover: bool, t: &SemanticThemeTokens) -> Stateful<Div> {
    let (soft, strong) = (t.colors.muted.alpha(0.65), t.colors.muted.alpha(0.95));
    node(id)
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(hover, move |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(soft))
                .active(move |s| s.bg(strong))
        })
}

fn circle(
    id: impl Into<ElementId>,
    hover: bool,
    size: f32,
    t: &SemanticThemeTokens,
) -> Stateful<Div> {
    pill(id, hover, t).size(px(size)).flex_shrink_0()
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
    suggest_task: Option<Task<()>>,
    home: Option<PathBuf>,
    list_focus: Option<FocusHandle>,
    focus_handle: FocusHandle,
    cycle: Option<Cycle>,
    always_show_breadcrumbs: bool,
    search_active: bool,
    view_mode: ViewMode,
    view_mode_anim_gen: usize,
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
                InputEvent::Change { .. } => this.refresh_suggestions(cx),
                _ => {}
            },
        );
        Self {
            controller: NavController::new(path),
            location_input,
            suggestions: Vec::new(),
            suggest_task: None,
            home,
            list_focus: None,
            focus_handle: cx.focus_handle(),
            cycle: None,
            always_show_breadcrumbs,
            search_active: false,
            view_mode: ViewMode::default(),
            view_mode_anim_gen: 0,
            _blur_subscription,
        }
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

    pub fn can_go_parent(&self) -> bool {
        self.controller.can_go_parent()
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn go_to(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<NavEvent> {
        let event = guarded(None, || self.controller.go_breadcrumb(path));
        if let Some(ref e) = event {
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
        match command {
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
        }
    }

    fn dispatch(&mut self, command: NavCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(event) = self.apply(command, window, cx) {
            cx.emit(event);
        }
    }

    fn switch_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) -> bool {
        let changed = set(&mut self.view_mode, mode);
        if changed {
            self.view_mode_anim_gen = self.view_mode_anim_gen.wrapping_add(1);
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
        self.suggest_task = None;
    }

    fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        let query = self.location_input.read(cx).value().to_string();
        if query.trim().is_empty() {
            self.clear_suggestions();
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
                cx.notify();
            });
        }));
    }

    fn dismiss_location(&mut self, cx: &mut Context<Self>) {
        self.cycle = None;
        self.clear_suggestions();
        if let Some(event) = guarded(None, || self.controller.cancel_location()) {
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
        cx.stop_propagation();
        cx.notify();
    }

    fn tap(
        el: Stateful<Div>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        el.on_click(
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                f(this, window, cx)
            }),
        )
    }

    fn nav_button(
        id: &'static str,
        name: IconName,
        enabled: bool,
        command: NavCommand,
        t: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let color = if enabled {
            t.colors.foreground.alpha(0.88)
        } else {
            t.colors.muted_foreground.alpha(0.28)
        };
        circle(id, enabled, 38., t)
            .when(enabled, |el| {
                Self::tap(el, cx, move |this, window, cx| {
                    this.dispatch(command.clone(), window, cx)
                })
            })
            .child(icon(name, Size::Medium, color))
    }

    fn search_button(&self, t: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.search_active;
        let color = if active {
            t.colors.accent
        } else {
            t.colors.foreground.alpha(0.88)
        };
        let el = circle("nav-search", true, 38., t)
            .when(active, |el| el.bg(t.colors.accent.alpha(0.16)))
            .child(icon(IconName::Search, Size::Medium, color));
        Self::tap(el, cx, |_, _, cx| cx.emit(NavEvent::ToggleSearch))
    }

    fn view_switcher(&self, t: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let to = if self.view_mode == ViewMode::Grid {
            34.
        } else {
            0.
        };
        let from = 34. - to;
        let anim = ElementId::Name(SharedString::from(format!(
            "nav-view-pill-{}",
            self.view_mode_anim_gen
        )));
        let highlight = div()
            .absolute()
            .top(px(3.))
            .left(px(3.))
            .w(px(32.))
            .h(px(30.))
            .rounded_full()
            .bg(t.colors.accent)
            .with_animation(
                anim,
                Animation::new(Duration::from_millis(320)).with_easing(spring),
                move |el, delta| el.ml(px(from + (to - from) * delta)),
            );
        let segments = [
            ("nav-view-list", ViewMode::List, IconName::Menu, "List View"),
            (
                "nav-view-grid",
                ViewMode::Grid,
                IconName::LayoutDashboard,
                "Grid View",
            ),
        ];
        div()
            .id("nav-view-mode")
            .relative()
            .h(px(36.))
            .p(px(3.))
            .rounded_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .bg(t.colors.muted.alpha(0.45))
            .child(highlight)
            .children(segments.map(|(id, mode, name, tip)| {
                let selected = self.view_mode == mode;
                let color = if selected {
                    t.colors.background
                } else {
                    t.colors.muted_foreground
                };
                let hover = t.colors.foreground;
                let el = circle(id, false, 32., t)
                    .h(px(30.))
                    .relative()
                    .cursor_pointer()
                    .when(!selected, move |el| el.hover(move |s| s.text_color(hover)))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .child(icon(name, Size::Small, color));
                Self::tap(el, cx, move |this, _, cx| {
                    if this.switch_mode(mode, cx) {
                        cx.emit(NavEvent::SetViewMode(mode));
                    }
                })
            }))
    }

    fn location_bar(&self, t: &SemanticThemeTokens, cx: &mut Context<Self>) -> Stateful<Div> {
        let typed = self.location_input.read(cx).value().to_string();
        let ghost = self.ghost_suffix(&typed);
        let muted = t.colors.muted_foreground;
        let ghost_layer = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(13.))
            .when_some(ghost, |el, suffix| {
                el.child(div().text_color(transparent_black()).child(typed))
                    .child(div().text_color(muted.alpha(0.5)).child(suffix))
            });
        let (close_soft, close_strong, close_fg) = (
            t.colors.muted.alpha(0.8),
            t.colors.muted,
            t.colors.foreground,
        );
        let close = Self::tap(
            circle("nav-location-close", false, 26., t)
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(close_soft).text_color(close_fg))
                .active(move |s| s.bg(close_strong))
                .child(Icon::new(IconName::Close).with_size(Size::XSmall)),
            cx,
            |this, window, cx| this.dispatch(NavCommand::CancelLocation, window, cx),
        );
        let bar = node("nav-location")
            .key_context("location")
            .flex_1()
            .min_w_0()
            .h(px(38.))
            .pl(px(12.))
            .pr(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(t.colors.muted.alpha(0.45))
            .border_2()
            .border_color(t.colors.accent);
        bind!(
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
        .child(icon(IconName::Folder, Size::Medium, t.colors.accent).flex_shrink_0())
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
        .child(close)
    }

    fn breadcrumbs(
        &self,
        window: &Window,
        t: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let show_full =
            self.always_show_breadcrumbs || self.focus_handle.contains_focused(window, cx);
        let mut segments =
            BreadcrumbPath::parse_with_home(self.controller.current(), self.home.as_deref())
                .segments;
        if !show_full && segments.len() > 1 {
            segments.drain(..segments.len() - 1);
        }
        let total = segments.len();
        let full_path = SharedString::from(self.controller.current().display().to_string());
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

        for (idx, segment) in segments.into_iter().enumerate() {
            let is_last = idx + 1 == total;
            let is_home = self.home.as_deref() == Some(segment.path.as_path());
            let (path, tip) = (segment.path, full_path.clone());
            if idx > 0 {
                trail = trail.child(
                    icon(IconName::ChevronRight, Size::XSmall, mfg.alpha(0.35)).flex_shrink_0(),
                );
            }
            let crumb = node(ElementId::Name(SharedString::from(format!("crumb-{idx}"))))
                .h(px(32.))
                .px(px(14.))
                .rounded_full()
                .flex()
                .items_center()
                .gap(px(7.))
                .cursor_pointer()
                .text_size(px(13.))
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
                .child(div().truncate().child(SharedString::from(segment.label)));
            trail = trail.child(Self::tap(crumb, cx, move |this, window, cx| {
                let command = if is_last {
                    NavCommand::OpenLocation
                } else {
                    NavCommand::NavigateToPath(path.clone())
                };
                this.dispatch(command, window, cx)
            }));
        }

        let space = node("nav-open-space")
            .flex_1()
            .min_w(px(if show_full { 32. } else { 0. }))
            .h_full()
            .cursor_text();
        trail.child(Self::tap(space, cx, |this, window, cx| {
            this.dispatch(NavCommand::OpenLocation, window, cx)
        }))
    }
}

impl EventEmitter<NavEvent> for NavBar {}

impl Render for NavBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().semantic_tokens();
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
                    NavCommand::GoBack,
                    &t,
                    cx,
                ))
                .child(Self::nav_button(
                    "nav-forward",
                    IconName::ChevronRight,
                    nav.can_go_forward,
                    NavCommand::GoForward,
                    &t,
                    cx,
                )),
        )
        .child(middle)
        .child(self.view_switcher(&t, cx))
        .child(self.search_button(&t, cx))
    }
}
