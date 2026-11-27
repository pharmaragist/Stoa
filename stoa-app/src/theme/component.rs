use super::tokens::{
    ColorRoles, EasingKind, Rem, SpacingTokens as MetricSpacing, TextStyle, TokenSet, TokenSets,
};
use gpui::{App, BoxShadow, Pixels, point, px, rems};
use gpui_component::{
    ColorTokens, MotionTokens, RadiusTokens, SemanticThemeTokens, ShadowTokens, SpacingTokens,
    TextStyleToken, Theme, ThemeColor, ThemeMode, ThemeTokens,
};
use std::time::Duration;

pub fn mode(cx: &App) -> ThemeMode {
    if cx.has_global::<Theme>() {
        Theme::global(cx).mode
    } else {
        ThemeMode::Light
    }
}

pub fn apply(cx: &mut App, sets: &TokenSets, theme_mode: ThemeMode) {
    if !cx.has_global::<Theme>() || Theme::global(cx).mode != theme_mode {
        Theme::change(theme_mode, None, cx);
    }
    let set = match theme_mode {
        ThemeMode::Light => &sets.light,
        ThemeMode::Dark => &sets.dark,
    };
    let colors = set.colors;
    let root_font_size = Theme::global(cx).font_size.as_f32();
    let to_px = |value: Rem| px(value.0 * root_font_size);
    let semantic = semantic_tokens(set, &to_px);
    let scrim = colors.scrim().alpha(0.5);
    let shadow_color = colors.shadow();
    let defaults = MotionTokens::default();
    let easing_enter = match set.motion.easing_enter {
        EasingKind::Emphasized => defaults.easing_enter.clone(),
        EasingKind::Standard => defaults.easing_move.clone(),
        EasingKind::StandardAccelerate => defaults.easing_exit.clone(),
        EasingKind::StandardDecelerate => defaults.easing_enter.clone(),
    };
    let easing_exit = match set.motion.easing_exit {
        EasingKind::Emphasized => defaults.easing_enter.clone(),
        EasingKind::Standard => defaults.easing_move.clone(),
        EasingKind::StandardAccelerate => defaults.easing_exit.clone(),
        EasingKind::StandardDecelerate => defaults.easing_enter.clone(),
    };
    let easing_move = defaults.easing_move.clone();
    let duration_short = Duration::from_millis(u64::from(set.motion.duration_short));
    let duration_medium = Duration::from_millis(u64::from(set.motion.duration_medium));
    let duration_long = Duration::from_millis(u64::from(set.motion.duration_long));
    let distance_short = rems(set.motion.distance_short.0);
    let distance_medium = rems(set.motion.distance_medium.0);

    Theme::update(cx, |theme| {
        let mut theme_colors = match theme_mode {
            ThemeMode::Dark => *ThemeColor::dark(),
            ThemeMode::Light => *ThemeColor::light(),
        };
        map_component_colors(&mut theme_colors, colors);
        theme.colors = theme_colors;
        theme.tokens = ThemeTokens::from(theme_colors);
        theme.apply_semantic_tokens(&semantic);
        theme.window_radius = to_px(set.shape.none);
        theme.transparent = shadow_color;
        theme.overlay = scrim;
        theme.motion.duration_instant = Duration::ZERO;
        theme.motion.duration_fast = duration_short;
        theme.motion.duration_normal = duration_medium;
        theme.motion.duration_slow = duration_long;
        theme.motion.easing_enter = easing_enter;
        theme.motion.easing_exit = easing_exit;
        theme.motion.easing_move = easing_move;
        theme.motion.distance_short = distance_short;
        theme.motion.distance_medium = distance_medium;
    });
}

