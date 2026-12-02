use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysinfo::Disks;

#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};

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
    Unpin(PathBuf),
    PinPaths(Vec<PathBuf>),
    ReorderPin { path: PathBuf, to: PathBuf },
    GoBack,
    GoForward,
    GoToParent,
    Resized,
    Eject(PathBuf),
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
        label: &'static str,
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
}

fn file_name_or_full(path: &Path) -> String {
    path.file_name().filter(|n| !n.is_empty()).map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub(crate) fn activate_event(row: &SidebarRow) -> SidebarEvent {
    SidebarEvent::Navigate(row.path().map(Path::to_path_buf).unwrap_or_default())
}

pub(crate) fn unpin_event(row: &SidebarRow) -> Option<SidebarEvent> {
    match row {
        SidebarRow::Pin { path } => Some(SidebarEvent::Unpin(path.clone())),
        _ => None,
    }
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

pub(crate) fn places() -> Vec<SidebarRow> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let trash = dirs::data_dir()
        .unwrap_or_else(|| home.clone())
        .join("Trash")
        .join("files");
    [
        ("Home", Some(home.clone())),
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Music", dirs::audio_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Videos", dirs::video_dir()),
        ("Trash", Some(trash)),
    ]
    .into_iter()
    .map(|(label, dir)| SidebarRow::Place {
        label,
        path: dir.unwrap_or_else(|| home.join(label)),
    })
    .collect()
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

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> &[u8] {
    path.to_str().map(str::as_bytes).unwrap_or_default()
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

fn encode_path(path: &Path) -> String {
    path_bytes(path)
        .iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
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
    let Some(file) = fs::read_to_string(path)
        .ok()
        .and_then(|contents| toml::from_str::<PinsFile>(&contents).ok())
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    file.pins
        .iter()
        .filter_map(|encoded| decode_path(encoded))
        .filter(|p| seen.insert(p.clone()))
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
