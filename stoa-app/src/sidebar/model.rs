use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysinfo::Disks;

use crate::pathcode;

const NETWORK_FS: [&str; 6] = ["nfs", "cifs", "smb", "sshfs", "fuse.sshfs", "davfs"];

const PSEUDO_FS: [&str; 26] = [
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "tmpfs",
    "ramfs",
    "overlay",
    "squashfs",
    "securityfs",
    "debugfs",
    "tracefs",
    "mqueue",
    "hugetlbfs",
    "bpf",
    "pstore",
    "fusectl",
    "fuse.gvfsd-fuse",
    "fuse.portal",
    "nsfs",
    "autofs",
    "binfmt_misc",
    "configfs",
    "efivarfs",
    "selinuxfs",
    "rpc_pipefs",
    "nfsd",
];

const HIDDEN_MOUNT_PREFIXES: [&str; 4] =
    ["/snap", "/var/lib/docker", "/var/lib/flatpak", "/run/user"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    Navigate(PathBuf),
    OpenExtension {
        plugin: String,
        item: String,
        label: String,
    },
    Unpin(PathBuf),
    PinPaths(Vec<PathBuf>),
    ReorderPin { path: PathBuf, to: PathBuf },
    GoBack,
    GoForward,
    GoToParent,
    Resized,
    Eject(PathBuf),
    DiskCleanup(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinDrag {
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DriveInfo {
    pub total: u64,
    pub available: u64,
    pub removable: bool,
    pub network: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SidebarRow {
    Place {
        label: String,
        path: PathBuf,
    },
    Drive {
        label: String,
        path: PathBuf,
        info: DriveInfo,
    },
    Pin {
        path: PathBuf,
    },
    Extension {
        plugin: String,
        id: String,
        label: String,
        icon: String,
        path: Option<PathBuf>,
    },
}

impl SidebarRow {
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Place { path, .. } | Self::Drive { path, .. } | Self::Pin { path, .. } => {
                Some(path)
            }
            Self::Extension { path, .. } => path.as_deref(),
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Place { label, .. } => label.clone(),
            Self::Drive { label, .. } => label.clone(),
            Self::Pin { path, .. } => file_name_or_full(path),
            Self::Extension { label, .. } => label.clone(),
        }
    }
}

fn file_name_or_full(path: &Path) -> String {
    path.file_name().filter(|n| !n.is_empty()).map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub(crate) fn activate_event(row: &SidebarRow) -> SidebarEvent {
    match row {
        SidebarRow::Extension {
            plugin,
            id,
            label,
            ..
        } => SidebarEvent::OpenExtension {
            plugin: plugin.clone(),
            item: id.clone(),
            label: label.clone(),
        },
        _ => SidebarEvent::Navigate(row.path().map(Path::to_path_buf).unwrap_or_default()),
    }
}

pub(crate) fn unpin_event(row: &SidebarRow) -> Option<SidebarEvent> {
    match row {
        SidebarRow::Pin { path, .. } => Some(SidebarEvent::Unpin(path.clone())),
        _ => None,
    }
}

pub(crate) struct SidebarSection {
    pub(crate) plugin: String,
    pub(crate) title: String,
    pub(crate) rows: Vec<SidebarRow>,
}

pub(crate) struct SidebarRows {
    pub(crate) places: Vec<SidebarRow>,
    pub(crate) drives: Vec<SidebarRow>,
    pub(crate) extensions: Vec<SidebarSection>,
    pub(crate) pins: Vec<SidebarRow>,
}

pub(crate) fn load_rows(
    pins_path: &Path,
    extensions: &crate::extensions::ExtensionRegistry,
) -> SidebarRows {
    extensions.refresh();
    let extension_sections = extensions
        .sidebar_sections()
        .into_iter()
        .map(|section| {
            let plugin = section.plugin;
            let rows = section
                .items
                .into_iter()
                .map(|item| SidebarRow::Extension {
                    plugin: plugin.clone(),
                    id: item.id,
                    label: item.label,
                    icon: item.icon,
                    path: item.path,
                })
                .collect();
            SidebarSection {
                plugin,
                title: section.title,
                rows,
            }
        })
        .collect();
    SidebarRows {
        places: places(),
        drives: drives(),
        extensions: extension_sections,
        pins: load_pins(pins_path)
            .into_iter()
            .map(|path| SidebarRow::Pin { path })
            .collect(),
    }
}

pub(crate) fn places() -> Vec<SidebarRow> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let trash = dirs::data_dir()
        .unwrap_or_else(|| home.clone())
        .join("Trash")
        .join("files");
    let mut rows = vec![SidebarRow::Place {
        label: "Home".to_owned(),
        path: home.clone(),
    }];
    rows.extend(
        user_dirs(&home)
            .into_iter()
            .map(|(label, path)| SidebarRow::Place { label, path }),
    );
    rows.push(SidebarRow::Place {
        label: "Trash".to_owned(),
        path: trash,
    });
    rows
}

/// Standard user directories in Dolphin's order, followed by any custom
/// `XDG_*_DIR` entries from `user-dirs.dirs` in name order. `dirs` already
/// resolves the standard ones, so the file only needs to override and extend.
fn user_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    const STANDARD: [(&str, &str); 8] = [
        ("DESKTOP", "Desktop"),
        ("DOCUMENTS", "Documents"),
        ("TEMPLATES", "Templates"),
        ("DOWNLOAD", "Downloads"),
        ("MUSIC", "Music"),
        ("PICTURES", "Pictures"),
        ("VIDEOS", "Videos"),
        ("PUBLICSHARE", "Public"),
    ];

    let mut dirs = BTreeMap::new();
    for (key, _, entry) in [
        ("DESKTOP", "Desktop", dirs::desktop_dir()),
        ("DOCUMENTS", "Documents", dirs::document_dir()),
        ("TEMPLATES", "Templates", dirs::template_dir()),
        ("DOWNLOAD", "Downloads", dirs::download_dir()),
        ("MUSIC", "Music", dirs::audio_dir()),
        ("PICTURES", "Pictures", dirs::picture_dir()),
        ("VIDEOS", "Videos", dirs::video_dir()),
        ("PUBLICSHARE", "Public", dirs::public_dir()),
    ] {
        if let Some(path) = entry {
            dirs.insert(key.to_owned(), path);
        }
    }
    if let Some(config) = config_dir() {
        merge_user_dirs(&config.join("user-dirs.dirs"), home, &mut dirs);
    }

    let mut ordered = Vec::with_capacity(dirs.len());
    for (key, label) in STANDARD {
        if let Some(path) = dirs.remove(key) {
            ordered.push((label.to_owned(), path));
        }
    }
    let mut custom: Vec<(String, PathBuf)> = dirs
        .into_iter()
        .map(|(key, path)| (title_case(&key), path))
        .collect();
    custom.sort_by(|a, b| a.0.cmp(&b.0));
    ordered.extend(custom);
    ordered
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
}

fn merge_user_dirs(path: &Path, home: &Path, dirs: &mut BTreeMap<String, PathBuf>) {
    let Ok(contents) = fs::read_to_string(path) else {
        return;
    };
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Some(key) = key.trim().strip_prefix("XDG_") else {
            continue;
        };
        let Some(key) = key.strip_suffix("_DIR") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Some(expanded) = expand_user_dir(value, home) {
            dirs.insert(key.to_owned(), expanded);
        }
    }
}

