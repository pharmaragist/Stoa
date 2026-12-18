//! Values read from KDE's `kdeglobals`, shared by the icon and font layers.
//!
//! Both layers follow the live file: the icon watcher calls back into the
//! theme when it changes, so a KDE settings change updates icons and type
//! together without Stoa keeping its own copies.

use std::fs;
use std::path::PathBuf;

pub fn path() -> Option<PathBuf> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
    Some(config_dir.join("kdeglobals"))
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

/// KDE font family and its pixel size. `font=Family,10,-1,...` stores point
/// size second and pixel size third; a positive pixel size wins.
pub fn font() -> Option<(String, f32)> {
    font_in(&content()?)
}

fn font_in(content: &str) -> Option<(String, f32)> {
    let raw = value_in(content, "General", "font")?;
    let mut fields = raw.split(',');
    let family = fields.next()?.trim();
    let points = fields.next().and_then(|v| v.trim().parse::<f32>().ok());
    let pixels = fields.next().and_then(|v| v.trim().parse::<f32>().ok());
    if family.is_empty() {
        return None;
    }
    let size = match pixels {
        Some(px) if px > 0.0 => px,
        _ => points.map(|points| points * 96.0 / 72.0)?,
    };
    Some((family.to_owned(), size.clamp(8.0, 32.0)))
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
            font_in(content),
            Some(("ZedMono NF".to_owned(), 10.0 * 96.0 / 72.0))
        );

        let pixels = "[General]\nfont=Noto Sans,10,15,-1,5,50,0,0,0,0,0\n";
        assert_eq!(font_in(pixels), Some(("Noto Sans".to_owned(), 15.0)));
    }

    #[test]
    fn parses_kde_fixed_font_family() {
        let content =
            "[General]\nfont=ZedMono NF,10,-1,5\nfixed=Noto Sans Mono,10,-1,5\n";
        assert_eq!(fixed_font_in(content).as_deref(), Some("Noto Sans Mono"));
        assert_eq!(fixed_font_in("[General]\nfixed=\n"), None);
    }
}
