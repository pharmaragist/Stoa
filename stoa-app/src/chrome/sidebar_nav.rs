//! Reusable sidebar navigation rail with Stoa's spring-animated active pill.

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, ClickEvent, ElementId, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, SemanticThemeTokens, Sizable as _, Size, h_flex};

pub const PILL_SPRING_DURATION: Duration = Duration::from_millis(380);
pub const PILL_EXIT_DURATION: Duration = Duration::from_millis(220);

pub fn spring_ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (-7.5 * t).exp() * (9.5 * t).cos()
}

pub struct SidebarNavItem {
    pub id: SharedString,
    pub label: &'static str,
    pub icon: gpui_kit_assets::IconName,
}

pub struct SidebarPillState {
    active_index: usize,
    prev_index: Option<usize>,
    generation: u64,
    started: Option<Instant>,
}

impl SidebarPillState {
    pub fn new(active_index: usize) -> Self {
        Self {
            active_index,
            prev_index: None,
            generation: 0,
            started: None,
        }
    }

    pub fn select(&mut self, index: usize) -> bool {
        if self.active_index == index {
            return false;
        }
        self.prev_index = Some(self.active_index);
        self.active_index = index;
        self.generation = self.generation.wrapping_add(1);
        self.started = Some(Instant::now());
        true
    }

    pub fn active_index(&self) -> usize {
        self.active_index
    }

    fn render_pill(
        &self,
        row_height: gpui::Pixels,
        row_gap: gpui::Pixels,
        pad_top: gpui::Pixels,
        tokens: &SemanticThemeTokens,
        reduced: bool,
    ) -> AnyElement {
        let step = row_height + row_gap;
        let target_y = pad_top + step * (self.active_index as f32);
        let animating = !reduced
            && self
                .started
                .is_some_and(|t| t.elapsed() < PILL_SPRING_DURATION);
        let margin = tokens.spacing.sm;
        let base = div()
            .id(ElementId::NamedInteger(
                SharedString::new_static("sidebar-nav-pill"),
                self.generation,
            ))
            .absolute()
            .left(margin)
            .right(margin)
            .h(row_height)
            .rounded(tokens.radius.full)
            .bg(tokens.colors.selection);
        match (animating, self.prev_index) {
            (true, Some(prev)) => {
                let from_y = pad_top + step * (prev as f32);
                base.with_animation(
                    ElementId::NamedInteger(
                        SharedString::new_static("sidebar-nav-pill-slide"),
                        self.generation,
                    ),
                    Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                    move |el, delta| el.top(from_y + (target_y - from_y) * delta),
                )
                .into_any_element()
            }
            _ => base.top(target_y).into_any_element(),
        }
    }
}

pub fn render_sidebar_nav(
    id: &'static str,
    width: gpui::Pixels,
    items: &[SidebarNavItem],
    state: &SidebarPillState,
    tokens: &SemanticThemeTokens,
    reduced: bool,
    on_select: impl Fn(usize, &ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + Clone,
) -> AnyElement {
    let spacing = &tokens.spacing;
    let row_height = tokens.typography.md.line_height + spacing.lg;
    let row_gap = spacing.sm;
    let pad_top = spacing.sm;
    let hover = tokens.colors.muted.alpha(0.55);
    let active_index = state.active_index();

    div()
        .id(id)
        .relative()
        .w(width)
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(row_gap)
        .px(spacing.sm)
        .py(pad_top)
        .bg(tokens.colors.surface)
        .border_r(spacing.hairline)
        .border_color(tokens.colors.border)
        .child(state.render_pill(row_height, row_gap, pad_top, tokens, reduced))
        .children(items.iter().enumerate().map(|(index, item)| {
            let active = index == active_index;
            let on_select = on_select.clone();
            div()
                .id(item.id.clone())
                .relative()
                .w_full()
                .h(row_height)
                .flex()
                .items_center()
                .gap(spacing.sm)
                .px(spacing.lg)
                .rounded(tokens.radius.full)
                .cursor_pointer()
                .text_size(tokens.typography.md.size)
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    tokens.colors.foreground
                } else {
                    tokens.colors.muted_foreground
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover)))
                .on_click(move |event, window, cx| on_select(index, event, window, cx))
                .child(
                    Icon::default()
                        .path(item.icon.path())
                        .w(tokens.typography.lg.size)
                        .h(tokens.typography.lg.size)
                        .flex_none()
                        .text_color(if active {
                            tokens.colors.primary
                        } else {
                            tokens.colors.muted_foreground
                        }),
                )
                .child(item.label)
        }))
        .into_any_element()
}

