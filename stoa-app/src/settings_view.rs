//! Embedded Material 3 settings panel rendered inside the preview sidebar.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use gpui_base::{Popover as BasePopover, Switch as BaseSwitch, spring};
use gpui_component::ActiveTheme as _;
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use gpui_kit_assets::IconName as AssetIcon;

use crate::chrome::{
    SidebarPillState, placeholder, render_panel_header, render_panel_search_field, render_pill_tabs,
};
use crate::list::ViewMode;
use crate::settings::{
    DEFAULT_GRID_ICON_SCALE, DEFAULT_LIST_ICON_SCALE, DEFAULT_PREVIEW_WIDTH_STEPS,
    DEFAULT_SIDEBAR_WIDTH_STEPS, PREVIEW_WIDTH_STEP, PreviewMode, SCALE_STEP, SIDEBAR_WIDTH_STEP,
    SettingsSnapshot, SettingsStore,
};
use crate::theme::ColorRoles;

const MAX_FONT_SIZE: f32 = 28.0;
const MIN_FONT_SIZE: f32 = 9.0;

const SETTINGS_TAB_LABELS: &[&str] = &["General", "Appearance", "Preview"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SettingsCategory {
    #[default]
    General,
    Appearance,
    Preview,
}

impl SettingsCategory {
    const ALL: [Self; 3] = [Self::General, Self::Appearance, Self::Preview];
}

#[derive(Clone, Copy)]
enum Stepper {
    ListScale,
    GridScale,
    FontSize,
    Sidebar,
    Preview,
}

/// Returns `(top_radius, bottom_radius)` for an item at `index` inside a
/// grouped M3 Expressive card stack of length `count`.
pub(crate) fn m3_group_radii(index: usize, count: usize) -> (Pixels, Pixels) {
    let outer = px(16.);
    let inner = px(4.);
    let top = if index == 0 { outer } else { inner };
    let bottom = if index + 1 == count { outer } else { inner };
    (top, bottom)
}

struct SettingCard {
    icon: AssetIcon,
    accent: bool,
    title: &'static str,
    detail: &'static str,
    control: AnyElement,
}

fn format_scale(value: f32) -> SharedString {
    SharedString::from(format!("{value:.2}x"))
}

fn width_label(steps: f32) -> SharedString {
    SharedString::from(format!("{:.0} px", steps * 32.0))
}

fn font_size_label(size: f32) -> SharedString {
    SharedString::from(format!("{size:.0} px"))
}

fn view_mode_index(mode: ViewMode) -> usize {
    match mode {
        ViewMode::List => 0,
        ViewMode::Grid => 1,
    }
}

fn preview_mode_index(mode: PreviewMode) -> usize {
    PreviewMode::ALL
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or(1)
}

fn matches_query(query: &str, section: &str, title: &str, detail: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    section.to_lowercase().contains(query)
        || title.to_lowercase().contains(query)
        || detail.to_lowercase().contains(query)
}

pub struct SettingsView {
    settings: SettingsStore,
    category: SettingsCategory,
    tab_pill: SidebarPillState,
    search_input: Entity<InputState>,
    query: SharedString,
    icon_themes: Vec<SharedString>,
    font_size: f32,
    font_size_label: SharedString,
    list_scale_label: SharedString,
    grid_scale_label: SharedString,
    sidebar_label: SharedString,
    preview_label: SharedString,
    on_change: Rc<dyn Fn(SettingsSnapshot, &mut App)>,
    on_close: Rc<dyn Fn(&mut App)>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsView {
    pub fn new(
        settings: SettingsStore,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_change: impl Fn(SettingsSnapshot, &mut App) + 'static,
        on_close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let snapshot = settings.snapshot();
        let focus_handle = cx.focus_handle();
        let mut subs = Vec::new();

        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SharedString::new_static("Search settings…"))
        });
        subs.push(cx.subscribe(
            &search_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let next = input.read(cx).value();
                    if next != this.query {
                        this.query = next;
                        cx.notify();
                    }
                }
            },
        ));

        let icon_themes: Vec<SharedString> = crate::system_icons::installed_icon_themes()
            .into_iter()
            .map(SharedString::from)
            .collect();

        let font_size = crate::theme::semantic_tokens(cx)
            .typography
            .md
            .size
            .as_f32()
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);

        Self {
            settings,
            category: SettingsCategory::General,
            tab_pill: SidebarPillState::new(0),
            search_input,
            query: SharedString::new_static(""),
            icon_themes,
            font_size,
            font_size_label: font_size_label(font_size),
            list_scale_label: format_scale(snapshot.list_icon_size_scale),
            grid_scale_label: format_scale(snapshot.grid_icon_size_scale),
            sidebar_label: width_label(snapshot.sidebar_width),
            preview_label: width_label(snapshot.preview_width),
            on_change: Rc::new(on_change),
            on_close: Rc::new(on_close),
            focus_handle,
            _subs: subs,
        }
    }

    pub fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn sync_external(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.settings.snapshot();
        self.refresh_labels(snapshot);
        cx.notify();
    }

    fn refresh_labels(&mut self, snapshot: SettingsSnapshot) {
        self.list_scale_label = format_scale(snapshot.list_icon_size_scale);
        self.grid_scale_label = format_scale(snapshot.grid_icon_size_scale);
        self.sidebar_label = width_label(snapshot.sidebar_width);
        self.preview_label = width_label(snapshot.preview_width);
    }

    fn mutate(
        &mut self,
        debounced: bool,
        apply: impl FnOnce(&mut SettingsSnapshot),
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.snapshot();
        let mut next = before;
        apply(&mut next);
        self.settings.update(next);
        let after = self.settings.snapshot();
        if after == before {
            return;
        }
        if debounced {
            self.settings.queue_write_debounced(cx.background_executor());
        } else {
            self.settings.queue_write(cx.background_executor());
        }
        self.refresh_labels(after);
        (self.on_change)(after, cx);
        cx.notify();
    }

    fn step_list_scale(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.mutate(
            true,
            |next| next.list_icon_size_scale += SCALE_STEP * direction as f32,
            cx,
        );
    }

    fn step_grid_scale(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.mutate(
            true,
            |next| next.grid_icon_size_scale += SCALE_STEP * direction as f32,
            cx,
        );
    }

    fn step_sidebar_width(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.mutate(
            true,
            |next| next.sidebar_width += SIDEBAR_WIDTH_STEP * direction as f32,
            cx,
        );
    }

    fn step_preview_width(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.mutate(
            true,
            |next| next.preview_width += PREVIEW_WIDTH_STEP * direction as f32,
            cx,
        );
    }

    fn step_font_size(&mut self, direction: i8, cx: &mut Context<Self>) {
        let next = (self.font_size + direction as f32).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (next - self.font_size).abs() < f32::EPSILON {
            return;
        }
        self.font_size = next;
        self.font_size_label = font_size_label(next);
        crate::theme::apply_font_size(cx, next);
        cx.notify();
    }

    fn reset_appearance_defaults(&mut self, cx: &mut Context<Self>) {
        self.mutate(
            false,
            |next| {
                next.list_icon_size_scale = DEFAULT_LIST_ICON_SCALE;
                next.grid_icon_size_scale = DEFAULT_GRID_ICON_SCALE;
                next.sidebar_width = DEFAULT_SIDEBAR_WIDTH_STEPS;
                next.preview_width = DEFAULT_PREVIEW_WIDTH_STEPS;
            },
            cx,
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.on_close)(cx);
    }

    fn render_section_pill(
        icon: AssetIcon,
        title: &'static str,
        roles: &ColorRoles,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        let bg = roles.primary_container();
        let fg = roles.on_primary_container();
        div()
            .pt(tokens.spacing.sm)
            .pb(tokens.spacing.xxs)
            .flex()
            .items_center()
            .child(
                div()
                    .px(tokens.spacing.md)
                    .py(tokens.spacing.sm)
                    .rounded_full()
                    .bg(bg)
                    .flex()
                    .items_center()
                    .gap(tokens.spacing.xs)
                    .text_size(tokens.typography.sm.size)
                    .line_height(tokens.typography.sm.line_height)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(
                        Icon::empty()
                            .path(icon.path())
                            .w(px(14.))
                            .h(px(14.))
                            .text_color(fg),
                    )
                    .child(title),
            )
            .into_any_element()
    }

    fn render_card(
        card: SettingCard,
        top_radius: Pixels,
        bottom_radius: Pixels,
        roles: &ColorRoles,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        let card_bg = roles.surface_container_high();
        let card_hover = roles.surface_container_highest();
        let badge_bg = if card.accent {
            roles.primary()
        } else {
            roles.on_surface().alpha(0.08)
        };
        let badge_fg = if card.accent {
            roles.on_primary()
        } else {
            roles.on_surface_variant()
        };

        div()
            .w_full()
            .min_w_0()
            .px(tokens.spacing.md)
            .py(px(18.))
            .rounded_t(top_radius)
            .rounded_b(bottom_radius)
            .bg(card_bg)
            .hover(move |s| s.bg(card_hover))
            .flex()
            .items_center()
            .gap(tokens.spacing.md)
            .child(
                div()
                    .w(px(38.))
                    .h(px(38.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(badge_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::empty()
                            .path(card.icon.path())
                            .w(px(18.))
                            .h(px(18.))
                            .text_color(badge_fg),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .truncate()
                            .text_size(tokens.typography.md.size)
                            .line_height(tokens.typography.md.line_height)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(roles.on_surface())
                            .child(card.title),
                    )
                    .when(!card.detail.is_empty(), |col| {
                        col.child(
                            div()
                                .truncate()
                                .text_size(tokens.typography.sm.size)
                                .line_height(tokens.typography.sm.line_height)
                                .text_color(roles.on_surface_variant())
                                .child(card.detail),
                        )
                    }),
            )
            .child(div().flex_shrink_0().child(card.control))
            .into_any_element()
    }

    /// Material 3 Expressive switch (52×32 track, 2px outline when off, solid primary
    /// when on, spring-animated morphing thumb 16↔24 with Check icon) backed by
    /// `gpui_base::Switch` for keyboard focus and accessibility.
    fn render_m3_switch(
        id: &'static str,
        label: &'static str,
        checked: bool,
        weak: WeakEntity<Self>,
        roles: &ColorRoles,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut SettingsSnapshot, bool) + 'static,
    ) -> AnyElement {
        let primary = roles.primary();
        let on_primary = roles.on_primary();
        let outline = roles.outline();
        let spring_policy = cx.theme().motion_tokens().spring_move;

        let thumb_size = spring(
            (id, "m3-thumb-size"),
            if checked { 24.0_f32 } else { 16.0_f32 },
            spring_policy,
            window,
            cx,
        );
        // Inner width inside the 2px border is 48px.
        // OFF (16px thumb): center at outer x=16 → inner left=6.
        // ON  (24px thumb): center at outer x=36 → inner left=22.
        let thumb_x = spring(
            (id, "m3-thumb-x"),
            if checked { 22.0_f32 } else { 6.0_f32 },
            spring_policy,
            window,
            cx,
        );
        let check_opacity = spring(
            (id, "m3-check-opacity"),
            if checked { 1.0_f32 } else { 0.0_f32 },
            spring_policy,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let track_bg = if checked {
            primary
        } else {
            gpui::transparent_black()
        };
        let track_border = if checked {
            primary
        } else {
            outline.alpha(0.65)
        };
        let thumb_bg = if checked {
            on_primary
        } else {
            outline.alpha(0.85)
        };

        BaseSwitch::new(id)
            .checked(checked)
            .accessibility_label(label)
            .on_change(move |next_checked, _, _, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.mutate(false, |next| apply(next, next_checked), cx);
                    });
                }
            })
            .relative()
            .w(px(52.))
            .h(px(32.))
            .flex_shrink_0()
            .rounded(px(16.))
            .bg(track_bg)
            .border_2()
            .border_color(track_border)
            .cursor_pointer()
            .flex()
            .items_center()
            .hover(move |s| s.opacity(0.92))
            .child(
                div()
                    .relative()
                    .left(px(thumb_x))
                    .w(px(thumb_size))
                    .h(px(thumb_size))
                    .rounded_full()
                    .bg(thumb_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(check_opacity > 0.02, |thumb| {
                        thumb.child(
                            Icon::empty()
                                .path(AssetIcon::Check.path())
                                .w(px(14.))
                                .h(px(14.))
                                .text_color(primary)
                                .opacity(check_opacity),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Material 3 Expressive exposed dropdown / combobox built on `gpui_base::Popover`
    /// (since `gpui-component` ships shadcn-style dropdown popups, not M3 Expressive ones):
    /// - Trigger morphs from pill (19px) to rounded (12px) and shifts to `primary_container` when open
    /// - Elevated tonal menu surface (`surface_container_highest`, 16px radius, no harsh hairline)
    /// - Selected item renders as a `primary_container` rounded pill with trailing `Check` icon
    #[allow(clippy::too_many_arguments)]
    fn render_m3_combobox(
        id: &'static str,
        items: Vec<SharedString>,
        selected: Option<usize>,
        placeholder: &'static str,
        width: Pixels,
        roles: &ColorRoles,
        tokens: &gpui_component::SemanticThemeTokens,
        on_select: impl Fn(usize, &mut App) + 'static,
    ) -> AnyElement {
        let on_select = Rc::new(on_select);
        let closed_bg = roles.on_surface().alpha(0.08);
        let open_bg = roles.primary_container();
        let closed_fg = roles.on_surface();
        let open_fg = roles.on_primary_container();
        let closed_muted = roles.on_surface_variant();
        let hover_bg = roles.on_surface().alpha(0.14);
        let menu_bg = roles.surface_container_highest();
        let item_hover = roles.on_surface().alpha(0.08);
        let text_size = tokens.typography.sm.size;
        let line_height = tokens.typography.sm.line_height;
        let selected_label = selected
            .and_then(|ix| items.get(ix).cloned())
            .unwrap_or_else(|| SharedString::new_static(placeholder));
        let has_selection = selected.is_some();
        let menu_items = items;
        let menu_min_w = width.max(px(176.));

        BasePopover::new(id)
            .anchor(Anchor::TopRight)
            .offset(px(6.))
            .trigger_with(move |open, _, _| {
                let fg = if open {
                    open_fg
                } else if has_selection {
                    closed_fg
                } else {
                    closed_muted
                };
                let chevron = if open {
                    AssetIcon::ChevronUp
                } else {
                    AssetIcon::ChevronDown
                };
                div()
                    .id((id, 1_000_000u32))
                    .w(width)
                    .h(px(38.))
                    .px(px(16.))
                    .rounded(if open { px(12.) } else { px(19.) })
                    .bg(if open { open_bg } else { closed_bg })
                    .when(!open, |el| el.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text_size)
                            .line_height(line_height)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(selected_label.clone()),
                    )
                    .child(
                        Icon::empty()
                            .path(chevron.path())
                            .w(px(16.))
                            .h(px(16.))
                            .flex_shrink_0()
                            .text_color(if open { open_fg } else { closed_muted }),
                    )
                    .into_any_element()
            })
            .content(move |_, window, cx| {
                let popover_weak = cx.entity().downgrade();
                let spring_policy = cx.theme().motion_tokens().spring_move;
                let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
                let (menu_opacity, menu_offset) = if reduced {
                    (1.0_f32, 0.0_f32)
                } else {
                    (
                        spring((id, "menu-opacity"), 1.0_f32, spring_policy, window, cx)
                            .clamp(0.0, 1.0),
                        spring((id, "menu-offset"), 0.0_f32, spring_policy, window, cx),
                    )
                };
                let count = menu_items.len();

                div()
                    .id((id, 1_000_001u32))
                    .min_w(menu_min_w)
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .p(px(6.))
                    .rounded(px(16.))
                    .bg(menu_bg)
                    .shadow_lg()
                    .opacity(menu_opacity)
                    .relative()
                    .top(px(menu_offset))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(menu_items.into_iter().enumerate().map(|(ix, label)| {
                        let is_selected = selected == Some(ix);
                        let on_select = on_select.clone();
                        let popover_weak = popover_weak.clone();
                        let (top_r, bottom_r) = if is_selected {
                            (px(12.), px(12.))
                        } else {
                            let outer = px(12.);
                            let inner = px(6.);
                            (
                                if ix == 0 { outer } else { inner },
                                if ix + 1 == count { outer } else { inner },
                            )
                        };
                        div()
                            .id((id, ix))
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .rounded_t(top_r)
                            .rounded_b(bottom_r)
                            .bg(if is_selected {
                                open_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .when(!is_selected, |el| el.hover(move |s| s.bg(item_hover)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                on_select(ix, cx);
                                let _ = popover_weak.update(cx, |state, cx| {
                                    state.dismiss(window, cx);
                                });
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text_size)
                                    .line_height(line_height)
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_selected { open_fg } else { closed_fg })
                                    .child(label),
                            )
                            .when(is_selected, |row| {
                                row.child(
                                    Icon::empty()
                                        .path(AssetIcon::Check.path())
                                        .w(px(16.))
                                        .h(px(16.))
                                        .flex_shrink_0()
                                        .text_color(open_fg),
                                )
                            })
                    }))
            })
            .into_any_element()
    }

    fn render_stepper(
        decrease_id: &'static str,
        increase_id: &'static str,
        value: SharedString,
        enabled: bool,
        kind: Stepper,
        weak: WeakEntity<Self>,
        roles: &ColorRoles,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        let decrease = weak.clone();
        let increase = weak;
        let step = move |this: &mut Self, direction: i8, cx: &mut Context<Self>| match kind {
            Stepper::ListScale => this.step_list_scale(direction, cx),
            Stepper::GridScale => this.step_grid_scale(direction, cx),
            Stepper::FontSize => this.step_font_size(direction, cx),
            Stepper::Sidebar => this.step_sidebar_width(direction, cx),
            Stepper::Preview => this.step_preview_width(direction, cx),
        };
        let step_dec = step;
        let step_inc = step;
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded_full()
            .bg(roles.on_surface().alpha(0.08))
            .child(
                Button::new(decrease_id)
                    .ghost()
                    .rounded_full()
                    .with_size(Size::Small)
                    .w(px(26.))
                    .h(px(26.))
                    .label("-")
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        if let Some(view) = decrease.upgrade() {
                            view.update(cx, |this, cx| step_dec(this, -1, cx));
                        }
                    }),
            )
            .child(
                div()
                    .min_w(px(50.))
                    .text_center()
                    .text_size(tokens.typography.sm.size)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if enabled {
                        roles.on_surface()
                    } else {
                        roles.on_surface_variant()
                    })
                    .child(value),
            )
            .child(
                Button::new(increase_id)
                    .ghost()
                    .rounded_full()
                    .with_size(Size::Small)
                    .w(px(26.))
                    .h(px(26.))
                    .label("+")
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        if let Some(view) = increase.upgrade() {
                            view.update(cx, |this, cx| step_inc(this, 1, cx));
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_content(
        &self,
        roles: &ColorRoles,
        tokens: &gpui_component::SemanticThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snapshot = self.settings.snapshot();
        let weak = cx.entity().downgrade();
        let q = self.query.trim().to_lowercase();
        let searching = !q.is_empty();

        let mut sections: Vec<(AssetIcon, &'static str, Vec<SettingCard>)> = Vec::new();
        let card = |icon: AssetIcon,
                    accent: bool,
                    title: &'static str,
                    detail: &'static str,
                    control: AnyElement| SettingCard {
            icon,
            accent,
            title,
            detail,
            control,
        };

        let include_general = searching || self.category == SettingsCategory::General;
        let include_appearance = searching || self.category == SettingsCategory::Appearance;
        let include_preview = searching || self.category == SettingsCategory::Preview;

        if include_general {
            let mut rows = Vec::new();
            let sec = "General";
            if matches_query(&q, sec, "View", "Folder layout style") {
                let view_weak = weak.clone();
                rows.push(card(
                    AssetIcon::LayoutGrid,
                    true,
                    "View",
                    "Folder layout style",
                    Self::render_m3_combobox(
                        "settings-view-combobox",
                        vec![
                            SharedString::new_static("List"),
                            SharedString::new_static("Grid"),
                        ],
                        Some(view_mode_index(snapshot.view_mode)),
                        "View",
                        px(116.),
                        roles,
                        tokens,
                        move |ix, cx| {
                            let mode = if ix == 1 {
                                ViewMode::Grid
                            } else {
                                ViewMode::List
                            };
                            if let Some(view) = view_weak.upgrade() {
                                view.update(cx, |this, cx| {
                                    this.mutate(false, |next| next.view_mode = mode, cx);
                                });
                            }
                        },
                    ),
                ));
            }
            if matches_query(&q, sec, "Show hidden files", "Include dotfiles in listings") {
                rows.push(card(
                    AssetIcon::Eye,
                    snapshot.show_hidden,
                    "Show hidden files",
                    "Include dotfiles in listings",
                    Self::render_m3_switch(
                        "settings-show-hidden",
                        "Show hidden files",
                        snapshot.show_hidden,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.show_hidden = checked,
                    ),
                ));
            }
            if matches_query(&q, sec, "Always show breadcrumbs", "Keep full path visible") {
                rows.push(card(
                    AssetIcon::Compass,
                    snapshot.always_show_breadcrumbs,
                    "Always show breadcrumbs",
                    "Keep full path visible",
                    Self::render_m3_switch(
                        "settings-always-show-breadcrumbs",
                        "Always show breadcrumbs",
                        snapshot.always_show_breadcrumbs,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.always_show_breadcrumbs = checked,
                    ),
                ));
            }
            if matches_query(&q, sec, "Remember paths", "Restore last folder and history") {
                rows.push(card(
                    AssetIcon::Clock,
                    snapshot.remember_paths,
                    "Remember paths",
                    "Restore last folder and history",
                    Self::render_m3_switch(
                        "settings-remember-paths",
                        "Remember paths",
                        snapshot.remember_paths,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.remember_paths = checked,
                    ),
                ));
            }
            if !rows.is_empty() {
                sections.push((AssetIcon::Settings, sec, rows));
            }

            let mut ops_rows = Vec::new();
            let ops_sec = "File Operations";
            if matches_query(&q, ops_sec, "Auto-open operations", "Show panel when tasks start") {
                ops_rows.push(card(
                    AssetIcon::ListTodo,
                    snapshot.auto_open_operations,
                    "Auto-open operations",
                    "Show panel when tasks start",
                    Self::render_m3_switch(
                        "settings-auto-open-ops",
                        "Auto-open operations",
                        snapshot.auto_open_operations,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.auto_open_operations = checked,
                    ),
                ));
            }
            if matches_query(
                &q,
                ops_sec,
                "Auto-close when finished",
                "Hide panel once tasks complete",
            ) {
                ops_rows.push(card(
                    AssetIcon::Check,
                    snapshot.auto_close_operations,
                    "Auto-close when finished",
                    "Hide panel once tasks complete",
                    Self::render_m3_switch(
                        "settings-auto-close-ops",
                        "Auto-close when finished",
                        snapshot.auto_close_operations,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.auto_close_operations = checked,
                    ),
                ));
            }
            if !ops_rows.is_empty() {
                sections.push((AssetIcon::ListTodo, ops_sec, ops_rows));
            }

            let mut search_rows = Vec::new();
            let search_sec = "Global Search";
            if matches_query(
                &q,
                search_sec,
                "Ignore build & cache dirs",
                "Skip .git, target, node_modules…",
            ) {
                search_rows.push(card(
                    AssetIcon::Layers,
                    snapshot.search_skip_heavy_dirs,
                    "Ignore build & cache dirs",
                    "Skip .git, target, node_modules…",
                    Self::render_m3_switch(
                        "settings-search-skip-heavy",
                        "Ignore build and cache folders",
                        snapshot.search_skip_heavy_dirs,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.search_skip_heavy_dirs = checked,
                    ),
                ));
            }
            if matches_query(
                &q,
                search_sec,
                "Ignore hidden folders",
                "Skip dotfiles during search",
            ) {
                search_rows.push(card(
                    AssetIcon::EyeOff,
                    snapshot.search_skip_hidden,
                    "Ignore hidden folders",
                    "Skip dotfiles during search",
                    Self::render_m3_switch(
                        "settings-search-skip-hidden",
                        "Ignore hidden folders",
                        snapshot.search_skip_hidden,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.search_skip_hidden = checked,
                    ),
                ));
            }
            if !search_rows.is_empty() {
                sections.push((AssetIcon::Search, search_sec, search_rows));
            }
        }

        if include_appearance {
            let mut rows = Vec::new();
            let sec = "Appearance";
            if matches_query(&q, sec, "List icon size", "Scale icons in list view") {
                rows.push(card(
                    AssetIcon::List,
                    true,
                    "List icon size",
                    "Scale icons in list view",
                    Self::render_stepper(
                        "settings-list-scale-decrease",
                        "settings-list-scale-increase",
                        self.list_scale_label.clone(),
                        true,
                        Stepper::ListScale,
                        weak.clone(),
                        roles,
                        tokens,
                    ),
                ));
            }
            if matches_query(&q, sec, "Grid icon size", "Scale thumbnails in grid view") {
                rows.push(card(
                    AssetIcon::LayoutGrid,
                    true,
                    "Grid icon size",
                    "Scale thumbnails in grid view",
                    Self::render_stepper(
                        "settings-grid-scale-decrease",
                        "settings-grid-scale-increase",
                        self.grid_scale_label.clone(),
                        true,
                        Stepper::GridScale,
                        weak.clone(),
                        roles,
                        tokens,
                    ),
                ));
            }
            if matches_query(&q, sec, "Show icons", "Display file and folder icons") {
                rows.push(card(
                    AssetIcon::Sparkles,
                    snapshot.show_icons,
                    "Show icons",
                    "Display file and folder icons",
                    Self::render_m3_switch(
                        "settings-show-icons",
                        "Show icons",
                        snapshot.show_icons,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.show_icons = checked,
                    ),
                ));
            }
            if !self.icon_themes.is_empty()
                && matches_query(&q, sec, "Icon theme", "System icon theme override")
            {
                let current_theme = crate::system_icons::current_icon_theme();
                let selected_theme = current_theme
                    .as_deref()
                    .and_then(|name| self.icon_themes.iter().position(|t| t.as_ref() == name));
                let themes = self.icon_themes.clone();
                let pick_themes = themes.clone();
                let theme_weak = weak.clone();
                rows.push(card(
                    AssetIcon::Palette,
                    true,
                    "Icon theme",
                    "System icon theme override",
                    Self::render_m3_combobox(
                        "settings-icon-theme-combobox",
                        themes,
                        selected_theme,
                        "Icon theme",
                        px(144.),
                        roles,
                        tokens,
                        move |ix, cx| {
                            if let Some(theme) = pick_themes.get(ix) {
                                crate::system_icons::set_icon_theme_override(
                                    cx,
                                    Some(theme.to_string()),
                                );
                                let _ = theme_weak.update(cx, |_, cx| cx.notify());
                            }
                        },
                    ),
                ));
            }
            if matches_query(&q, sec, "Font size", "UI font size across Stoa") {
                rows.push(card(
                    AssetIcon::Type,
                    true,
                    "Font size",
                    "UI font size across Stoa",
                    Self::render_stepper(
                        "settings-font-size-dec",
                        "settings-font-size-inc",
                        self.font_size_label.clone(),
                        true,
                        Stepper::FontSize,
                        weak.clone(),
                        roles,
                        tokens,
                    ),
                ));
            }
            if matches_query(&q, sec, "Show thumbnails", "Image and document previews") {
                rows.push(card(
                    AssetIcon::Image,
                    snapshot.show_thumbnails,
                    "Show thumbnails",
                    "Image and document previews",
                    Self::render_m3_switch(
                        "settings-show-thumbnails",
                        "Show thumbnails",
                        snapshot.show_thumbnails,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.show_thumbnails = checked,
                    ),
                ));
            }
            if matches_query(&q, sec, "Folder thumbnails", "Emblems on image folders") {
                rows.push(card(
                    AssetIcon::FolderOpen,
                    snapshot.show_folder_thumbnails,
                    "Folder thumbnails",
                    "Emblems on image folders",
                    Self::render_m3_switch(
                        "settings-folder-thumbnails",
                        "Folder thumbnails",
                        snapshot.show_folder_thumbnails,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.show_folder_thumbnails = checked,
                    ),
                ));
            }
            if matches_query(&q, sec, "Selection stats", "Floating summary pill") {
                rows.push(card(
                    AssetIcon::Info,
                    snapshot.show_status_bar,
                    "Selection stats",
                    "Floating summary pill",
                    Self::render_m3_switch(
                        "settings-show-status-bar",
                        "Selection stats",
                        snapshot.show_status_bar,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.show_status_bar = checked,
                    ),
                ));
            }
            if matches_query(&q, sec, "Reduced motion", "Disable spring animations") {
                rows.push(card(
                    AssetIcon::Zap,
                    snapshot.reduced_motion,
                    "Reduced motion",
                    "Disable spring animations",
                    Self::render_m3_switch(
                        "settings-reduced-motion",
                        "Reduced motion",
                        snapshot.reduced_motion,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.reduced_motion = checked,
                    ),
                ));
            }
            if !rows.is_empty() {
                sections.push((AssetIcon::Palette, sec, rows));
            }

            let mut sidebar_rows = Vec::new();
            let sb_sec = "Sidebar";
            if matches_query(&q, sb_sec, "Sidebar width", "Navigation sidebar width") {
                sidebar_rows.push(card(
                    AssetIcon::MoveHorizontal,
                    true,
                    "Sidebar width",
                    "Navigation sidebar width",
                    Self::render_stepper(
                        "settings-sidebar-decrease",
                        "settings-sidebar-increase",
                        self.sidebar_label.clone(),
                        true,
                        Stepper::Sidebar,
                        weak.clone(),
                        roles,
                        tokens,
                    ),
                ));
            }
            if matches_query(
                &q,
                sb_sec,
                "Auto-collapse sidebar",
                "Collapse when view is narrow",
            ) {
                sidebar_rows.push(card(
                    AssetIcon::Minimize,
                    snapshot.auto_collapse_sidebar,
                    "Auto-collapse sidebar",
                    "Collapse when view is narrow",
                    Self::render_m3_switch(
                        "settings-auto-collapse-sidebar",
                        "Auto-collapse sidebar",
                        snapshot.auto_collapse_sidebar,
                        weak.clone(),
                        roles,
                        window,
                        cx,
                        |next, checked| next.auto_collapse_sidebar = checked,
                    ),
                ));
            }
            if matches_query(
                &q,
                sb_sec,
                "Reset layout sizes",
                "Restore default scales & widths",
            ) {
                let reset_weak = weak.clone();
                sidebar_rows.push(card(
                    AssetIcon::RotateCcw,
                    false,
                    "Reset layout sizes",
                    "Restore default scales & widths",
                    Button::new("settings-reset-appearance")
                        .ghost()
                        .rounded_full()
                        .with_size(Size::Small)
                        .bg(roles.on_surface().alpha(0.08))
                        .label("Reset")
                        .on_click(move |_, _, cx| {
                            if let Some(view) = reset_weak.upgrade() {
                                view.update(cx, |this, cx| {
                                    this.reset_appearance_defaults(cx);
                                });
                            }
                        })
                        .into_any_element(),
                ));
            }
            if !sidebar_rows.is_empty() {
                sections.push((AssetIcon::PanelLeft, sb_sec, sidebar_rows));
            }
        }

        if include_preview {
            let preview_enabled = snapshot.preview_mode.is_enabled();
            let mut rows = Vec::new();
            let sec = "Preview";
            if matches_query(&q, sec, "Preview sidebar", "When the preview panel shows") {
                let preview_weak = weak.clone();
                rows.push(card(
                    AssetIcon::PanelRight,
                    preview_enabled,
                    "Preview sidebar",
                    "When the preview panel shows",
                    Self::render_m3_combobox(
                        "settings-preview-combobox",
                        PreviewMode::ALL
                            .iter()
                            .map(|mode| SharedString::new_static(mode.label()))
                            .collect(),
                        Some(preview_mode_index(snapshot.preview_mode)),
                        "Preview mode",
                        px(136.),
                        roles,
                        tokens,
                        move |ix, cx| {
                            if let Some(mode) = PreviewMode::ALL.get(ix).copied()
                                && let Some(view) = preview_weak.upgrade()
                            {
                                view.update(cx, |this, cx| {
                                    this.mutate(false, |next| next.preview_mode = mode, cx);
                                });
                            }
                        },
                    ),
                ));
            }
            if matches_query(&q, sec, "Preview width", "Inspector sidebar width") {
                rows.push(card(
                    AssetIcon::MoveHorizontal,
                    preview_enabled,
                    "Preview width",
                    "Inspector sidebar width",
                    Self::render_stepper(
                        "settings-preview-decrease",
                        "settings-preview-increase",
                        self.preview_label.clone(),
                        preview_enabled,
                        Stepper::Preview,
                        weak,
                        roles,
                        tokens,
                    ),
                ));
            }
            if !rows.is_empty() {
                sections.push((AssetIcon::Eye, sec, rows));
            }
        }

        if sections.is_empty() {
            return placeholder(
                tokens,
                AssetIcon::Search,
                "No matching settings",
                "Try a different search term.",
            )
            .into_any_element();
        }

        let mut body = div()
            .id("settings-panel-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(tokens.spacing.md)
            .pb(tokens.spacing.lg)
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm);

        for (icon, title, rows) in sections {
            let count = rows.len();
            body = body
                .child(Self::render_section_pill(icon, title, roles, tokens))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(rows.into_iter().enumerate().map(|(ix, item)| {
                            let (top, bottom) = m3_group_radii(ix, count);
                            Self::render_card(item, top, bottom, roles, tokens)
                        })),
                );
        }

        body.into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let roles = crate::theme::color_roles(cx);
        let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
        let weak = cx.entity().downgrade();

        let tabs = render_pill_tabs(
            "settings-tabs",
            SETTINGS_TAB_LABELS,
            &self.tab_pill,
            &tokens,
            reduced,
            move |idx, _, window, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.tab_pill.select(idx);
                        this.category = SettingsCategory::ALL[idx];
                        if !this.query.is_empty() {
                            this.query = SharedString::new_static("");
                            this.search_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        cx.notify();
                    });
                }
            },
        );

        let content = self.render_content(&roles, &tokens, window, cx);

        div()
            .id("settings-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .pt(tokens.spacing.md)
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if !this.query.is_empty() {
                        this.query = SharedString::new_static("");
                        this.search_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            .child(render_panel_header(
                "settings-back",
                SharedString::new_static("Settings"),
                None,
                &tokens,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.close(cx);
                }),
            ))
            .child(tabs)
            .child(render_panel_search_field(
                &self.search_input,
                Some(IconName::Search),
                &tokens,
            ))
            .child(content)
    }
}