fn expand_user_dir(value: &str, home: &Path) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    let home_str = home.to_string_lossy();
    let expanded = if let Some(rest) = value.strip_prefix("$HOME") {
        format!("{home_str}{rest}")
    } else if let Some(rest) = value.strip_prefix("${HOME}") {
        format!("{home_str}{rest}")
    } else if let Some(rest) = value.strip_prefix('~') {
        format!("{home_str}{rest}")
    } else {
        value.to_owned()
    };
    let path = PathBuf::from(expanded);
    path.is_absolute().then_some(path)
}

fn title_case(key: &str) -> String {
    key.split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first
                    .to_uppercase()
                    .chain(chars.flat_map(char::to_lowercase))
                    .collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_pseudo_fs(fs_type: &str) -> bool {
    fs_type.starts_with("cgroup") || PSEUDO_FS.contains(&fs_type)
}

fn is_hidden_mount(path: &Path) -> bool {
    HIDDEN_MOUNT_PREFIXES.iter().any(|p| path.starts_with(p))
        || (path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("efi"))
            && path
                .parent()
                .is_some_and(|p| p == Path::new("/") || p == Path::new("/boot")))
}

pub(crate) fn drives() -> Vec<SidebarRow> {
    let disks = Disks::new_with_refreshed_list();
    let mut seen = HashSet::new();
    let mut rows: Vec<SidebarRow> = disks
        .list()
        .iter()
        .filter_map(|disk| {
            let path = disk.mount_point().to_path_buf();
            let fs_type = disk.file_system().to_string_lossy().trim().to_lowercase();
            if is_pseudo_fs(&fs_type) || is_hidden_mount(&path) || !seen.insert(path.clone()) {
                return None;
            }
            let label = if path == Path::new("/") {
                "Root".to_owned()
            } else {
                file_name_or_full(&path)
            };
            let info = DriveInfo {
                total: disk.total_space(),
                available: disk.available_space(),
                removable: disk.is_removable(),
                network: NETWORK_FS.iter().any(|n| fs_type.starts_with(n)),
            };
            Some(SidebarRow::Drive { label, path, info })
        })
        .collect();
    rows.sort_by(|a, b| {
        let root = |r: &SidebarRow| r.path() != Some(Path::new("/"));
        root(a).cmp(&root(b)).then_with(|| a.path().cmp(&b.path()))
    });
    rows
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PinsFile {
    #[serde(default)]
    pins: Vec<String>,
}

pub fn default_pins_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stoa")
        .join("pins.toml")
}

