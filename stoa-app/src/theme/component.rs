use super::tokens::{ColorRoles, EasingKind, Elevation, Rem, TextStyle, TokenSet, TokenSets};
use gpui::{App, BoxShadow, Hsla, Pixels, SharedString, Window, point, px, rems};
use gpui_component::{
    ColorTokens, MotionTokens, RadiusTokens, SemanticThemeTokens, ShadowTokens, SpacingTokens,
    TextStyleToken, Theme, ThemeColor, ThemeMode, ThemeTokens,
};
use std::time::Duration;

/// Token `Rem` values are authored against gpui-component's 16px root.
///
/// `Theme::font_size` is an output of `apply` (via `typography.md`), so using it
/// as the conversion basis would feed the previous result back into the next
/// reload and shrink every token a little more each time.
const ROOT_FONT_SIZE: Pixels = px(16.);

/// Borders and separators share the same subdued outline ink. This is the
/// opacity Stoa's sidebar dividers already used, promoted to the semantic
/// token layer so gpui-component edges match custom views.
const BORDER_OPACITY: f32 = 0.5;

/// Focus stays visible but no longer draws gpui-component's 3px halo. The
/// framework's clipped-friendly path paints a 1px line in this themed ink.
const FOCUS_OPACITY: f32 = 0.65;

pub fn mode(cx: &App) -> ThemeMode {
    if cx.has_global::<Theme>() {
        Theme::global(cx).mode
    } else {
        ThemeMode::Dark
    }
}

/// The desktop's configured families: KDE's `[General] font` for UI text and
/// `[General] fixed` for monospace. Stoa deliberately keeps no candidate
/// list of its own, so the file manager always reads like the rest of the
/// session.
fn kde_fonts() -> Option<(SharedString, SharedString, Pixels)> {
    let (family, size) = crate::kde::font()?;
    let mono = crate::kde::fixed_font().unwrap_or_else(|| family.clone());
    Some((SharedString::from(family), SharedString::from(mono), px(size)))
}

/// Put the KDE families on the global theme before any text is laid out.
///
/// Called once at startup and before `Theme::change`, so gpui-component's
/// font probes see explicit names and never request the missing virtual or
/// platform-default families.
pub fn resolve_fonts(cx: &mut App) {
    let Some((font_family, mono_font_family, size)) = kde_fonts() else {
        return;
    };
    if !cx.has_global::<Theme>() {
        let mut theme = Theme::default();
        theme.font_family = font_family;
        theme.mono_font_family = mono_font_family;
        theme.font_size = size;
        cx.set_global(theme);
        return;
    }
    {
        let theme = Theme::global(cx);
        if theme.font_family == font_family
            && theme.mono_font_family == mono_font_family
            && theme.font_size == size
        {
            return;
        }
    }
    Theme::update(cx, |theme| {
        theme.font_family = font_family.clone();
        theme.mono_font_family = mono_font_family;
        theme.font_size = size;
    });
}

/// Apply a live `kdeglobals` font change, keeping UI and monospace families
/// and the type scale in step with the configured values.
pub fn apply_kde_font(cx: &mut App, font: Option<(String, f32)>) {
    let Some((family, size)) = font else {
        return;
    };
    let family = SharedString::from(family);
    let mono = crate::kde::fixed_font()
        .map(SharedString::from)
        .unwrap_or_else(|| family.clone());
    let size = px(size);
    let Some(state) = cx.try_global::<crate::theme::ThemeState>() else {
        return;
    };
    let sets = state.sets.clone();
    let set = match state.mode {
        ThemeMode::Light => &sets.light,
        ThemeMode::Dark => &sets.dark,
    };
    let root = type_root(set);
    let mut tokens = state.semantic.clone();
    if tokens.typography.sans == family
        && tokens.typography.mono == mono
        && Theme::global(cx).font_size == size
    {
        return;
    }
    apply_typography(&mut tokens, set, root, &family, &mono);
    cx.global_mut::<crate::theme::ThemeState>().semantic = tokens.clone();
    Theme::update(cx, |theme| {
        theme.font_family = family;
        theme.mono_font_family = mono;
        theme.font_size = size;
        theme.apply_semantic_tokens(&tokens);
    });
    sync_all_windows_rem_size(cx, root);
    cx.refresh_windows();
}

