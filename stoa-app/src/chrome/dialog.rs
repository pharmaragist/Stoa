//! Stoa's M3 Express dialog shell.
//!
//! Every modal is built on `gpui-component`'s dialog layer, but the framework
//! defaults (6 px corners, window background, 16 px control radius) are the
//! shadcn-ish baseline rather than the Material language the rest of Stoa
//! speaks. These three helpers are the one place that translates the shared
//! tokens into the dialog surface, title and action buttons, so a dialog never
//! has to restate them.

use gpui::{App, Div, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::ActiveTheme as _;
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::dialog::{Dialog, DialogEntrance};

use crate::theme::StoaTheme as _;

/// Paint the framework dialog with Stoa's elevated M3 surface.
pub fn surface(dialog: Dialog, cx: &App) -> Dialog {
    let tokens = cx.theme().semantic_tokens();
    dialog
        .centered()
        // Dialogs appear at their final position: no slide, fade or scale.
        .entrance(DialogEntrance::None)
        .w(px(520.))
        .bg(cx.stoa_theme().colors().surface_container_high())
        .border_0()
        .rounded(tokens.radius.xl)
        .p(tokens.spacing.xl)
        .text_size(tokens.typography.md.size)
        .text_color(tokens.colors.foreground)
}

/// A dialog headline. The framework's title wrapper supplies the weight; this
/// element supplies the M3 title-large size and colour.
pub fn title(text: impl Into<SharedString>, cx: &App) -> Div {
    let tokens = cx.theme().semantic_tokens();
    div()
        .text_size(tokens.typography.xl.size)
        .line_height(tokens.typography.xl.line_height)
        .text_color(tokens.colors.foreground)
        .child(text.into())
}

fn action_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let tokens = cx.theme().semantic_tokens();
    Button::new(id)
        .label(label)
        .h(tokens.spacing.xxl * 1.25)
        .px(tokens.spacing.xl)
        .rounded(tokens.radius.full)
        .text_size(tokens.typography.md.size)
}

/// Filled primary action, the dialog's single affirmative choice.
pub fn filled(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    action_button(id, label, cx).with_variant(ButtonVariant::Primary)
}

/// Filled error action for destructive confirmation.
pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    action_button(id, label, cx).with_variant(ButtonVariant::Danger)
}

/// Tonal action for the currently selected option in a choice group.
pub fn tonal(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    action_button(id, label, cx).with_variant(ButtonVariant::Secondary)
}

/// Text action: dismissive choices and secondary actions.
pub fn text(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    action_button(id, label, cx).with_variant(ButtonVariant::Text)
}

/// Choice button: tonal when it is the active option, text otherwise.
pub fn choice(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    if selected {
        tonal(id, label, cx)
    } else {
        text(id, label, cx)
    }
}

/// Muted, full-width panel for a path or small list of paths. Long paths wrap
/// inside the dialog width instead of pushing the surface past the viewport.
pub fn path_box(text: impl Into<SharedString>, cx: &App) -> Div {
    let tokens = cx.theme().semantic_tokens();
    div()
        .w_full()
        .min_w_0()
        .rounded(tokens.radius.md)
        .bg(tokens.colors.muted)
        .px(tokens.spacing.md)
        .py(tokens.spacing.sm)
        .text_size(tokens.typography.sm.size)
        .text_color(tokens.colors.muted_foreground)
        .whitespace_normal()
        .child(text.into())
}

/// Inline error banner for form validation and operation failures.
pub fn error_alert(
    id: impl Into<gpui::ElementId>,
    message: impl Into<gpui_component::text::Text>,
) -> gpui_component::alert::Alert {
    gpui_component::alert::Alert::error(id, message)
}
