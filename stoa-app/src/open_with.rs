//! XDG desktop applications that advertise support for a file's MIME type.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use freedesktop_desktop_entry::DesktopEntry;
use stoa_core::api::{Entry, EntryKind};

use crate::display;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub desktop_entry: PathBuf,
    pub icon: Option<String>,
}

struct Candidate {
    app: App,
    mimes: Vec<String>,
}

static CANDIDATES: OnceLock<Vec<Candidate>> = OnceLock::new();
static DEFAULTS: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();

/// Indexes installed applications and their default associations off the
/// foreground. The index is only read from `apps_for_entries`, which runs
/// while the context menu is built.
pub fn spawn_discovery() -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| {
        default_mimeapps();
        CANDIDATES.get_or_init(discover);
    })
}

/// Applications that can open every selected file, matched through each
/// entry's `MimeType` list. Folders are ignored. The focused file's MIME is
/// the primary type, so its default application is listed first.
pub fn apps_for_entries(entries: &[Entry], focus: Option<&Entry>) -> Vec<App> {
    let mimes = primary_mimes(entries, focus);
    if mimes.is_empty() {
        return Vec::new();
    }
    let defaults = default_mimeapps();
    CANDIDATES.get().map_or_else(Vec::new, |candidates| {
        let mut apps: Vec<App> = candidates
            .iter()
            .filter(|candidate| {
                mimes.iter().all(|mime| {
                    candidate
                        .mimes
                        .iter()
                        .any(|declared| display::mime_is_subclass(mime, declared))
                })
            })
            .map(|candidate| candidate.app.clone())
            .collect();
        let primary = mimes.first().and_then(|mime| defaults.get(mime));
        let known: HashSet<&str> = mimes
            .iter()
            .filter_map(|mime| defaults.get(mime))
            .map(String::as_str)
            .collect();
        apps.sort_by_key(|app| {
            let file = desktop_file_name(&app.desktop_entry).unwrap_or_default();
            let rank = if primary.is_some_and(|name| name.as_str() == file) {
                0
            } else if known.contains(file) {
                1
            } else {
                2
            };
            (rank, app.name.to_lowercase())
        });
        apps
    })
}

/// Every installed application, name-sorted. Used by the chooser's
/// "other application" mode, which is not limited to MIME declarations.
pub fn all_apps() -> Vec<App> {
    CANDIDATES.get().map_or_else(Vec::new, |candidates| {
        let mut apps: Vec<App> = candidates.iter().map(|c| c.app.clone()).collect();
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps
    })
}

/// Desktop display name of the default application for `mime`, if any.
pub fn default_app_name(mime: &str) -> Option<String> {
    let defaults = defaults_store()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let desktop = defaults.get(mime)?;
    let file = Path::new(desktop).file_name()?;
    CANDIDATES.get()?.iter().find_map(|candidate| {
        (candidate.app.desktop_entry.file_name() == Some(file)).then(|| candidate.app.name.clone())
    })
}

/// Puts the MIME-matching applications first and appends every other
/// installed application, without duplicates by desktop file.
pub fn apps_with_all(primary: Vec<App>) -> Vec<App> {
    let mut seen: HashSet<PathBuf> = primary
        .iter()
        .map(|app| app.desktop_entry.clone())
        .collect();
    let mut apps = primary;
    apps.extend(
        all_apps()
            .into_iter()
            .filter(|app| seen.insert(app.desktop_entry.clone())),
    );
    apps
}

/// The desktop file name to store as the default application for `mime`.
pub fn desktop_file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(OsStr::to_str)
}

/// Writes a default association for `mime` into the user's `mimeapps.list`.
/// The new application is prepended so existing fallback associations stay.
pub fn set_default(mime: &str, desktop_entry: &Path) -> io::Result<()> {
    let Some(desktop_file) = desktop_file_name(desktop_entry) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "desktop entry has no file name",
        ));
    };
    let path = user_mimeapps_path()?;
    let text = fs::read_to_string(&path).unwrap_or_default();
    let merged = merge_default(&text, mime, desktop_file);
    write_atomic(&path, merged.as_bytes())?;
    defaults_store()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(mime.to_owned(), desktop_file.to_owned());
    Ok(())
}

fn primary_mimes(entries: &[Entry], focus: Option<&Entry>) -> Vec<String> {
    let mut mimes = Vec::new();
    for entry in focus.into_iter().chain(entries) {
        let mime = if entry.kind == EntryKind::Directory {
            "inode/directory".to_owned()
        } else {
            let Some(mime) = display::mime_from_name(&entry.path) else {
                continue;
            };
            mime
        };
        if !mimes.contains(&mime) {
            mimes.push(mime);
        }
    }
    mimes
}