/// KDE's configured font size is the size of the body-medium role. Solving
/// for the rem root keeps the rest of the M3 type scale proportional while
/// matching the desktop's actual text size and Qt app scaling. Layout spacing
/// stays on the fixed 16 px root (scaled only by `QT_SCALE_FACTOR`), so a
/// font-only change never moves the grid.
fn type_root(set: &TokenSet) -> Pixels {
    let scale = crate::kde::qt_scale_factor();
    let base = ROOT_FONT_SIZE.as_f32() * scale;
    let Some((_, size)) = crate::kde::font() else {
        return px(base);
    };
    let medium = set.typography.body_medium.size.0;
    if medium > 0.0 {
        px((size / medium).max(base))
    } else {
        px(base)
    }
}

pub fn type_root_px(cx: &App) -> Pixels {
    cx.try_global::<crate::theme::ThemeState>()
        .map(|state| type_root(state.tokens()))
        .unwrap_or_else(|| px(ROOT_FONT_SIZE.as_f32() * crate::kde::qt_scale_factor()))
}

pub fn sync_window_rem_size(window: &mut Window, cx: &App) {
    let root = type_root_px(cx);
    if window.rem_size() != root {
        window.set_rem_size(root);
    }
}

fn sync_all_windows_rem_size(cx: &mut App, root: Pixels) {
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| {
            if window.rem_size() != root {
                window.set_rem_size(root);
            }
        });
    }
}

pub fn apply(cx: &mut App, sets: &TokenSets, theme_mode: ThemeMode) -> SemanticThemeTokens {
    let configured = kde_fonts();
    if let Some((font_family, mono_font_family, _)) = &configured {
        if cx.has_global::<Theme>() {
            // Set them before `Theme::change` so a mode switch cannot trigger
            // another lookup of a family we know is missing on this machine.
            let theme = Theme::global_mut(cx);
            theme.font_family = font_family.clone();
            theme.mono_font_family = mono_font_family.clone();
        }
    }
    if !cx.has_global::<Theme>() || Theme::global(cx).mode != theme_mode {
        Theme::change(theme_mode, None, cx);
    }
    let (font_family, mono_font_family) = match configured {
        Some((font_family, mono_font_family, _)) => (font_family, mono_font_family),
        None => {
            // No KDE font configured: keep whatever the framework selected
            // rather than substituting Stoa's own candidates.
            let theme = Theme::global(cx);
            (theme.font_family.clone(), theme.mono_font_family.clone())
        }
    };
    let set = match theme_mode {
        ThemeMode::Light => &sets.light,
        ThemeMode::Dark => &sets.dark,
    };
    let colors = set.colors;
    let scale = crate::kde::qt_scale_factor();
    let to_px = |value: Rem| px(value.0 * ROOT_FONT_SIZE.as_f32() * scale);
    let semantic = semantic_tokens(set, &to_px, &font_family, &mono_font_family);
    let scrim = colors.scrim().alpha(0.5);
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
        // gpui-component's own controls size their corners from these two
        // fields rather than the semantic radius tokens. Keep them on the same
        // M3 scale as the rest of Stoa: small for controls, extra-large for
        // dialogs, notifications and other elevated surfaces.
        theme.radius = to_px(set.shape.small);
        theme.radius_lg = to_px(set.shape.extra_large);
        theme.window_radius = to_px(set.shape.none);
        // The framework's default ring is a 3px halo outside the element. Stoa
        // uses the same 1px hairline as every other edge, in the themed ring
        // ink, so focus reads as part of the palette instead of a separate mark.
        theme.focus_ring = false;
        // gpui-component derives custom-button backgrounds from this role. A
        // shadow color paints them black, so keep it a transparent surface.
        theme.transparent = colors.surface().alpha(0.0);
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
    sync_all_windows_rem_size(cx, type_root(set));
    semantic
}