/// Horizontal spring-animated pill segment switcher matching the main sidebar's
/// active selection pill. Reuses [`SidebarPillState`] so there is one pill
/// animation owner across sidebar and inspector panels.
pub fn render_pill_tabs(
    id: &'static str,
    labels: &[&'static str],
    state: &SidebarPillState,
    tokens: &SemanticThemeTokens,
    reduced: bool,
    on_select: impl Fn(usize, &ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + Clone,
) -> AnyElement {
    let count = labels.len().max(1) as f32;
    let active_index = state.active_index();
    let target_frac = (active_index as f32) / count;
    let width_frac = 1.0 / count;
    let animating = !reduced
        && state
            .started
            .is_some_and(|t| t.elapsed() < PILL_SPRING_DURATION);
    let hover = tokens.colors.muted.alpha(0.5);
    let row_height = tokens.typography.md.line_height + tokens.spacing.lg;

    let pill_base = div()
        .id(ElementId::NamedInteger(
            SharedString::new_static("panel-pill-tab-indicator"),
            state.generation,
        ))
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(width_frac))
        .rounded(tokens.radius.full)
        .bg(tokens.colors.selection);

    let pill = match (animating, state.prev_index) {
        (true, Some(prev)) => {
            let from_frac = (prev as f32) / count;
            pill_base
                .with_animation(
                    ElementId::NamedInteger(
                        SharedString::new_static("panel-pill-tab-slide"),
                        state.generation,
                    ),
                    Animation::new(PILL_SPRING_DURATION).with_easing(spring_ease),
                    move |el, delta| el.left(relative(from_frac + (target_frac - from_frac) * delta)),
                )
                .into_any_element()
        }
        _ => pill_base.left(relative(target_frac)).into_any_element(),
    };

    div()
        .id(id)
        .mx(tokens.spacing.md)
        .p(tokens.spacing.xs)
        .flex_shrink_0()
        .rounded(tokens.radius.full)
        .bg(tokens.colors.muted.alpha(0.45))
        .child(
            div()
                .relative()
                .w_full()
                .flex()
                .items_center()
                .child(pill)
                .children(labels.iter().enumerate().map(|(index, &label)| {
                    let active = index == active_index;
                    let on_select = on_select.clone();
                    div()
                        .id(ElementId::NamedInteger(SharedString::new_static(id), index as u64))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(row_height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(tokens.spacing.md)
                        .rounded(tokens.radius.full)
                        .cursor_pointer()
                        .truncate()
                        .text_size(tokens.typography.md.size)
                        .line_height(tokens.typography.md.line_height)
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            tokens.colors.foreground
                        } else {
                            tokens.colors.muted_foreground
                        })
                        .when(!active, |el| el.hover(move |s| s.bg(hover)))
                        .on_click(move |event, window, cx| on_select(index, event, window, cx))
                        .child(label)
                })),
        )
        .into_any_element()
}

/// Collapsible section heading mirroring `SidebarView::heading`: pill shape,
/// XSmall leading chevron, title-case `xs` semibold `muted_foreground` label.
pub fn render_section_heading(
    id: &'static str,
    label: &'static str,
    collapsed: bool,
    tokens: &SemanticThemeTokens,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = tokens.colors.muted.alpha(0.5);
    let height = tokens.typography.sm.line_height + tokens.spacing.xl;
    div()
        .id(id)
        .h(height)
        .flex_shrink_0()
        .mx(tokens.spacing.md)
        .px(tokens.spacing.lg)
        .rounded(tokens.radius.full)
        .flex()
        .items_center()
        .gap(tokens.spacing.sm)
        .cursor_pointer()
        .text_size(tokens.typography.sm.size)
        .line_height(tokens.typography.sm.line_height)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens.colors.muted_foreground)
        .hover(move |s| s.bg(hover))
        .on_click(on_click)
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .with_size(Size::Small)
            .text_color(tokens.colors.muted_foreground),
        )
        .child(label)
        .into_any_element()
}

/// Calm sub-view header mirroring the main sidebar's proportions: pill back
/// button, semibold title, optional muted subtitle, and no bottom hairline.
pub fn render_panel_header(
    back_id: &'static str,
    title: SharedString,
    subtitle: Option<SharedString>,
    tokens: &SemanticThemeTokens,
    on_back: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_shrink_0()
        .px(tokens.spacing.md)
        .py(tokens.spacing.sm)
        .items_center()
        .gap(tokens.spacing.md)
        .child(
            Button::new(back_id)
                .icon(IconName::ArrowLeft)
                .ghost()
                .with_size(Size::Small)
                .rounded_full()
                .tooltip("Back")
                .on_click(on_back),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(tokens.spacing.xxs)
                .child(
                    div()
                        .truncate()
                        .text_size(tokens.typography.xl.size)
                        .line_height(tokens.typography.xl.line_height)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.colors.foreground)
                        .child(title),
                )
                .when_some(subtitle, |col, subtitle| {
                    col.child(
                        div()
                            .truncate()
                            .text_size(tokens.typography.sm.size)
                            .line_height(tokens.typography.sm.line_height)
                            .text_color(tokens.colors.muted_foreground)
                            .child(subtitle),
                    )
                }),
        )
        .into_any_element()
}

/// Pill-shaped search input used inside right-panel sub-views.
pub fn render_panel_search_field(
    input: &gpui::Entity<InputState>,
    leading_icon: Option<IconName>,
    tokens: &SemanticThemeTokens,
) -> AnyElement {
    h_flex()
        .flex_shrink_0()
        .mx(tokens.spacing.md)
        .px(tokens.spacing.lg)
        .py(tokens.spacing.sm)
        .items_center()
        .gap(tokens.spacing.md)
        .rounded(tokens.radius.full)
        .bg(tokens.colors.muted.alpha(0.45))
        .when_some(leading_icon, |row, icon| {
            row.child(
                Icon::new(icon)
                    .with_size(Size::Small)
                    .flex_none()
                    .text_color(tokens.colors.muted_foreground),
            )
        })
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .with_size(Size::Medium)
                    .px_0()
                    .w_full(),
            ),
        )
        .into_any_element()
}

/// 4 px pill usage bar mirroring the drive gauge in `SidebarView`.
pub fn render_usage_bar(used: f32, tokens: &SemanticThemeTokens) -> AnyElement {
    let clamped = used.clamp(0., 1.);
    let bar_color = if clamped > 0.9 {
        tokens.colors.destructive
    } else {
        tokens.colors.primary
    };
    div()
        .h(px(4.))
        .w_full()
        .rounded(tokens.radius.full)
        .bg(tokens.colors.muted.alpha(0.6))
        .child(
            div()
                .h_full()
                .w(relative(clamped))
                .rounded(tokens.radius.full)
                .bg(bar_color),
        )
        .into_any_element()
}