fn semantic_tokens(set: &TokenSet, to_px: &impl Fn(Rem) -> Pixels) -> SemanticThemeTokens {
    let mut tokens = SemanticThemeTokens::default();
    tokens.colors = semantic_colors(set.colors);
    let mut radius = RadiusTokens::default();
    radius.none = to_px(set.shape.none);
    radius.sm = to_px(set.shape.extra_small);
    radius.md = to_px(set.shape.medium);
    radius.lg = to_px(set.shape.large);
    radius.xl = to_px(set.shape.extra_large);
    radius.full = to_px(set.shape.full);
    tokens.radius = radius;
    tokens.spacing = spacing(set.spacing, to_px);
    tokens.typography.xs = text_style(set.typography.label_small, to_px);
    tokens.typography.sm = text_style(set.typography.body_small, to_px);
    tokens.typography.md = text_style(set.typography.body_medium, to_px);
    tokens.typography.lg = text_style(set.typography.body_large, to_px);
    tokens.typography.xl = text_style(set.typography.title_large, to_px);
    tokens.typography.mono_md = text_style(set.typography.body_large, to_px);
    tokens.typography.mono_md.size = to_px(Rem(set.typography.body_large.size.0 * 0.8125));
    tokens.shadow = elevations(set, to_px);
    tokens
}

fn text_style(style: TextStyle, to_px: &impl Fn(Rem) -> Pixels) -> TextStyleToken {
    let mut token = TextStyleToken::default();
    token.size = to_px(style.size);
    token.line_height = to_px(style.line_height);
    token.weight = style.weight;
    token
}

fn spacing(values: MetricSpacing, to_px: &impl Fn(Rem) -> Pixels) -> SpacingTokens {
    let mut tokens = SpacingTokens::default();
    tokens.xxs = to_px(values.xxs);
    tokens.xs = to_px(values.xs);
    tokens.sm = to_px(values.sm);
    tokens.md = to_px(values.md);
    tokens.lg = to_px(values.lg);
    tokens.xl = to_px(values.xl);
    tokens.xxl = to_px(values.xxl);
    tokens
}

fn elevations(set: &TokenSet, to_px: &impl Fn(Rem) -> Pixels) -> ShadowTokens {
    let mut tokens = ShadowTokens::default();
    let color = set.colors.shadow();
    let levels = [
        set.elevation.level1,
        set.elevation.level2,
        set.elevation.level3,
    ];
    let shadows: Vec<BoxShadow> = levels
        .into_iter()
        .map(|level| BoxShadow {
            color: color.alpha(level.opacity),
            offset: point(px(0.), to_px(level.offset_y)),
            blur_radius: to_px(level.blur),
            spread_radius: to_px(level.spread),
            inset: false,
        })
        .collect();
    tokens.sm = shadows[0..1].to_vec();
    tokens.md = shadows[1..2].to_vec();
    tokens.lg = shadows[2..3].to_vec();
    tokens
}

fn semantic_colors(colors: ColorRoles) -> ColorTokens {
    let mut tokens = ColorTokens::default();
    tokens.background = colors.surface();
    tokens.foreground = colors.on_surface();
    tokens.surface = colors.surface_container_low();
    tokens.surface_foreground = colors.on_surface();
    tokens.primary = colors.primary();
    tokens.primary_foreground = colors.on_primary();
    tokens.secondary = colors.secondary_container();
    tokens.secondary_foreground = colors.on_secondary_container();
    tokens.muted = colors.surface_container_high();
    tokens.muted_foreground = colors.on_surface_variant();
    tokens.accent = colors.secondary_container();
    tokens.accent_foreground = colors.on_secondary_container();
    tokens.destructive = colors.error();
    tokens.destructive_foreground = colors.on_error();
    tokens.border = colors.outline_variant();
    tokens.input = colors.surface_container_high();
    tokens.ring = colors.primary();
    tokens.selection = colors.primary_container();
    tokens
}

