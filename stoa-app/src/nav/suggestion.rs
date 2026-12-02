use std::path::{Path, PathBuf};

/// A folder completion. `completion` keeps the form the user typed
/// (`~/Do` -> `~/Documents/`), so it can be shown inline and accepted as-is.
#[derive(Clone)]
pub(crate) struct Suggestion {
    completion: String,
}

impl Suggestion {
    pub fn completion_text(&self) -> &str {
        &self.completion
    }
}

/// Folder completions for `query`, at most 10, sorted case-insensitively.
/// Blocking (one `read_dir`): call it from a background task.
pub(crate) fn suggest(query: &str, home: Option<&Path>) -> Vec<Suggestion> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let expanded = expand_home(trimmed, home);
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map(|dir| dir.join(&expanded))
            .unwrap_or(expanded)
    };

    // `base` is the part of the typed text that stays untouched.
    let (directory, prefix, base) = if trimmed.ends_with('/') {
        (absolute, String::new(), trimmed.to_owned())
    } else if trimmed == "~" {
        (absolute, String::new(), "~/".to_owned())
    } else {
        let base = trimmed
            .rfind('/')
            .map(|ix| trimmed[..=ix].to_owned())
            .unwrap_or_default();
        (
            absolute
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("/")),
            absolute
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            base,
        )
    };

    let prefix = prefix.to_lowercase();
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };

    let mut names: Vec<(String, String)> = Vec::new();
    for entry in entries.flatten() {
        // `file_type()` does not follow symlinks; fall back to metadata for those.
        let is_dir = entry
            .file_type()
            .map(|kind| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()))
            .unwrap_or(false);
        if !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        // Hide dotfolders unless the user started typing a dot.
        if lower.starts_with('.') && !prefix.starts_with('.') {
            continue;
        }
        if !prefix.is_empty() && !lower.starts_with(&prefix) {
            continue;
        }
        names.push((lower, name));
    }

    names.sort();
    names.truncate(10);
    names
        .into_iter()
        .map(|(_, name)| Suggestion {
            completion: format!("{base}{name}/"),
        })
        .collect()
}

fn expand_home(input: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return PathBuf::from(input);
    };
    if input == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(input)
}
