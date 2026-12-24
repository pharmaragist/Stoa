//! Reusable sidebar navigation rail with Stoa's spring-animated active pill.

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, ClickEvent, ElementId, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};
use gpui_component::{Icon, SemanticThemeTokens};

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
    let row_height = tokens.typography.md.line_height + spacing.sm;
    let row_gap = spacing.xxs;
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
                .px(spacing.md)
                .rounded(tokens.radius.full)
                .cursor_pointer()
                .text_size(tokens.typography.md.size)
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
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