pub fn load_pins(path: &Path) -> Vec<PathBuf> {
    let Some(file) = fs::read_to_string(path)
        .ok()
        .and_then(|contents| toml::from_str::<PinsFile>(&contents).ok())
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    file.pins
        .iter()
        .filter_map(|encoded| pathcode::decode(encoded))
        .filter(|p| seen.insert(p.clone()))
        // Pins are folder shortcuts. A missing folder is kept so it can show
        // as unavailable (unmounted drive or deleted folder), but a pinned file
        // from an older config is dropped.
        .filter(|p| !p.exists() || p.is_dir())
        .collect()
}

pub fn save_pins(path: &Path, pins: &[PathBuf]) {
    let file = PinsFile {
        pins: pins.iter().map(|p| pathcode::encode(p)).collect(),
    };
    let Ok(contents) = toml::to_string_pretty(&file) else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        tracing::warn!(path = %parent.display(), error = %error, "could not create pin config directory");
        return;
    }
    let temp = path.with_extension("tmp");
    if let Err(error) = fs::write(&temp, contents) {
        tracing::warn!(path = %temp.display(), error = %error, "could not save pinned folders");
        return;
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        tracing::warn!(path = %path.display(), error = %error, "could not save pinned folders");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_custom_xdg_directories_with_home_expansion() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"XDG_DOCUMENTS_DIR="$HOME/Docs"
XDG_PROJECTS_DIR="$HOME/Work/Projects"
# comment
XDG_BROKEN_DIR="relative/path""#
        )
        .unwrap();
        let mut dirs = BTreeMap::new();
        merge_user_dirs(file.path(), Path::new("/home/ada"), &mut dirs);
        assert_eq!(
            dirs.get("DOCUMENTS"),
            Some(&PathBuf::from("/home/ada/Docs"))
        );
        assert_eq!(
            dirs.get("PROJECTS"),
            Some(&PathBuf::from("/home/ada/Work/Projects"))
        );
        assert!(!dirs.contains_key("BROKEN"));
    }

    #[test]
    fn custom_directory_labels_are_title_cased() {
        assert_eq!(title_case("PROJECTS"), "Projects");
        assert_eq!(title_case("MY_STUFF"), "My Stuff");
    }

    #[test]
    fn pins_keep_folders_and_missing_paths_but_drop_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let file = root.path().join("file.txt");
        let missing = root.path().join("missing");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, b"x").unwrap();

        let store = root.path().join("pins.toml");
        save_pins(&store, &[folder.clone(), file, missing.clone()]);

        assert_eq!(load_pins(&store), vec![folder, missing]);
    }

    #[test]
    fn extension_rows_emit_generic_open_events() {
        let mount = PathBuf::from("/run/user/1000/device");
        let row = SidebarRow::Extension {
            plugin: "kdeconnect".to_owned(),
            id: "abc123".to_owned(),
            label: "Phone".to_owned(),
            icon: "smartphone-symbolic".to_owned(),
            path: Some(mount.clone()),
        };
        assert_eq!(row.label(), "Phone");
        assert_eq!(row.path(), Some(mount.as_path()));
        assert_eq!(
            activate_event(&row),
            SidebarEvent::OpenExtension {
                plugin: "kdeconnect".to_owned(),
                item: "abc123".to_owned(),
                label: "Phone".to_owned(),
            }
        );
    }
}