pub fn set_reduced_motion(cx: &mut App, reduced: bool) {
    let Some(state) = cx.try_global::<crate::theme::ThemeState>() else {
        return;
    };
    let set = state.tokens().clone();
    let defaults = MotionTokens::default();
    let (duration_short, duration_medium, duration_long) = if reduced {
        (Duration::ZERO, Duration::ZERO, Duration::ZERO)
    } else {
        (
            Duration::from_millis(u64::from(set.motion.duration_short)),
            Duration::from_millis(u64::from(set.motion.duration_medium)),
            Duration::from_millis(u64::from(set.motion.duration_long)),
        )
    };
    let distance_short = if reduced {
        rems(0.)
    } else {
        rems(set.motion.distance_short.0)
    };
    let distance_medium = if reduced {
        rems(0.)
    } else {
        rems(set.motion.distance_medium.0)
    };
    let spring_move = if reduced {
        gpui_base::Spring::new(Duration::ZERO)
    } else {
        defaults.spring_move
    };
    Theme::update(cx, |theme| {
        theme.motion.duration_fast = duration_short;
        theme.motion.duration_normal = duration_medium;
        theme.motion.duration_slow = duration_long;
        theme.motion.distance_short = distance_short;
        theme.motion.distance_medium = distance_medium;
        theme.motion.spring_move = spring_move;
    });
}

#[cfg(test)]
fn rem_to_px(value: Rem) -> Pixels {
    px(value.0 * ROOT_FONT_SIZE.as_f32())
}

fn semantic_tokens(
    set: &TokenSet,
    to_px: &impl Fn(Rem) -> Pixels,
    font_family: &SharedString,
    mono_font_family: &SharedString,
) -> SemanticThemeTokens {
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
    tokens.spacing = spacing(set, to_px);
    apply_typography(
        &mut tokens,
        set,
        type_root(set),
        font_family,
        mono_font_family,
    );
    tokens.shadow = elevations(set, to_px);
    tokens
}

fn apply_typography(
    tokens: &mut SemanticThemeTokens,
    set: &TokenSet,
    root: Pixels,
    font_family: &SharedString,
    mono_font_family: &SharedString,
) {
    let px = |style: TextStyle| {
        let mut token = TextStyleToken::default();
        token.size = px(style.size.0 * root.as_f32());
        token.line_height = px(style.line_height.0 * root.as_f32());
        token.weight = style.weight;
        token
    };
    tokens.typography.sans = font_family.clone();
    tokens.typography.mono = mono_font_family.clone();
    tokens.typography.xs = px(set.typography.label_small);
    tokens.typography.sm = px(set.typography.body_small);
    tokens.typography.md = px(set.typography.body_medium);
    tokens.typography.lg = px(set.typography.body_large);
    tokens.typography.xl = px(set.typography.title_large);
    // M3 has no separate mono scale. Reuse body-medium so mono text follows
    // the same token overrides as the rest of the type scale.
    tokens.typography.mono_md = px(set.typography.body_medium);
}

fn spacing(set: &TokenSet, to_px: &impl Fn(Rem) -> Pixels) -> SpacingTokens {
    let values = set.spacing;
    let mut tokens = SpacingTokens::default();
    tokens.hairline = to_px(set.shape.hairline);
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
    elevation_shadows(
        set.colors.shadow(),
        [
            set.elevation.level1,
            set.elevation.level2,
            set.elevation.level3,
        ],
        to_px,
    )
}