fn discover() -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for directory in application_dirs() {
        let Ok(read) = std::fs::read_dir(directory) else {
            continue;
        };
        for path in read.flatten().map(|entry| entry.path()) {
            if path.extension().and_then(OsStr::to_str) != Some("desktop") {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };
            if !seen.insert(file_name.to_os_string()) {
                continue;
            }
            let Ok(entry) = DesktopEntry::from_path(&path, None::<&[&str]>) else {
                continue;
            };
            if entry.type_() != Some("Application") || entry.hidden() || entry.no_display() {
                continue;
            }
            // Applications without declared MIME types still appear in the
            // chooser's "other application" list, so keep them.
            let mimes: Vec<String> = entry
                .mime_type()
                .map(|mimes| mimes.into_iter().map(str::to_owned).collect())
                .unwrap_or_default();
            let Some(name) = entry.name(&[] as &[&str]) else {
                continue;
            };
            candidates.push(Candidate {
                app: App {
                    name: name.into_owned(),
                    desktop_entry: path,
                    icon: entry.icon().map(str::to_owned),
                },
                mimes,
            });
        }
    }
    candidates
}

/// Default applications by MIME type. Read once off the foreground and kept
/// in sync whenever Stoa writes a new default.
fn defaults_store() -> &'static RwLock<HashMap<String, String>> {
    DEFAULTS.get_or_init(|| RwLock::new(read_defaults()))
}

fn default_mimeapps() -> HashMap<String, String> {
    defaults_store()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn read_defaults() -> HashMap<String, String> {
    let mut defaults = HashMap::new();
    for path in mimeapps_paths() {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for (mime, app) in parse_defaults(&text) {
            defaults.entry(mime).or_insert(app);
        }
    }
    defaults
}

fn parse_defaults(text: &str) -> Vec<(String, String)> {
    let mut defaults = Vec::new();
    let mut in_defaults = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_defaults = trimmed == "[Default Applications]";
            continue;
        }
        if !in_defaults {
            continue;
        }
        let Some((mime, value)) = trimmed.split_once('=') else {
            continue;
        };
        let mime = mime.trim();
        let Some(app) = value.split(';').map(str::trim).find(|app| !app.is_empty()) else {
            continue;
        };
        let app = Path::new(app)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(app);
        defaults.push((mime.to_owned(), app.to_owned()));
    }
    defaults
}

fn merge_default(text: &str, mime: &str, desktop_file: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut start = None;
    let mut end = lines.len();
    let mut in_defaults = false;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_defaults {
                end = index;
                break;
            }
            in_defaults = trimmed == "[Default Applications]";
            if in_defaults {
                start = Some(index);
            }
        }
    }
    let Some(start) = start else {
        let mut result = text.to_owned();
        if !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
        result.push_str("[Default Applications]\n");
        result.push_str(mime);
        result.push('=');
        result.push_str(desktop_file);
        result.push_str(";\n");
        return result;
    };
    let key = (start + 1..end).find(|index| {
        lines[*index]
            .split_once('=')
            .is_some_and(|(name, _)| name.trim() == mime)
    });
    if let Some(index) = key {
        let existing = lines[index].split_once('=').map_or("", |(_, value)| value);
        let mut values: Vec<&str> = existing
            .split(';')
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != desktop_file)
            .collect();
        values.insert(0, desktop_file);
        lines[index] = format!("{mime}={};", values.join(";"));
    } else {
        lines.insert(end, format!("{mime}={desktop_file};"));
    }
    let mut result = lines.join("\n");
    result.push('\n');
    result
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

fn mimeapps_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(path) = user_mimeapps_path() {
        paths.push(path);
    }
    let config_dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".to_owned());
    paths.extend(
        config_dirs
            .split(':')
            .filter(|path| !path.is_empty())
            .map(|path| PathBuf::from(path).join("mimeapps.list")),
    );
    for data_dir in data_dirs() {
        paths.push(data_dir.join("applications").join("mimeapps.list"));
    }
    paths
}

fn user_mimeapps_path() -> io::Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| dir.join("mimeapps.list"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config directory"))
}

fn application_dirs() -> Vec<PathBuf> {
    data_dirs()
        .into_iter()
        .map(|directory| directory.join("applications"))
        .collect()
}

fn data_dirs() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(dirs::data_dir);
    if let Some(data_home) = data_home {
        directories.push(data_home);
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
    directories.extend(
        data_dirs
            .split(':')
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    );
    directories
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_only_the_default_section() {
        let text = "[Added Associations]\ntext/plain=added.desktop;\n\
                    [Default Applications]\ntext/plain=first.desktop;second.desktop;\n\
                    image/png=image.desktop\n";
        assert_eq!(
            parse_defaults(text),
            [
                ("text/plain".to_owned(), "first.desktop".to_owned()),
                ("image/png".to_owned(), "image.desktop".to_owned()),
            ]
        );
    }

    #[test]
    fn merge_prepends_and_dedupes_the_default() {
        let text = "[Default Applications]\ntext/plain=second.desktop;\n";
        let merged = merge_default(text, "text/plain", "first.desktop");
        assert_eq!(
            merged,
            "[Default Applications]\ntext/plain=first.desktop;second.desktop;\n"
        );

        let merged = merge_default(&merged, "text/plain", "second.desktop");
        assert_eq!(
            merged,
            "[Default Applications]\ntext/plain=second.desktop;first.desktop;\n"
        );
    }

    #[test]
    fn merge_adds_a_missing_section_and_key() {
        let merged = merge_default(
            "[Added Associations]\ntext/plain=a.desktop;\n",
            "image/png",
            "b.desktop",
        );
        assert_eq!(
            merged,
            "[Added Associations]\ntext/plain=a.desktop;\n[Default Applications]\nimage/png=b.desktop;\n"
        );
    }
}
