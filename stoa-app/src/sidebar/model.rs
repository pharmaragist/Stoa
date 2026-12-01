use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use sysinfo::Disks;

#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    Navigate(PathBuf),
    Unpin(PathBuf),
    PinPaths(Vec<PathBuf>),
    ReorderPin { path: PathBuf, to: PathBuf },
    GoBack,
    GoForward,
    GoToParent,
    Resized,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinDrag {
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SidebarRow {
    Place {
        label: &'static str,
        path: PathBuf,
    },
    Drive {
        label: String,
        path: PathBuf,
        detail: String,
    },
    Pin {
        path: PathBuf,
    },
}

impl SidebarRow {
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Place { path, .. } | Self::Drive { path, .. } | Self::Pin { path } => Some(path),
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Place { label, .. } => (*label).to_owned(),
            Self::Drive { label, .. } => label.clone(),
            Self::Pin { path } => file_name_or_full(path),
        }
    }

    pub(crate) fn detail(&self) -> Option<&str> {
        match self {
            Self::Drive { detail, .. } => Some(detail),
            _ => None,
        }
    }
}

fn file_name_or_full(path: &Path) -> String {
    path.file_name()
        .and_then(|n| (!n.is_empty()).then(|| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub(crate) fn activate_event(row: &SidebarRow) -> SidebarEvent {
    SidebarEvent::Navigate(row.path().expect("row has path").to_path_buf())
}

pub(crate) fn unpin_event(row: &SidebarRow) -> Option<SidebarEvent> {
    match row {
        SidebarRow::Pin { path } => Some(SidebarEvent::Unpin(path.clone())),
        _ => None,
    }
}

pub(crate) fn places() -> Vec<SidebarRow> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    [
        ("Home", Some(home.clone())),
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Music", dirs::audio_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Videos", dirs::video_dir()),
        ("Trash", Some(dirs::data_dir().unwrap_or_else(|| home.clone()).join("Trash").join("files"))),
    ]
    .into_iter()
    .map(|(label, dir)| SidebarRow::Place {
        label,
        path: dir.unwrap_or_else(|| home.join(label)),
    })
    .collect()
}

pub(crate) fn drives() -> Vec<SidebarRow> {
    let disks = Disks::new_with_refreshed_list();
    let mut seen = HashSet::new();
    let mut rows: Vec<SidebarRow> = disks
        .list()
        .iter()
        .filter_map(|disk| {
            let path = disk.mount_point().to_path_buf();
            if !seen.insert(path.clone()) {
                return None;
            }
            if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("efi"))
                && path.parent().is_some_and(|p| p == Path::new("/") || p == Path::new("/boot"))
            {
                return None;
            }
            let fs_type = disk.file_system().to_string_lossy().trim().to_owned();
            if is_pseudo_fs(&fs_type) {
                return None;
            }
            let label = if path == Path::new("/") {
                "Root".to_owned()
            } else {
                file_name_or_full(&path)
            };
            let detail = format!("{} ({})", path.display(), fs_type);
            Some(SidebarRow::Drive {
                label,
                path,
                detail,
            })
        })
        .collect();
    rows.sort_by(|a, b| a.path().cmp(&b.path()));
    rows
}

pub(crate) struct SidebarRows {
    pub(crate) places: Vec<SidebarRow>,
    pub(crate) drives: Vec<SidebarRow>,
    pub(crate) pins: Vec<SidebarRow>,
}

pub(crate) fn load_rows(pins_path: &Path) -> SidebarRows {
    SidebarRows {
        places: places(),
        drives: drives(),
        pins: load_pins(pins_path)
            .into_iter()
            .map(|path| SidebarRow::Pin { path })
            .collect(),
    }
}

fn is_pseudo_fs(fs_type: &str) -> bool {
    const PSEUDO: &[&str] = &[
        "proc",
        "sysfs",
        "devtmpfs",
        "tmpfs",
        "ramfs",
        "overlay",
        "squashfs",
        "devpts",
        "securityfs",
        "debugfs",
        "tracefs",
        "mqueue",
        "hugetlbfs",
        "bpf",
        "pstore",
        "fusectl",
        "fuse.gvfsd-fuse",
        "nsfs",
        "autofs",
        "binfmt_misc",
        "configfs",
        "efivarfs",
        "selinuxfs",
        "rpc_pipefs",
        "nfsd",
    ];
    fs_type.starts_with("cgroup") || PSEUDO.contains(&fs_type)
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> &[u8] {
    path.to_str().map(str::as_bytes).unwrap_or_default()
}

fn encode_path(path: &Path) -> String {
    let mut encoded = String::new();
    for &b in path_bytes(path) {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

fn decode_path(encoded: &str) -> Option<PathBuf> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(path_from_bytes(out))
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
    let Ok(contents) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(file) = toml::from_str::<PinsFile>(&contents) else {
        return Vec::new();
    };
    file.pins
        .into_iter()
        .filter_map(|encoded| decode_path(&encoded))
        .collect()
}

pub fn save_pins(path: &Path, pins: &[PathBuf]) {
    let file = PinsFile {
        pins: pins.iter().map(|p| encode_path(p)).collect(),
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
