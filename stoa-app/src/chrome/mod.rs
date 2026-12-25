use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Context, FontWeight, IntoElement, WeakEntity, Window, div};
use gpui_component::{Icon, SemanticThemeTokens};

/// Runs `f` on `target` inside `window` on the next app turn, ignoring stale
/// window or entity handles.
pub fn defer_with_window<T: 'static>(
    cx: &mut App,
    window: AnyWindowHandle,
    target: WeakEntity<T>,
    f: impl FnOnce(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            let _ = target.update(cx, |target, cx| f(target, window, cx));
        });
    });
}

mod context_menu;
mod dialog;
mod message;
mod sidebar_nav;
mod status;

pub use context_menu::{
    ChromeAction, ContextMenuBindings, KeymapShortcutProvider, MenuEntry, MenuTarget,
    ShortcutProvider, menu_entries_for, with_dynamic_context_menu,
    with_target_context_menu,
};
pub use dialog::{
    choice, danger, filled, path_box as dialog_path_box, surface as dialog_surface,
    text as dialog_text, title as dialog_title,
};
pub use message::{MessageKind, ToastCenter, banner, display_text};
pub use sidebar_nav::{
    PILL_EXIT_DURATION, PILL_SPRING_DURATION, SidebarNavItem, SidebarPillState,
    render_panel_header, render_panel_search_field, render_pill_tabs, render_section_heading,
    render_sidebar_nav, render_usage_bar, spring_ease,
};
pub use status::{FreeSpaceProvider, StatusView, SystemFreeSpace};

/// Centered empty-state page shared by the right-sidebar panels: a large
/// symbolic icon without a background above a title and description.
pub fn placeholder(
    tokens: &SemanticThemeTokens,
    icon: gpui_kit_assets::IconName,
    title: &'static str,
    description: &'static str,
) -> impl IntoElement {
    let spacing = &tokens.spacing;
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(spacing.sm)
        .px(spacing.lg)
        .pb(spacing.xl)
        .child(
            Icon::default()
                .path(icon.path())
                .w(spacing.xxl * 2.0)
                .h(spacing.xxl * 2.0)
                .text_color(tokens.colors.muted_foreground),
        )
        .child(
            div()
                .text_size(tokens.typography.lg.size)
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.colors.foreground)
                .child(title),
        )
        .child(
            div()
                .text_center()
                .text_size(tokens.typography.sm.size)
                .text_color(tokens.colors.muted_foreground)
                .child(description),
        )
}