fn elevation_shadows(
    color: Hsla,
    levels: impl IntoIterator<Item = Elevation>,
    to_px: &impl Fn(Rem) -> Pixels,
) -> ShadowTokens {
    let mut tokens = ShadowTokens::default();
    let mut shadows = levels.into_iter().map(|level| BoxShadow {
        color: color.alpha(level.opacity),
        offset: point(px(0.), to_px(level.offset_y)),
        blur_radius: to_px(level.blur),
        spread_radius: to_px(level.spread),
        inset: false,
    });
    // A shorter level list produces empty tiers instead of an out-of-bounds
    // slice, so a malformed token override cannot panic theme installation.
    tokens.sm = shadows.next().into_iter().collect();
    tokens.md = shadows.next().into_iter().collect();
    tokens.lg = shadows.next().into_iter().collect();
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
    tokens.border = subdued_border(colors);
    tokens.input = subdued_border(colors);
    tokens.ring = colors.primary().alpha(FOCUS_OPACITY);
    tokens.selection = colors.primary_container();
    tokens
}

fn subdued_border(roles: ColorRoles) -> Hsla {
    roles.outline_variant().alpha(BORDER_OPACITY)
}

fn map_component_colors(colors: &mut ThemeColor, roles: ColorRoles) {
    macro_rules! map {
        ($($field:ident => $role:ident),+ $(,)?) => {
            $(colors.$field = roles.$role();)+
        };
    }
    map!(
        // State layers are neutral ink on the current container, not a second
        // lavender surface. Selected menu rows and list hovers read as a
        // pressed layer instead of a separate accent block.
        accent => surface_container_highest,
        accent_foreground => on_surface,
        accordion => surface_container_low,
        background => surface,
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
        drop_target => primary_container,
        foreground => on_surface,
        info => primary_container,
        info_active => primary_container,
        info_foreground => on_primary_container,
        info_hover => hover,
        link => primary,
        link_active => primary,
        link_hover => primary,
        list => surface,
        list_active => primary_container,
        list_even => surface_container_low,
        list_head => surface_container,
        list_hover => hover,
        list_highlight_foreground => on_primary_container,
        muted => surface_container_high,
        muted_foreground => on_surface_variant,
        popover => surface_container,
        popover_foreground => on_surface,
        primary => primary,
        primary_active => primary,
        primary_foreground => on_primary,
        primary_hover => primary,
        progress_bar => primary,
        scrollbar => surface_container_high,
        scrollbar_thumb_hover => primary,
        secondary => secondary_container,
        secondary_active => secondary_container,
        secondary_foreground => on_secondary_container,
        secondary_hover => hover,
        selection => primary_container,
        sidebar => surface_container_low,
        sidebar_accent => secondary_container,
        sidebar_accent_foreground => on_secondary_container,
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
        table_even => surface_container_low,
        table_head => surface_container,
        table_head_foreground => on_surface_variant,
        table_foot => surface_container,
        table_foot_foreground => on_surface_variant,
        table_hover => hover,
        title_bar => surface,
        status_bar => surface,
        warning => tertiary_container,
        warning_active => tertiary_container,
        warning_foreground => on_tertiary_container,
        warning_hover => hover,
    );
    let border = subdued_border(roles);
    colors.border = border;
    colors.drag_border = border;
    colors.input = border;
    colors.list_active_border = border;
    colors.scrollbar_thumb = border;
    colors.sidebar_border = border;
    colors.table_active_border = border;
    colors.table_row_border = border;
    colors.title_bar_border = border;
    colors.status_bar_border = border;
    colors.window_border = border;
    colors.ring = roles.primary().alpha(FOCUS_OPACITY);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> (SharedString, SharedString) {
        (
            SharedString::from("Adwaita Sans"),
            SharedString::from("Noto Sans Mono"),
        )
    }

    #[test]
    fn rem_conversion_uses_a_fixed_root() {
        assert_eq!(rem_to_px(Rem(1.)), px(16.));
        assert_eq!(rem_to_px(Rem(0.875)), px(14.));
    }

    #[test]
    fn semantic_tokens_keep_resolved_font_families() {
        let (sans, mono) = fonts();
        let tokens = semantic_tokens(&TokenSet::light(), &rem_to_px, &sans, &mono);

        assert_eq!(tokens.typography.sans, sans);
        assert_eq!(tokens.typography.mono, mono);
        assert_ne!(tokens.typography.sans.as_str(), ".SystemUIFont");
    }

    #[test]
    fn semantic_tokens_map_colors_from_roles() {
        let set = TokenSet::dark();
        let (sans, mono) = fonts();
        let tokens = semantic_tokens(&set, &rem_to_px, &sans, &mono);

        assert_eq!(tokens.colors.background, set.colors.surface());
        assert_eq!(tokens.colors.foreground, set.colors.on_surface());
        assert_eq!(tokens.colors.primary, set.colors.primary());
        assert_eq!(tokens.colors.destructive, set.colors.error());
        assert_eq!(tokens.colors.selection, set.colors.primary_container());
    }

    #[test]
    fn mono_md_uses_the_declared_body_medium_role() {
        let set = TokenSet::dark();
        let (sans, mono) = fonts();
        let tokens = semantic_tokens(&set, &rem_to_px, &sans, &mono);

        assert_eq!(tokens.typography.mono_md.size, tokens.typography.md.size);
        assert_eq!(
            tokens.typography.mono_md.line_height,
            tokens.typography.md.line_height
        );
        assert_eq!(
            tokens.typography.mono_md.weight,
            tokens.typography.md.weight
        );
    }

    #[test]
    fn elevation_shadows_map_all_three_levels() {
        let set = TokenSet::light();
        let tokens = elevations(&set, &rem_to_px);

        assert_eq!(tokens.sm.len(), 1);
        assert_eq!(tokens.md.len(), 1);
        assert_eq!(tokens.lg.len(), 1);
        assert_eq!(
            tokens.md[0].color,
            set.colors.shadow().alpha(set.elevation.level2.opacity)
        );
    }

    #[test]
    fn elevation_shadows_tolerate_missing_levels() {
        let set = TokenSet::light();
        let color = set.colors.shadow();

        let empty = elevation_shadows(color, std::iter::empty::<Elevation>(), &rem_to_px);
        assert!(empty.sm.is_empty());
        assert!(empty.md.is_empty());
        assert!(empty.lg.is_empty());

        let partial = elevation_shadows(color, [set.elevation.level1], &rem_to_px);
        assert_eq!(partial.sm.len(), 1);
        assert!(partial.md.is_empty());
        assert!(partial.lg.is_empty());
    }

    #[test]
    fn borders_share_one_subdued_ink_and_hairline() {
        let set = TokenSet::dark();
        let (sans, mono) = fonts();
        let tokens = semantic_tokens(&set, &rem_to_px, &sans, &mono);
        let expected = set.colors.outline_variant().alpha(BORDER_OPACITY);

        assert_eq!(tokens.colors.border, expected);
        assert_eq!(tokens.spacing.hairline, px(1.));
        assert_eq!(
            tokens.colors.ring,
            set.colors.primary().alpha(FOCUS_OPACITY)
        );

        let mut mapped = *ThemeColor::dark();
        map_component_colors(&mut mapped, set.colors);
        for color in [
            mapped.border,
            mapped.drag_border,
            mapped.input,
            mapped.list_active_border,
            mapped.scrollbar_thumb,
            mapped.sidebar_border,
            mapped.table_active_border,
            mapped.table_row_border,
            mapped.title_bar_border,
            mapped.status_bar_border,
            mapped.window_border,
        ] {
            assert_eq!(color, expected);
        }
        assert_eq!(mapped.ring, tokens.colors.ring);
    }
}
