//! Stoa's unified M3 message surfaces.
//!
//! Transient reports use tonal toasts stacked above the status bar, and
//! persistent validation or failure messages use the same tonal banner inline.
//! Every kind maps to an M3 container/on-container role pair so text stays
//! readable in both light and dark themes and follows token hot reload.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
};
use gpui_component::Icon;

use crate::theme::StoaTheme as _;

const MAX_TOASTS: usize = 4;
const TOAST_DURATION_SHORT: Duration = Duration::from_secs(4);
const TOAST_DURATION_MEDIUM: Duration = Duration::from_secs(6);
const TOAST_DURATION_LONG: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Success,
    Warning,
    Error,
}

impl MessageKind {
    /// Container and on-container roles for this message kind.
    pub fn colors(self, cx: &App) -> (Hsla, Hsla) {
        let colors = cx.stoa_theme().colors();
        match self {
            Self::Info => (colors.primary_container(), colors.on_primary_container()),
            Self::Success => (colors.tertiary_container(), colors.on_tertiary_container()),
            Self::Warning => (colors.secondary_container(), colors.on_secondary_container()),
            Self::Error => (colors.error_container(), colors.on_error_container()),
        }
    }

    fn icon(self) -> gpui_kit_assets::IconName {
        match self {
            Self::Info => gpui_kit_assets::IconName::Info,
            Self::Success => gpui_kit_assets::IconName::CircleCheck,
            Self::Warning => gpui_kit_assets::IconName::TriangleAlert,
            Self::Error => gpui_kit_assets::IconName::CircleX,
        }
    }

    fn duration(self) -> Duration {
        match self {
            Self::Info | Self::Success => TOAST_DURATION_SHORT,
            Self::Warning => TOAST_DURATION_MEDIUM,
            Self::Error => TOAST_DURATION_LONG,
        }
    }
}

/// Sanitize a display message once, when it is reported rather than rendered.
pub fn display_text(error: &impl std::fmt::Display) -> SharedString {
    let message = catch_unwind(AssertUnwindSafe(|| error.to_string()))
        .unwrap_or_else(|_| "error message unavailable".to_owned());
    sanitize(SharedString::from(message))
}

fn sanitize(message: SharedString) -> SharedString {
    if message.chars().any(char::is_control) {
        SharedString::from(
            message
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect::<String>(),
        )
    } else {
        message
    }
}

/// Inline tonal banner for persistent validation and failure messages.
pub fn banner(
    id: impl Into<ElementId>,
    kind: MessageKind,
    message: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let tokens = crate::theme::semantic_tokens(cx);
    let spacing = &tokens.spacing;
    let (container, on_container) = kind.colors(cx);
    div()
        .id(id)
        .role(Role::Alert)
        .flex()
        .items_start()
        .gap(spacing.sm)
        .w_full()
        .min_w_0()
        .rounded(tokens.radius.md)
        .bg(container)
        .text_color(on_container)
        .px(spacing.md)
        .py(spacing.sm)
        .child(
            Icon::default()
                .path(kind.icon().path())
                .w(spacing.lg)
                .h(spacing.lg)
                .flex_shrink_0()
                .text_color(on_container),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .whitespace_normal()
                .text_size(tokens.typography.md.size)
                .line_height(tokens.typography.md.line_height)
                .child(message.into()),
        )
}

struct Toast {
    id: u64,
    kind: MessageKind,
    message: SharedString,
}

/// Owns the bounded stack of transient tonal toasts for the window.
pub struct ToastCenter {
    toasts: VecDeque<Toast>,
    next_id: u64,
}

impl ToastCenter {
    pub fn new() -> Self {
        Self {
            toasts: VecDeque::new(),
            next_id: 1,
        }
    }

    pub fn push(
        &mut self,
        kind: MessageKind,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let message = sanitize(message.into());
        if message.is_empty() {
            return;
        }
        if self
            .toasts
            .iter()
            .any(|toast| toast.kind == kind && toast.message == message)
        {
            return;
        }
        while self.toasts.len() >= MAX_TOASTS {
            self.toasts.pop_front();
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.toasts.push_back(Toast { id, kind, message });
        let duration = kind.duration();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| this.dismiss(id, cx));
        })
        .detach();
        cx.notify();
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.id != id);
        if self.toasts.len() != before {
            cx.notify();
        }
    }
}

impl Render for ToastCenter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let mut layer = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(spacing.xxl)
            .flex()
            .flex_col()
            .items_center()
            .gap(spacing.sm)
            .px(spacing.lg);
        for toast in &self.toasts {
            let (container, on_container) = toast.kind.colors(cx);
            let id = toast.id;
            layer = layer.child(
                div()
                    .id(("stoa-toast", id))
                    .role(Role::Alert)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_start()
                    .gap(spacing.sm)
                    .w_full()
                    .max_w(spacing.xxl * 16.0)
                    .rounded(tokens.radius.lg)
                    .bg(container)
                    .text_color(on_container)
                    .px(spacing.lg)
                    .py(spacing.md)
                    .child(
                        Icon::default()
                            .path(toast.kind.icon().path())
                            .w(spacing.lg)
                            .h(spacing.lg)
                            .flex_shrink_0()
                            .text_color(on_container),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .text_size(tokens.typography.md.size)
                            .line_height(tokens.typography.md.line_height)
                            .child(toast.message.clone()),
                    )
                    .child(
                        div()
                            .id(("stoa-toast-close", id))
                            .role(Role::Button)
                            .aria_label("Dismiss")
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(spacing.xl)
                            .rounded(tokens.radius.full)
                            .cursor_pointer()
                            .hover(move |style| style.bg(on_container.alpha(0.10)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.dismiss(id, cx);
                            }))
                            .child(
                                Icon::default()
                                    .path(gpui_kit_assets::IconName::Close.path())
                                    .w(spacing.md)
                                    .h(spacing.md)
                                    .text_color(on_container),
                            ),
                    ),
            );
        }
        layer
    }
}
