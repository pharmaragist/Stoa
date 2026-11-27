use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, rems,
};
use gpui_component::ActiveTheme as _;
use gpui_component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_component::input::{Enter, Escape, Input, InputState};

use super::{NavController, NavEvent};
use crate::actions::{
    CancelLocation, ConfirmLocation, GoBack, GoForward, GoToParent, NavigateToPath, OpenLocation,
};

pub struct NavBar {
    controller: NavController,
    location_input: Entity<InputState>,
    home: Option<PathBuf>,
    list_focus: Option<FocusHandle>,
}

impl NavBar {
    pub fn new(
        path: PathBuf,
        home: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let location_input = cx.new(|cx| InputState::new(window, cx).placeholder("Location"));
        Self {
            controller: NavController::new(path),
            location_input,
            home,
            list_focus: None,
        }
    }

    pub fn current(&self) -> &Path {
        self.controller.current()
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn go_to(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(event) = self.controller.go_breadcrumb(path) {
            cx.emit(event);
            cx.notify();
        }
    }

    fn dismiss_location(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.controller.cancel_location() {
            cx.emit(event);
            cx.notify();
        }
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        if let Some(handle) = &self.list_focus {
            window.focus(handle, cx);
        }
    }

    fn open_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(event) = self.controller.open_location() {
            cx.emit(event);
        }
        let text = self.controller.location().text().to_string();
        self.location_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.location_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn commit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.location_input.read(cx).value().to_string();
        self.controller.set_location_text(text);
        if let Some(event) = self.controller.commit_location(self.home.as_deref()) {
            cx.emit(event);
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    fn cancel_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        self.focus_list(window, cx);
    }

    fn go_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        if let Some(event) = self.controller.go_parent() {
            cx.emit(event);
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        if let Some(event) = self.controller.back() {
            cx.emit(event);
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        if let Some(event) = self.controller.forward() {
            cx.emit(event);
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    fn go_breadcrumb(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        if let Some(event) = self.controller.go_breadcrumb(path) {
            cx.emit(event);
            self.focus_list(window, cx);
            cx.notify();
        }
    }
}

impl EventEmitter<NavEvent> for NavBar {}

impl Render for NavBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let mut breadcrumbs = Breadcrumb::new();
        for segment in self.controller.breadcrumbs().segments {
            let path = segment.path.clone();
            let listener = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.go_breadcrumb(&path, window, cx);
            });
            breadcrumbs = breadcrumbs
                .child(BreadcrumbItem::new(SharedString::from(segment.label)).on_click(listener));
        }

        let mut root = div()
            .id("nav-bar")
            .key_context("global")
            .flex()
            .items_center()
            .gap(rems(0.25))
            .px(rems(0.5))
            .py(rems(0.25))
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .border_b(tokens.spacing.xxs)
            .border_color(tokens.colors.border)
            .on_action(cx.listener(|this: &mut Self, _: &GoToParent, window, cx| {
                this.go_parent(window, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &GoBack, window, cx| {
                this.go_back(window, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &GoForward, window, cx| {
                this.go_forward(window, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &OpenLocation, window, cx| {
                    this.open_location(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, action: &NavigateToPath, window, cx| {
                    this.go_breadcrumb(&action.path, window, cx);
                }),
            )
            .child(
                div()
                    .id("nav-breadcrumbs")
                    .key_context("list")
                    .child(breadcrumbs),
            );

        if self.controller.location().is_open() {
            root = root.child(
                div()
                    .id("nav-location")
                    .key_context("location")
                    .on_action(
                        cx.listener(|this: &mut Self, _: &ConfirmLocation, window, cx| {
                            this.commit_location(window, cx);
                        }),
                    )
                    .on_action(
                        cx.listener(|this: &mut Self, _: &CancelLocation, window, cx| {
                            this.cancel_location(window, cx);
                        }),
                    )
                    .on_action(cx.listener(|this: &mut Self, _: &Enter, window, cx| {
                        this.commit_location(window, cx);
                    }))
                    .on_action(cx.listener(|this: &mut Self, _: &Escape, window, cx| {
                        this.cancel_location(window, cx);
                    }))
                    .child(Input::new(&self.location_input)),
            );
        }

        root
    }
}
