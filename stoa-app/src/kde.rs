//! Values read from KDE's `kdeglobals` (fallback icon theme and terminal).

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

fn env_positive_f32(name: &str) -> Option<f32> {
    let raw = std::env::var(name).ok()?;
    let value = raw.trim().parse::<f32>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

pub fn qt_scale_factor() -> f32 {
    env_positive_f32("QT_SCALE_FACTOR").unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_last_value_in_the_named_section() {
        let content =
            "[General]\nTerminalApplication=konsole\n[Icons]\nTheme=breeze\nTheme=breeze-dark\n";
        assert_eq!(
            value_in(content, "Icons", "Theme").as_deref(),
            Some("breeze-dark")
        );
        assert_eq!(
            value_in(content, "General", "TerminalApplication").as_deref(),
            Some("konsole")
        );
        assert_eq!(value_in(content, "Icons", "TerminalApplication"), None);
    }
}