fn map_component_colors(colors: &mut ThemeColor, roles: ColorRoles) {
    macro_rules! map {
        ($($field:ident => $role:ident),+ $(,)?) => {
            $(colors.$field = roles.$role();)+
        };
    }
    map!(
        accent => secondary_container,
        accent_foreground => on_secondary_container,
        accordion => surface_container_low,
        background => surface,
        border => outline_variant,
        button => primary_container,
        button_active => hover,
        button_foreground => on_primary_container,
        button_hover => hover,
        button_danger => error,
        button_danger_active => error_container,
        button_danger_foreground => on_error,
        button_danger_hover => error_container,
        button_info => primary_container,
        button_info_active => primary_container,
        button_info_foreground => on_primary_container,
        button_info_hover => hover,
        button_primary => primary,
        button_primary_active => primary,
        button_primary_foreground => on_primary,
        button_primary_hover => primary,
        button_secondary => secondary_container,
        button_secondary_active => secondary_container,
        button_secondary_foreground => on_secondary_container,
        button_secondary_hover => hover,
        button_success => tertiary,
        button_success_active => tertiary_container,
        button_success_foreground => on_tertiary,
        button_success_hover => tertiary_container,
        button_warning => tertiary_container,
        button_warning_active => tertiary_container,
        button_warning_foreground => on_tertiary_container,
        button_warning_hover => hover,
        caret => primary,
        danger => error,
        danger_active => error_container,
        danger_foreground => on_error,
        danger_hover => error_container,
        description_list_label => surface_container,
        description_list_label_foreground => on_surface_variant,
        drag_border => primary,
        drop_target => primary_container,
        foreground => on_surface,
        info => primary_container,
        info_active => primary_container,
        info_foreground => on_primary_container,
        info_hover => hover,
        input => outline_variant,
        link => primary,
        link_active => primary,
        link_hover => primary,
        list => surface,
        list_active => primary_container,
        list_active_border => outline_variant,
        list_even => surface_container_low,
        list_head => surface_container,
        list_hover => hover,
        list_highlight_foreground => on_primary_container,
        muted => surface_container_high,
        muted_foreground => on_surface_variant,
        popover => surface_container_low,
        popover_foreground => on_surface,
        primary => primary,
        primary_active => primary,
        primary_foreground => on_primary,
        primary_hover => primary,
        progress_bar => primary,
        ring => primary,
        scrollbar => surface_container_high,
        scrollbar_thumb => outline_variant,
        scrollbar_thumb_hover => primary,
        secondary => secondary_container,
        secondary_active => secondary_container,
        secondary_foreground => on_secondary_container,
        secondary_hover => hover,
        selection => primary_container,
        sidebar => surface_container_low,
        sidebar_accent => secondary_container,
        sidebar_accent_foreground => on_secondary_container,
        sidebar_border => outline_variant,
        sidebar_foreground => on_surface,
        sidebar_primary => primary,
        sidebar_primary_foreground => on_primary,
        skeleton => surface_container_high,
        slider_bar => surface_container_high,
        slider_thumb => primary,
        success => tertiary,
        success_active => tertiary_container,
        success_foreground => on_tertiary,
        success_hover => tertiary_container,
        switch => surface_container_high,
        switch_thumb => primary,
        tab => surface_container_low,
        tab_active => surface_container,
        tab_active_foreground => on_surface,
        tab_bar => surface_container_low,
        tab_bar_segmented => surface_container,
        tab_foreground => on_surface_variant,
        table => surface,
        table_active => primary_container,
        table_active_border => outline_variant,
        table_even => surface_container_low,
        table_head => surface_container,
        table_head_foreground => on_surface_variant,
        table_foot => surface_container,
        table_foot_foreground => on_surface_variant,
        table_hover => hover,
        table_row_border => outline_variant,
        title_bar => surface,
        title_bar_border => outline_variant,
        status_bar => surface,
        status_bar_border => outline_variant,
        warning => tertiary_container,
        warning_active => tertiary_container,
        warning_foreground => on_tertiary_container,
        warning_hover => hover,
        window_border => outline_variant,
    );
}
