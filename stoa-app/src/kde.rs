//! Values read from KDE's `kdeglobals`, shared by the icon and font layers.
//!
//! Both layers follow the live file: the icon watcher calls back into the
//! theme when it changes, so a KDE settings change updates icons and type
//! together without Stoa keeping its own copies.

use std::fs;
use std::path::PathBuf;

fn config_file(name: &str) -> Option<PathBuf> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
    Some(config_dir.join(name))
}

pub fn path() -> Option<PathBuf> {
    config_file("kdeglobals")
}

pub fn content() -> Option<String> {
    fs::read_to_string(path()?).ok()
}

/// The last non-empty `key=` in `[section]`, matching how KDE resolves its
/// own group values.
pub fn value(section: &str, key: &str) -> Option<String> {
    value_in(&content()?, section, key)
}

fn value_in(content: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    let mut found = None;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == format!("[{section}]");
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(rest) = line.strip_prefix(key)
            && let Some(value) = rest.strip_prefix('=')
        {
            let value = value.trim();
            if !value.is_empty() {
                found = Some(value.to_owned());
            }
        }
    }
    found
}

const DEFAULT_DPI: f32 = 96.0;

fn env_positive_f32(name: &str) -> Option<f32> {
    let raw = std::env::var(name).ok()?;
    let value = raw.trim().parse::<f32>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

fn kcmfonts_dpi() -> Option<f32> {
    let content = fs::read_to_string(config_file("kcmfonts")?).ok()?;
    let value = value_in(&content, "General", "forceFontDPI")?
        .parse::<f32>()
        .ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

pub fn font_dpi() -> f32 {
    env_positive_f32("QT_FONT_DPI")
        .or_else(kcmfonts_dpi)
        .unwrap_or(DEFAULT_DPI)
}

pub fn qt_scale_factor() -> f32 {
    env_positive_f32("QT_SCALE_FACTOR").unwrap_or(1.0)
}

/// KDE font family and its pixel size, respecting `QT_FONT_DPI`, KDE's
/// `forceFontDPI`, and `QT_SCALE_FACTOR`. `font=Family,10,-1,...` stores
/// point size second and pixel size third; a positive pixel size wins.
pub fn font() -> Option<(String, f32)> {
    font_in(&content()?, font_dpi(), qt_scale_factor())
}

fn font_in(content: &str, dpi: f32, scale: f32) -> Option<(String, f32)> {
    let raw = value_in(content, "General", "font")?;
    let mut fields = raw.split(',');
    let family = fields.next()?.trim();
    let points = fields.next().and_then(|v| v.trim().parse::<f32>().ok());
    let pixels = fields.next().and_then(|v| v.trim().parse::<f32>().ok());
    if family.is_empty() {
        return None;
    }
    let size = match pixels {
        Some(px) if px > 0.0 => px * scale,
        _ => points.map(|points| points * dpi / 72.0 * scale)?,
    };
    Some((family.to_owned(), size.clamp(8.0, 64.0)))
}

/// KDE's configured fixed-width family, shared by the monospace type role
/// instead of Stoa picking its own mono candidate list.
pub fn fixed_font() -> Option<String> {
    fixed_font_in(&content()?)
}

fn fixed_font_in(content: &str) -> Option<String> {
    let raw = value_in(content, "General", "fixed")?;
    let family = raw.split(',').next()?.trim();
    (!family.is_empty()).then(|| family.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_last_value_in_the_named_section() {
        let content =
            "[General]\nfont=Noto Sans,10,-1,5\n[Icons]\nTheme=breeze\nTheme=breeze-dark\n";
        assert_eq!(
            value_in(content, "Icons", "Theme").as_deref(),
            Some("breeze-dark")
        );
        assert_eq!(
            value_in(content, "General", "font").as_deref(),
            Some("Noto Sans,10,-1,5")
        );
        assert_eq!(value_in(content, "Icons", "font"), None);
    }

    #[test]
    fn parses_kde_ui_font_family_and_size() {
        let content = "[General]\nfont=ZedMono NF,10,-1,5,50,0,0,0,0,0\n";
        assert_eq!(
            font_in(content, 96.0, 1.0),
            Some(("ZedMono NF".to_owned(), 10.0 * 96.0 / 72.0))
        );
        assert_eq!(
            font_in(content, 120.0, 1.0),
            Some(("ZedMono NF".to_owned(), 10.0 * 120.0 / 72.0))
        );
        assert_eq!(
            font_in(content, 96.0, 1.5),
            Some(("ZedMono NF".to_owned(), 10.0 * 96.0 / 72.0 * 1.5))
        );

        let pixels = "[General]\nfont=Noto Sans,10,15,-1,5,50,0,0,0,0,0\n";
        assert_eq!(
            font_in(pixels, 96.0, 1.0),
            Some(("Noto Sans".to_owned(), 15.0))
        );
        assert_eq!(
            font_in(pixels, 96.0, 1.5),
            Some(("Noto Sans".to_owned(), 22.5))
        );
    }

    #[test]
    fn parses_kde_fixed_font_family() {
        let content =
            "[General]\nfont=ZedMono NF,10,-1,5\nfixed=Noto Sans Mono,10,-1,5\n";
        assert_eq!(fixed_font_in(content).as_deref(), Some("Noto Sans Mono"));
        assert_eq!(fixed_font_in("[General]\nfixed=\n"), None);
    }
}
