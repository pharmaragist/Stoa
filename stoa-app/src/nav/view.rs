use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Sizable as _, Size, StyleSized as _};

use super::state::NavCommand;
use super::{NavController, NavEvent, NavSnapshot};
use crate::actions::{
    CancelLocation, ConfirmLocation, GoBack, GoForward, GoToParent, NavigateToPath, OpenLocation,
};

fn guarded<R>(fallback: R, action: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(action)).unwrap_or(fallback)
}

pub struct NavBar {
    controller: NavController,
    location_input: Entity<InputState>,
    home: Option<PathBuf>,
    list_focus: Option<FocusHandle>,
    _blur_subscription: Subscription,
}

impl NavBar {
    pub fn new(
        path: PathBuf,
        home: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let location_input = cx.new(|cx| InputState::new(window, cx).placeholder("Location"));
        let blur_subscription = cx.subscribe(
            &location_input,
            |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur) {
                    this.dismiss_location(cx);
                }
            },
        );
        Self {
            controller: NavController::new(path),
            location_input,
            home,
            list_focus: None,
            _blur_subscription: blur_subscription,
        }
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

    pub fn apply(
        &mut self,
        command: NavCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NavEvent> {
        match command {
            NavCommand::GoToParent => self.go_parent(window, cx),
            NavCommand::GoBack => self.go_back(window, cx),
            NavCommand::GoForward => self.go_forward(window, cx),
            NavCommand::OpenLocation => self.open_location(window, cx),
            NavCommand::ConfirmLocation => self.commit_location(window, cx),
            NavCommand::CancelLocation => {
                self.cancel_location(window, cx);
                None
            }
            NavCommand::NavigateToPath(path) => self.go_breadcrumb(&path, window, cx),
        }
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn go_to(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<NavEvent> {
        let event = guarded(Option::<NavEvent>::None, || {
            self.controller.go_breadcrumb(path)
        });
        Self::emit_event(event.clone(), cx);
        if event.is_some() {
            cx.notify();
        }
        event
    }

    fn emit_event(event: Option<NavEvent>, cx: &mut Context<Self>) {
        if let Some(event) = event {
            cx.emit(event);
        }
    }

    fn dismiss_location(&mut self, cx: &mut Context<Self>) {
        let event = guarded(Option::<NavEvent>::None, || {
            self.controller.cancel_location()
        });
        if event.is_some() {
            Self::emit_event(event, cx);
            cx.notify();
        }
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        if let Some(handle) = &self.list_focus {
            guarded((), || window.focus(handle, cx));
        }
    }

    fn open_location(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        let event = guarded(Option::<NavEvent>::None, || self.controller.open_location());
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
        let text = guarded(Option::<String>::None, || {
            Some(self.location_input.read(cx).value().to_string())
        });
        let text = text?;
        self.controller.set_location_text(text);
        let event = guarded(Option::<NavEvent>::None, || {
            self.controller.commit_location(self.home.as_deref())
        });
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn cancel_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_location(cx);
        self.focus_list(window, cx);
    }

    fn go_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        self.dismiss_location(cx);
        let event = guarded(Option::<NavEvent>::None, || self.controller.go_parent());
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        self.dismiss_location(cx);
        let event = guarded(Option::<NavEvent>::None, || self.controller.back());
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NavEvent> {
        self.dismiss_location(cx);
        let event = guarded(Option::<NavEvent>::None, || self.controller.forward());
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }

    fn go_breadcrumb(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NavEvent> {
        self.dismiss_location(cx);
        let event = guarded(Option::<NavEvent>::None, || {
            self.controller.go_breadcrumb(path)
        });
        if event.is_some() {
            self.focus_list(window, cx);
            cx.notify();
        }
        event
    }
}

impl EventEmitter<NavEvent> for NavBar {}

impl Render for NavBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();

        let mut root = div()
            .id("nav-bar")
            .key_context("global")
            .w_full()
            .min_h(px(40.))
            .flex()
            .items_center()
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.md.size)
            .on_action(cx.listener(|this: &mut Self, _: &GoToParent, window, cx| {
                let event = this.apply(NavCommand::GoToParent, window, cx);
                Self::emit_event(event, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &GoBack, window, cx| {
                let event = this.apply(NavCommand::GoBack, window, cx);
                Self::emit_event(event, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &GoForward, window, cx| {
                let event = this.apply(NavCommand::GoForward, window, cx);
                Self::emit_event(event, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &OpenLocation, window, cx| {
                    let event = this.apply(NavCommand::OpenLocation, window, cx);
                    Self::emit_event(event, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, action: &NavigateToPath, window, cx| {
                    let event =
                        this.apply(NavCommand::NavigateToPath(action.path.clone()), window, cx);
                    Self::emit_event(event, cx);
                }),
            );

        if self.controller.location().is_open() {
            root = root.child(
                div()
                    .id("nav-location")
                    .key_context("location")
                    .flex_1()
                    .h(px(40.))
                    .px(tokens.spacing.sm)
                    .flex()
                    .items_center()
                    .border_b_2()
                    .border_color(tokens.colors.accent)
                    .on_action(
                        cx.listener(|this: &mut Self, _: &ConfirmLocation, window, cx| {
                            let event = this.apply(NavCommand::ConfirmLocation, window, cx);
                            Self::emit_event(event, cx);
                        }),
                    )
                    .on_action(
                        cx.listener(|this: &mut Self, _: &CancelLocation, window, cx| {
                            let event = this.apply(NavCommand::CancelLocation, window, cx);
                            Self::emit_event(event, cx);
                        }),
                    )
                    .on_action(cx.listener(|this: &mut Self, _: &Enter, window, cx| {
                        let event = this.apply(NavCommand::ConfirmLocation, window, cx);
                        Self::emit_event(event, cx);
                    }))
                    .on_action(cx.listener(|this: &mut Self, _: &Escape, window, cx| {
                        let event = this.apply(NavCommand::CancelLocation, window, cx);
                        Self::emit_event(event, cx);
                    }))
                    .child(
                        Input::new(&self.location_input)
                            .appearance(false)
                            .focus_bordered(false)
                            .with_size(Size::Large)
                            .w_full(),
                    ),
            );
        } else {
            let mut breadcrumbs = Breadcrumb::new().list_size(Size::Large);
            for segment in self.controller.breadcrumbs().segments {
                breadcrumbs =
                    breadcrumbs.child(BreadcrumbItem::new(SharedString::from(segment.label)));
            }

            root = root.child(
                div()
                    .id("nav-breadcrumbs")
                    .key_context("list")
                    .flex_1()
                    .h(px(40.))
                    .px(tokens.spacing.sm)
                    .flex()
                    .items_center()
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                        let event = this.apply(NavCommand::OpenLocation, window, cx);
                        Self::emit_event(event, cx);
                    }))
                    .child(breadcrumbs),
            );
        }

        root
    }
}
