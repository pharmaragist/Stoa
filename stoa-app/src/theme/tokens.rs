use anyhow::{Result, bail};
use gpui::{App, FontWeight, Hsla, Rgba, px, rgb, rgba};
use gpui_component::ActiveTheme as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(Hsla);

impl Color {
    pub fn parse(input: &str) -> Result<Self> {
        let digits = input.strip_prefix('#').unwrap_or(input);
        if !matches!(digits.len(), 3 | 4 | 6 | 8)
            || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            bail!("invalid hex color: {input}");
        }
        let value = u32::from_str_radix(digits, 16)?;
        let color = match digits.len() {
            3 => {
                let red = (value >> 8) & 0xf;
                let green = (value >> 4) & 0xf;
                let blue = value & 0xf;
                rgb(((red * 17) << 16) | ((green * 17) << 8) | (blue * 17))
            }
            4 => {
                let red = (value >> 12) & 0xf;
                let green = (value >> 8) & 0xf;
                let blue = (value >> 4) & 0xf;
                let alpha = value & 0xf;
                rgba(((red * 17) << 24) | ((green * 17) << 16) | ((blue * 17) << 8) | (alpha * 17))
            }
            6 => rgb(value),
            8 => rgba(value),
            _ => unreachable!(),
        };
        Ok(Self(Hsla::from(color)))
    }

    pub fn hsla(self) -> Hsla {
        self.0
    }

    pub fn to_hex(self) -> String {
        let Rgba { r, g, b, a } = self.0.to_rgb();
        let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
        let alpha = channel(a);
        if alpha == 255 {
            format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
        } else {
            format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                channel(r),
                channel(g),
                channel(b),
                alpha
            )
        }
    }
}

impl From<Hsla> for Color {
    fn from(value: Hsla) -> Self {
        Self(value)
    }
}

