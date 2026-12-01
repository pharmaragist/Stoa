use super::tokens::{ColorRoles, EasingKind, Elevation, Rem, TextStyle, TokenSet, TokenSets};
use gpui::{App, BoxShadow, Hsla, Pixels, SharedString, point, px, rems};
use gpui_component::{
    ColorTokens, MotionTokens, RadiusTokens, SemanticThemeTokens, ShadowTokens, SpacingTokens,
    TextStyleToken, Theme, ThemeColor, ThemeMode, ThemeTokens,
};
use std::sync::OnceLock;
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

/// Installed families preferred for the two semantic type roles. The virtual
/// `.SystemUIFont` is absent: asking GPUI for it on every text run is the
/// repeated miss the startup log shows. Platform mono defaults are only tried
/// after installed families known to exist on this desktop.
const UI_FONT_CANDIDATES: &[&str] = &["Adwaita Sans", "Cantarell", "Noto Sans", "DejaVu Sans"];
const MONO_FONT_CANDIDATES: &[&str] = &[
    "Noto Sans Mono",
    "Liberation Mono",
    "Cascadia Code",
    "Adwaita Mono",
    "DejaVu Sans Mono",
];

pub fn mode(cx: &App) -> ThemeMode {
    if cx.has_global::<Theme>() {
        Theme::global(cx).mode
    } else {
        ThemeMode::Dark
    }
}

/// Put installed families on the global theme before any text is laid out.
///
/// Called once at startup and before `Theme::change`, so gpui-component's
/// font probes see explicit names and never request the missing virtual or
/// platform-default families.
pub fn resolve_fonts(cx: &mut App) {
    let (font_family, mono_font_family) = installed_font_families(cx).clone();
    if !cx.has_global::<Theme>() {
        let mut theme = Theme::default();
        theme.font_family = font_family;
        theme.mono_font_family = mono_font_family;
        cx.set_global(theme);
        return;
    }
    {
        let theme = Theme::global(cx);
        if theme.font_family == font_family && theme.mono_font_family == mono_font_family {
            return;
        }
    }
    Theme::update(cx, |theme| {
        theme.font_family = font_family.clone();
        theme.mono_font_family = mono_font_family;
    });
}

/// Enumerates system families once, not on every theme reload.
fn installed_font_families(cx: &App) -> &'static (SharedString, SharedString) {
    static FAMILIES: OnceLock<(SharedString, SharedString)> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let installed = cx.text_system().all_font_names();
        (
            first_installed(&installed, UI_FONT_CANDIDATES, "Adwaita Sans"),
            first_installed(&installed, MONO_FONT_CANDIDATES, "Noto Sans Mono"),
        )
    })
}

fn first_installed(
    installed: &[String],
    candidates: &[&'static str],
    fallback: &'static str,
) -> SharedString {
    candidates
        .iter()
        .find(|candidate| installed.iter().any(|name| name.as_str() == **candidate))
        .map(|candidate| SharedString::new_static(candidate))
        .or_else(|| {
            installed
                .first()
                .map(|name| SharedString::from(name.as_str()))
        })
        .unwrap_or_else(|| SharedString::new_static(fallback))
}

pub fn apply(cx: &mut App, sets: &TokenSets, theme_mode: ThemeMode) {
    let (font_family, mono_font_family) = installed_font_families(cx).clone();
    if cx.has_global::<Theme>() {
        // Set them before `Theme::change` so a mode switch cannot trigger
        // another lookup of a family we know is missing on this machine.
        let theme = Theme::global_mut(cx);
        theme.font_family = font_family.clone();
        theme.mono_font_family = mono_font_family.clone();
    }
    if !cx.has_global::<Theme>() || Theme::global(cx).mode != theme_mode {
        Theme::change(theme_mode, None, cx);
    }
    let set = match theme_mode {
        ThemeMode::Light => &sets.light,
        ThemeMode::Dark => &sets.dark,
    };
    let colors = set.colors;
    let to_px = rem_to_px;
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
}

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
    tokens.typography.sans = font_family.clone();
    tokens.typography.mono = mono_font_family.clone();
    let mut radius = RadiusTokens::default();
    radius.none = to_px(set.shape.none);
    radius.sm = to_px(set.shape.extra_small);
    radius.md = to_px(set.shape.medium);
    radius.lg = to_px(set.shape.large);
    radius.xl = to_px(set.shape.extra_large);
    radius.full = to_px(set.shape.full);
    tokens.radius = radius;
    tokens.spacing = spacing(set, to_px);
    tokens.typography.xs = text_style(set.typography.label_small, to_px);
    tokens.typography.sm = text_style(set.typography.body_small, to_px);
    tokens.typography.md = text_style(set.typography.body_medium, to_px);
    tokens.typography.lg = text_style(set.typography.body_large, to_px);
    tokens.typography.xl = text_style(set.typography.title_large, to_px);
    // M3 has no separate mono scale. Reuse the declared body-medium role so
    // mono text follows the same token overrides as the rest of the type scale.
    tokens.typography.mono_md = text_style(set.typography.body_medium, to_px);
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
        accent => secondary_container,
        accent_foreground => on_secondary_container,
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
        popover => surface_container_low,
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

    fn installed(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn font_roles_prefer_installed_families() {
        let installed = installed(&[
            "Adwaita Mono",
            "Noto Sans Mono",
            "Cantarell",
            "Adwaita Sans",
        ]);

        assert_eq!(
            first_installed(&installed, UI_FONT_CANDIDATES, "Adwaita Sans").as_str(),
            "Adwaita Sans"
        );
        assert_eq!(
            first_installed(&installed, MONO_FONT_CANDIDATES, "Noto Sans Mono").as_str(),
            "Noto Sans Mono"
        );
    }

    #[test]
    fn font_roles_skip_missing_candidates_without_virtual_families() {
        let installed = installed(&["DejaVu Sans", "Liberation Mono"]);

        assert_eq!(
            first_installed(&installed, UI_FONT_CANDIDATES, "Adwaita Sans").as_str(),
            "DejaVu Sans"
        );
        assert_eq!(
            first_installed(&installed, MONO_FONT_CANDIDATES, "Noto Sans Mono").as_str(),
            "Liberation Mono"
        );
    }

    #[test]
    fn font_roles_fall_back_without_a_font_database() {
        let installed = Vec::new();

        assert_eq!(
            first_installed(&installed, UI_FONT_CANDIDATES, "Adwaita Sans").as_str(),
            "Adwaita Sans"
        );
        assert_eq!(
            first_installed(&installed, MONO_FONT_CANDIDATES, "Noto Sans Mono").as_str(),
            "Noto Sans Mono"
        );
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