impl From<Color> for Hsla {
    fn from(value: Color) -> Self {
        value.0
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

fn color(hex: &str) -> Color {
    Color::parse(hex).expect("bundled token color")
}

pub(crate) mod hex {
    pub(crate) const LIGHT_PRIMARY: &str = "#6750A4";
    pub(crate) const LIGHT_ON_PRIMARY: &str = "#FFFFFF";
    pub(crate) const LIGHT_PRIMARY_CONTAINER: &str = "#EADDFF";
    pub(crate) const LIGHT_ON_PRIMARY_CONTAINER: &str = "#21005D";
    pub(crate) const LIGHT_SURFACE_CONTAINER_HIGHEST: &str = "#E6E0E9";
    pub(crate) const LIGHT_HOVER: &str = "#E8DEF8";
    pub(crate) const LIGHT_ON_HOVER: &str = "#1D192B";
    pub(crate) const DARK_PRIMARY: &str = "#D0BCFF";
    pub(crate) const DARK_ON_PRIMARY: &str = "#381E72";
    pub(crate) const DARK_PRIMARY_CONTAINER: &str = "#4F378B";
    pub(crate) const DARK_SURFACE_CONTAINER_HIGHEST: &str = "#36343B";
    pub(crate) const DARK_HOVER: &str = "#4A4458";
    #[cfg(test)]
    pub(crate) const OVERRIDE_PRIMARY: &str = "#123456";
    #[cfg(test)]
    pub(crate) const OVERRIDE_ON_PRIMARY: &str = "#ABCDEF";
    #[cfg(test)]
    pub(crate) const OVERRIDE_SURFACE: &str = "#010203";
    #[cfg(test)]
    pub(crate) const OVERRIDE_SCRIM: &str = "#112233";
    pub(crate) const BLACK: &str = "#000000";
    #[cfg(test)]
    pub(crate) const OVERRIDE_ALPHA: &str = "#12345680";
    #[cfg(test)]
    pub(crate) const SHORT: &str = "#ABC";
    #[cfg(test)]
    pub(crate) const SHORT_EXPANDED: &str = "#AABBCC";
}

macro_rules! color_roles {
    ($($role:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct ColorRoles {
            $(pub $role: Color,)+
        }

        impl ColorRoles {
            $(pub fn $role(&self) -> Hsla { self.$role.hsla() })+

            pub fn role_names() -> &'static [&'static str] {
                &[$(stringify!($role)),+]
            }
        }

        impl ColorRoles {
            pub(crate) fn light() -> Self {
                Self {
                    primary: color(hex::LIGHT_PRIMARY),
                    on_primary: color(hex::LIGHT_ON_PRIMARY),
                    primary_container: color(hex::LIGHT_PRIMARY_CONTAINER),
                    on_primary_container: color(hex::LIGHT_ON_PRIMARY_CONTAINER),
                    secondary: color("#625B71"),
                    on_secondary: color(hex::LIGHT_ON_PRIMARY),
                    secondary_container: color(hex::LIGHT_HOVER),
                    on_secondary_container: color(hex::LIGHT_ON_HOVER),
                    tertiary: color("#7D5260"),
                    on_tertiary: color(hex::LIGHT_ON_PRIMARY),
                    tertiary_container: color("#FFD8E4"),
                    on_tertiary_container: color("#31111D"),
                    error: color("#B3261E"),
                    on_error: color(hex::LIGHT_ON_PRIMARY),
                    error_container: color("#F9DEDC"),
                    on_error_container: color("#410E0B"),
                    surface: color("#FFFBFE"),
                    surface_dim: color("#DED8E1"),
                    surface_bright: color("#FEF7FF"),
                    surface_tint: color(hex::LIGHT_PRIMARY),
                    surface_variant: color("#E7E0EC"),
                    background: color("#FEF7FF"),
                    on_background: color("#1C1B1F"),
                    on_surface: color("#1C1B1F"),
                    on_surface_variant: color("#49454F"),
                    surface_container_lowest: color("#FFFFFF"),
                    surface_container_low: color("#F7F2FA"),
                    surface_container: color("#F3EDF7"),
                    surface_container_high: color("#ECE6F0"),
                    surface_container_highest: color(hex::LIGHT_SURFACE_CONTAINER_HIGHEST),
                    outline: color("#79747E"),
                    outline_variant: color("#CAC4D0"),
                    inverse_surface: color("#322F35"),
                    inverse_on_surface: color("#F5EFF7"),
                    inverse_primary: color(hex::DARK_PRIMARY),
                    primary_fixed: color(hex::LIGHT_PRIMARY_CONTAINER),
                    primary_fixed_dim: color(hex::DARK_PRIMARY),
                    on_primary_fixed: color(hex::LIGHT_ON_PRIMARY_CONTAINER),
                    on_primary_fixed_variant: color(hex::DARK_ON_PRIMARY),
                    secondary_fixed: color(hex::LIGHT_HOVER),
                    secondary_fixed_dim: color("#CCC2DC"),
                    on_secondary_fixed: color(hex::LIGHT_ON_HOVER),
                    on_secondary_fixed_variant: color("#4A4458"),
                    tertiary_fixed: color("#FFD8E4"),
                    tertiary_fixed_dim: color("#EFB8C8"),
                    on_tertiary_fixed: color("#31111D"),
                    on_tertiary_fixed_variant: color("#633B48"),
                    shadow: color(hex::BLACK),
                    scrim: color(hex::BLACK),
                    hover: color(hex::LIGHT_HOVER),
                    on_hover: color(hex::LIGHT_ON_HOVER),
                }
            }

            pub(crate) fn dark() -> Self {
                Self {
                    primary: color(hex::DARK_PRIMARY),
                    on_primary: color(hex::DARK_ON_PRIMARY),
                    primary_container: color(hex::DARK_PRIMARY_CONTAINER),
                    on_primary_container: color(hex::LIGHT_PRIMARY_CONTAINER),
                    secondary: color("#CCC2DC"),
                    on_secondary: color("#332D41"),
                    secondary_container: color(hex::DARK_HOVER),
                    on_secondary_container: color(hex::LIGHT_HOVER),
                    tertiary: color("#EFB8C8"),
                    on_tertiary: color("#492532"),
                    tertiary_container: color("#633B48"),
                    on_tertiary_container: color("#FFD8E4"),
                    error: color("#F2B8B5"),
                    on_error: color("#601410"),
                    error_container: color("#8C1D18"),
                    on_error_container: color("#F9DEDC"),
                    surface: color("#1C1B1F"),
                    surface_dim: color("#141218"),
                    surface_bright: color("#3B383E"),
                    surface_tint: color(hex::DARK_PRIMARY),
                    surface_variant: color("#49454F"),
                    background: color("#141218"),
                    on_background: color("#E6E1E5"),
                    on_surface: color("#E6E1E5"),
                    on_surface_variant: color("#CAC4D0"),
                    surface_container_lowest: color("#0F0D13"),
                    surface_container_low: color("#1D1B20"),
                    surface_container: color("#211F26"),
                    surface_container_high: color("#2B2930"),
                    surface_container_highest: color(hex::DARK_SURFACE_CONTAINER_HIGHEST),
                    outline: color("#938F99"),
                    outline_variant: color("#49454F"),
                    inverse_surface: color("#E6E1E5"),
                    inverse_on_surface: color("#322F35"),
                    inverse_primary: color(hex::LIGHT_PRIMARY),
                    primary_fixed: color(hex::LIGHT_PRIMARY_CONTAINER),
                    primary_fixed_dim: color(hex::DARK_PRIMARY),
                    on_primary_fixed: color(hex::LIGHT_ON_PRIMARY_CONTAINER),
                    on_primary_fixed_variant: color(hex::DARK_ON_PRIMARY),
                    secondary_fixed: color(hex::LIGHT_HOVER),
                    secondary_fixed_dim: color("#CCC2DC"),
                    on_secondary_fixed: color(hex::LIGHT_ON_HOVER),
                    on_secondary_fixed_variant: color("#4A4458"),
                    tertiary_fixed: color("#FFD8E4"),
                    tertiary_fixed_dim: color("#EFB8C8"),
                    on_tertiary_fixed: color("#31111D"),
                    on_tertiary_fixed_variant: color("#633B48"),
                    shadow: color(hex::BLACK),
                    scrim: color(hex::BLACK),
                    hover: color(hex::DARK_HOVER),
                    on_hover: color(hex::LIGHT_HOVER),
                }
            }
        }
    };
}

color_roles!(
    primary,
    on_primary,
    primary_container,
    on_primary_container,
    secondary,
    on_secondary,
    secondary_container,
    on_secondary_container,
    tertiary,
    on_tertiary,
    tertiary_container,
    on_tertiary_container,
    error,
    on_error,
    error_container,
    on_error_container,
    surface,
    surface_dim,
    surface_bright,
    surface_tint,
    surface_variant,
    background,
    on_background,
    on_surface,
    on_surface_variant,
    surface_container_lowest,
    surface_container_low,
    surface_container,
    surface_container_high,
    surface_container_highest,
    outline,
    outline_variant,
    inverse_surface,
    inverse_on_surface,
    inverse_primary,
    primary_fixed,
    primary_fixed_dim,
    on_primary_fixed,
    on_primary_fixed_variant,
    secondary_fixed,
    secondary_fixed_dim,
    on_secondary_fixed,
    on_secondary_fixed_variant,
    tertiary_fixed,
    tertiary_fixed_dim,
    on_tertiary_fixed,
    on_tertiary_fixed_variant,
    shadow,
    scrim,
    hover,
    on_hover,
);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rem(pub f32);

impl Rem {
    pub fn to_pixels(self, cx: &App) -> gpui::Pixels {
        px(self.0 * cx.theme().font_size.as_f32())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub size: Rem,
    pub line_height: Rem,
    pub weight: FontWeight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeScale {
    pub display_large: TextStyle,
    pub display_medium: TextStyle,
    pub display_small: TextStyle,
    pub headline_large: TextStyle,
    pub headline_medium: TextStyle,
    pub headline_small: TextStyle,
    pub title_large: TextStyle,
    pub title_medium: TextStyle,
    pub title_small: TextStyle,
    pub body_large: TextStyle,
    pub body_medium: TextStyle,
    pub body_small: TextStyle,
    pub label_large: TextStyle,
    pub label_medium: TextStyle,
    pub label_small: TextStyle,
}

fn text_style(size: f32, line_height: f32, weight: FontWeight) -> TextStyle {
    TextStyle {
        size: Rem(size),
        line_height: Rem(line_height),
        weight,
    }
}

impl TypeScale {
    fn light() -> Self {
        Self {
            display_large: text_style(3.5625, 4., FontWeight::NORMAL),
            display_medium: text_style(2.8125, 3.25, FontWeight::NORMAL),
            display_small: text_style(2.25, 2.75, FontWeight::NORMAL),
            headline_large: text_style(2., 2.5, FontWeight::NORMAL),
            headline_medium: text_style(1.75, 2.25, FontWeight::NORMAL),
            headline_small: text_style(1.5, 2., FontWeight::NORMAL),
            title_large: text_style(1.375, 1.75, FontWeight::NORMAL),
            title_medium: text_style(1., 1.5, FontWeight::MEDIUM),
            title_small: text_style(0.875, 1.25, FontWeight::MEDIUM),
            body_large: text_style(1., 1.5, FontWeight::NORMAL),
            body_medium: text_style(0.875, 1.25, FontWeight::NORMAL),
            body_small: text_style(0.75, 1., FontWeight::NORMAL),
            label_large: text_style(0.875, 1.25, FontWeight::MEDIUM),
            label_medium: text_style(0.75, 1., FontWeight::MEDIUM),
            label_small: text_style(0.6875, 1., FontWeight::MEDIUM),
        }
    }

    fn dark() -> Self {
        Self::light()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeTokens {
    pub none: Rem,
    /// One-device-pixel border and separator width, expressed in root ems.
    pub hairline: Rem,
    pub extra_small: Rem,
    pub small: Rem,
    pub medium: Rem,
    pub large: Rem,
    pub extra_large: Rem,
    pub full: Rem,
}

impl ShapeTokens {
    fn light() -> Self {
        Self {
            none: Rem(0.),
            hairline: Rem(0.0625),
            extra_small: Rem(0.25),
            small: Rem(0.5),
            medium: Rem(0.75),
            large: Rem(1.),
            extra_large: Rem(1.75),
            full: Rem(9999.),
        }
    }

    fn dark() -> Self {
        Self::light()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpacingTokens {
    pub none: Rem,
    pub xxs: Rem,
    pub xs: Rem,
    pub sm: Rem,
    pub md: Rem,
    pub lg: Rem,
    pub xl: Rem,
    pub xxl: Rem,
}

impl SpacingTokens {
    fn light() -> Self {
        Self {
            none: Rem(0.),
            xxs: Rem(0.125),
            xs: Rem(0.25),
            sm: Rem(0.5),
            md: Rem(0.75),
            lg: Rem(1.),
            xl: Rem(1.5),
            xxl: Rem(2.),
        }
    }

    fn dark() -> Self {
        Self::light()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeMetrics {
    pub row_height: Rem,
    pub header_height: Rem,
    pub cell_padding_x: Rem,
    pub cell_padding_y: Rem,
    pub column_gap: Rem,
    pub border_width: Rem,
    pub flex_column_min_width: Rem,
    pub control_height: Rem,
    pub panel_padding: Rem,
    pub icon_size: Rem,
}

impl ThemeMetrics {
    pub fn from_tokens(set: &TokenSet) -> Self {
        let spacing = set.spacing;
        let type_scale = &set.typography;
        Self {
            row_height: Rem(type_scale.body_medium.line_height.0 + spacing.sm.0),
            header_height: Rem(type_scale.body_medium.line_height.0 + spacing.sm.0),
            cell_padding_x: spacing.sm,
            cell_padding_y: spacing.xs,
            column_gap: spacing.xs,
            border_width: set.shape.hairline,
            flex_column_min_width: Rem(spacing.xxl.0 * 4.),
            control_height: Rem(type_scale.body_medium.line_height.0 + spacing.md.0),
            panel_padding: spacing.lg,
            icon_size: type_scale.body_large.line_height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Elevation {
    pub offset_y: Rem,
    pub blur: Rem,
    pub spread: Rem,
    pub opacity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevationTokens {
    pub level0: Elevation,
    pub level1: Elevation,
    pub level2: Elevation,
    pub level3: Elevation,
    pub level4: Elevation,
    pub level5: Elevation,
}

fn elevation(offset_y: f32, blur: f32, spread: f32, opacity: f32) -> Elevation {
    Elevation {
        offset_y: Rem(offset_y),
        blur: Rem(blur),
        spread: Rem(spread),
        opacity,
    }
}

impl ElevationTokens {
    fn light() -> Self {
        Self {
            level0: elevation(0., 0., 0., 0.),
            level1: elevation(0.0625, 0.125, 0., 0.15),
            level2: elevation(0.125, 0.25, -0.125, 0.18),
            level3: elevation(0.25, 0.5, -0.25, 0.2),
            level4: elevation(0.375, 0.75, -0.25, 0.22),
            level5: elevation(0.5, 1., -0.25, 0.24),
        }
    }

    fn dark() -> Self {
        Self {
            level0: elevation(0., 0., 0., 0.),
            level1: elevation(0.0625, 0.125, 0., 0.3),
            level2: elevation(0.125, 0.25, -0.125, 0.34),
            level3: elevation(0.25, 0.5, -0.25, 0.38),
            level4: elevation(0.375, 0.75, -0.25, 0.42),
            level5: elevation(0.5, 1., -0.25, 0.46),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EasingKind {
    Emphasized,
    Standard,
    StandardAccelerate,
    StandardDecelerate,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionTokens {
    pub duration_short: u16,
    pub duration_medium: u16,
    pub duration_long: u16,
    pub easing_enter: EasingKind,
    pub easing_exit: EasingKind,
    pub distance_short: Rem,
    pub distance_medium: Rem,
}

impl MotionTokens {
    fn light() -> Self {
        Self {
            duration_short: 100,
            duration_medium: 250,
            duration_long: 400,
            easing_enter: EasingKind::Emphasized,
            easing_exit: EasingKind::StandardAccelerate,
            distance_short: Rem(0.25),
            distance_medium: Rem(0.5),
        }
    }

    fn dark() -> Self {
        Self::light()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenSet {
    pub colors: ColorRoles,
    pub typography: TypeScale,
    pub spacing: SpacingTokens,
    pub shape: ShapeTokens,
    pub elevation: ElevationTokens,
    pub motion: MotionTokens,
}

impl TokenSet {
    pub fn light() -> Self {
        Self {
            colors: ColorRoles::light(),
            typography: TypeScale::light(),
            spacing: SpacingTokens::light(),
            shape: ShapeTokens::light(),
            elevation: ElevationTokens::light(),
            motion: MotionTokens::light(),
        }
    }

    pub fn dark() -> Self {
        Self {
            colors: ColorRoles::dark(),
            typography: TypeScale::dark(),
            spacing: SpacingTokens::dark(),
            shape: ShapeTokens::dark(),
            elevation: ElevationTokens::dark(),
            motion: MotionTokens::dark(),
        }
    }

    pub fn metrics(&self) -> ThemeMetrics {
        ThemeMetrics::from_tokens(self)
    }

    pub fn hover(&self) -> Hsla {
        self.colors.hover()
    }

    pub fn on_hover(&self) -> Hsla {
        self.colors.on_hover()
    }

    pub fn surface(&self) -> Hsla {
        self.colors.surface()
    }

    pub fn on_surface(&self) -> Hsla {
        self.colors.on_surface()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenSets {
    pub light: TokenSet,
    pub dark: TokenSet,
}

impl Default for TokenSets {
    fn default() -> Self {
        Self {
            light: TokenSet::light(),
            dark: TokenSet::dark(),
        }
    }
}

impl TokenSets {
    pub fn merge(self, patch: &toml::Value) -> Result<Self> {
        let table = patch
            .as_table()
            .ok_or_else(|| anyhow::anyhow!("token overrides must be a table"))?;
        for key in table.keys() {
            if key == "mode" {
                continue;
            }
            if key != "light" && key != "dark" {
                bail!("unknown token mode: {key}");
            }
        }
        let mut light = toml::Value::try_from(&self.light)?;
        if let Some(overrides) = table.get("light") {
            merge_value(&mut light, overrides)?;
        }
        let mut dark = toml::Value::try_from(&self.dark)?;
        if let Some(overrides) = table.get("dark") {
            merge_value(&mut dark, overrides)?;
        }
        Ok(Self {
            light: light.try_into()?,
            dark: dark.try_into()?,
        })
    }
}

fn merge_value(base: &mut toml::Value, patch: &toml::Value) -> Result<()> {
    if let (Some(base_table), Some(patch_table)) = (base.as_table_mut(), patch.as_table()) {
        for (key, value) in patch_table {
            match base_table.get_mut(key) {
                Some(existing) if existing.is_table() && value.is_table() => {
                    merge_value(existing, value)?;
                }
                _ => {
                    base_table.insert(key.clone(), value.clone());
                }
            }
        }
        return Ok(());
    }
    *base = patch.clone();
    Ok(())
}

pub fn parse_token_overrides(input: &str) -> Result<TokenSets> {
    let patch: toml::Value = toml::from_str(input)?;
    TokenSets::default().merge(&patch)
}

#[cfg(test)]
mod token_integrity {
    use super::*;

    const LUCIOLE_COLOR_ROLES: &[&str] = &[
        "primary",
        "on_primary",
        "primary_container",
        "on_primary_container",
        "secondary",
        "on_secondary",
        "secondary_container",
        "on_secondary_container",
        "tertiary",
        "on_tertiary",
        "tertiary_container",
        "on_tertiary_container",
        "error",
        "on_error",
        "error_container",
        "on_error_container",
        "surface",
        "surface_dim",
        "surface_bright",
        "surface_tint",
        "surface_variant",
        "background",
        "on_background",
        "on_surface",
        "on_surface_variant",
        "surface_container_lowest",
        "surface_container_low",
        "surface_container",
        "surface_container_high",
        "surface_container_highest",
        "outline",
        "outline_variant",
        "inverse_surface",
        "inverse_on_surface",
        "inverse_primary",
        "primary_fixed",
        "primary_fixed_dim",
        "on_primary_fixed",
        "on_primary_fixed_variant",
        "secondary_fixed",
        "secondary_fixed_dim",
        "on_secondary_fixed",
        "on_secondary_fixed_variant",
        "tertiary_fixed",
        "tertiary_fixed_dim",
        "on_tertiary_fixed",
        "on_tertiary_fixed_variant",
        "shadow",
        "scrim",
        "hover",
        "on_hover",
    ];

    const TYPOGRAPHY_ROLES: &[&str] = &[
        "display_large",
        "display_medium",
        "display_small",
        "headline_large",
        "headline_medium",
        "headline_small",
        "title_large",
        "title_medium",
        "title_small",
        "body_large",
        "body_medium",
        "body_small",
        "label_large",
        "label_medium",
        "label_small",
    ];

    const SHAPE_ROLES: &[&str] = &[
        "none",
        "hairline",
        "extra_small",
        "small",
        "medium",
        "large",
        "extra_large",
        "full",
    ];

    const SPACING_ROLES: &[&str] = &["none", "xxs", "xs", "sm", "md", "lg", "xl", "xxl"];

    const ELEVATION_ROLES: &[&str] = &["level0", "level1", "level2", "level3", "level4", "level5"];

    const ELEVATION_FIELDS: &[&str] = &["offset_y", "blur", "spread", "opacity"];

    const MOTION_ROLES: &[&str] = &[
        "duration_short",
        "duration_medium",
        "duration_long",
        "easing_enter",
        "easing_exit",
        "distance_short",
        "distance_medium",
    ];

    fn sorted_keys(value: &toml::Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_table()
            .expect("token group must be a table")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn assert_keys(value: &toml::Value, expected: &[&str], label: &str) {
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(sorted_keys(value), expected, "{label}");
    }

    fn assert_finite(label: &str, values: &[f32]) {
        assert!(
            values.iter().copied().all(f32::is_finite),
            "{label} contains non-finite values: {values:?}"
        );
    }

    fn text_style_values(style: TextStyle) -> [f32; 2] {
        [style.size.0, style.line_height.0]
    }

    #[test]
    fn color_roles_match_the_luciole_vocabulary() {
        let mut names = ColorRoles::role_names().to_vec();
        names.sort_unstable();
        let mut expected = LUCIOLE_COLOR_ROLES.to_vec();
        expected.sort_unstable();
        assert_eq!(names, expected);

        let value = toml::Value::try_from(ColorRoles::light()).unwrap();
        assert_keys(&value, LUCIOLE_COLOR_ROLES, "color roles");
    }

    #[test]
    fn token_groups_have_exact_expected_fields() {
        let set = TokenSet::light();
        let value = toml::Value::try_from(&set).unwrap();
        let groups = value.as_table().unwrap();
        assert_keys(
            &value,
            &[
                "colors",
                "elevation",
                "motion",
                "shape",
                "spacing",
                "typography",
            ],
            "token set",
        );
        assert_keys(&groups["typography"], TYPOGRAPHY_ROLES, "typography");
        assert_keys(&groups["shape"], SHAPE_ROLES, "shape");
        assert_keys(&groups["spacing"], SPACING_ROLES, "spacing");
        assert_keys(&groups["elevation"], ELEVATION_ROLES, "elevation");
        assert_keys(&groups["motion"], MOTION_ROLES, "motion");

        let elevation = groups["elevation"].as_table().unwrap();
        for level in ELEVATION_ROLES {
            assert_keys(&elevation[*level], ELEVATION_FIELDS, level);
        }
    }

    #[test]
    fn bundled_numeric_tokens_are_finite() {
        for (label, set) in [("light", TokenSet::light()), ("dark", TokenSet::dark())] {
            let type_scale = &set.typography;
            let typography: Vec<f32> = [
                text_style_values(type_scale.display_large),
                text_style_values(type_scale.display_medium),
                text_style_values(type_scale.display_small),
                text_style_values(type_scale.headline_large),
                text_style_values(type_scale.headline_medium),
                text_style_values(type_scale.headline_small),
                text_style_values(type_scale.title_large),
                text_style_values(type_scale.title_medium),
                text_style_values(type_scale.title_small),
                text_style_values(type_scale.body_large),
                text_style_values(type_scale.body_medium),
                text_style_values(type_scale.body_small),
                text_style_values(type_scale.label_large),
                text_style_values(type_scale.label_medium),
                text_style_values(type_scale.label_small),
            ]
            .into_iter()
            .flatten()
            .collect();
            assert_finite(&format!("{label} typography"), &typography);

            let shape = set.shape;
            assert_finite(
                &format!("{label} shape"),
                &[
                    shape.none.0,
                    shape.hairline.0,
                    shape.extra_small.0,
                    shape.small.0,
                    shape.medium.0,
                    shape.large.0,
                    shape.extra_large.0,
                    shape.full.0,
                ],
            );

            let spacing = set.spacing;
            assert_finite(
                &format!("{label} spacing"),
                &[
                    spacing.none.0,
                    spacing.xxs.0,
                    spacing.xs.0,
                    spacing.sm.0,
                    spacing.md.0,
                    spacing.lg.0,
                    spacing.xl.0,
                    spacing.xxl.0,
                ],
            );

            let elevation = set.elevation;
            for (level, values) in [
                ("level0", elevation.level0),
                ("level1", elevation.level1),
                ("level2", elevation.level2),
                ("level3", elevation.level3),
                ("level4", elevation.level4),
                ("level5", elevation.level5),
            ] {
                assert_finite(
                    &format!("{label} elevation {level}"),
                    &[
                        values.offset_y.0,
                        values.blur.0,
                        values.spread.0,
                        values.opacity,
                    ],
                );
            }

            let motion = set.motion;
            assert_finite(
                &format!("{label} motion"),
                &[motion.distance_short.0, motion.distance_medium.0],
            );
            for duration in [
                motion.duration_short,
                motion.duration_medium,
                motion.duration_long,
            ] {
                assert!(duration > 0, "{label} motion duration must be positive");
            }

            let metrics = set.metrics();
            assert_finite(
                &format!("{label} derived metrics"),
                &[
                    metrics.row_height.0,
                    metrics.header_height.0,
                    metrics.cell_padding_x.0,
                    metrics.cell_padding_y.0,
                    metrics.column_gap.0,
                    metrics.border_width.0,
                    metrics.flex_column_min_width.0,
                    metrics.control_height.0,
                    metrics.panel_padding.0,
                    metrics.icon_size.0,
                ],
            );
        }
    }
}
