use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use serde::{Deserialize, Serialize};

pub const FEEDBACK_PLACEHOLDER: &str = "Feedback is not available yet.";

const PROC_MOUNTS: &str = "/proc/mounts";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    Navigate(PathBuf),
    Feedback(String),
    Unpin(PathBuf),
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
    Feedback,
}

impl SidebarRow {
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Place { path, .. } | Self::Drive { path, .. } | Self::Pin { path } => Some(path),
            Self::Feedback => None,
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Place { label, .. } => (*label).to_owned(),
            Self::Drive { label, .. } => label.clone(),
            Self::Pin { path } => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            Self::Feedback => "Send feedback".to_owned(),
        }
    }

    pub(crate) fn detail(&self) -> Option<&str> {
        match self {
            Self::Drive { detail, .. } => Some(detail.as_str()),
            _ => None,
        }
    }
}

pub(crate) fn activate_event(row: &SidebarRow) -> SidebarEvent {
    match row {
        SidebarRow::Place { path, .. }
        | SidebarRow::Drive { path, .. }
        | SidebarRow::Pin { path } => SidebarEvent::Navigate(path.clone()),
        SidebarRow::Feedback => SidebarEvent::Feedback(FEEDBACK_PLACEHOLDER.to_owned()),
    }
}

pub(crate) fn unpin_event(row: &SidebarRow) -> Option<SidebarEvent> {
    match row {
        SidebarRow::Pin { path } => Some(SidebarEvent::Unpin(path.clone())),
        _ => None,
    }
}

pub(crate) fn places() -> Vec<SidebarRow> {
    let root = PathBuf::from("/");
    let home = dirs::home_dir().unwrap_or_else(|| root.clone());
    let fallback = home.clone();
    let resolved = move |directory: Option<PathBuf>, name: &str| -> PathBuf {
        directory.unwrap_or_else(|| fallback.join(name))
    };
    vec![
        SidebarRow::Place {
            label: "Home",
            path: home,
        },
        SidebarRow::Place {
            label: "Desktop",
            path: resolved(dirs::desktop_dir(), "Desktop"),
        },
        SidebarRow::Place {
            label: "Documents",
            path: resolved(dirs::document_dir(), "Documents"),
        },
        SidebarRow::Place {
            label: "Downloads",
            path: resolved(dirs::download_dir(), "Downloads"),
        },
        SidebarRow::Place {
            label: "Music",
            path: resolved(dirs::audio_dir(), "Music"),
        },
        SidebarRow::Place {
            label: "Pictures",
            path: resolved(dirs::picture_dir(), "Pictures"),
        },
        SidebarRow::Place {
            label: "Videos",
            path: resolved(dirs::video_dir(), "Videos"),
        },
        SidebarRow::Place {
            label: "Root",
            path: root,
        },
    ]
}

pub(crate) fn drives() -> Vec<SidebarRow> {
    let Ok(contents) = fs::read_to_string(PROC_MOUNTS) else {
        return Vec::new();
    };
    parse_mounts(&contents)
}

pub(crate) fn parse_mounts(contents: &str) -> Vec<SidebarRow> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for line in contents.lines() {
        let mut fields = line.split_whitespace();
        let Some(_source) = fields.next() else {
            continue;
        };
        let Some(mount) = fields.next() else {
            continue;
        };
        let Some(fs_type) = fields.next() else {
            continue;
        };
        if is_pseudo_fs(fs_type) {
            continue;
        }
        let path = unescape_mount(mount);
        if !seen.insert(path.clone()) {
            continue;
        }
        let detail = path.to_string_lossy().into_owned();
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| detail.clone());
        rows.push(SidebarRow::Drive {
            label,
            path,
            detail,
        });
    }
    rows.sort_by(|left, right| left.path().cmp(&right.path()));
    rows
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

fn unescape_mount(field: &str) -> PathBuf {
    let bytes = field.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && let (Some(first), Some(second), Some(third)) = (
                octal_digit(bytes[index + 1]),
                octal_digit(bytes[index + 2]),
                octal_digit(bytes[index + 3]),
            )
        {
            decoded.push(first << 6 | second << 3 | third);
            index += 4;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    path_from_bytes(decoded)
}

fn octal_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'7' => Some(byte - b'0'),
        _ => None,
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

fn encode_path(path: &Path) -> String {
    let mut encoded = String::new();
    for byte in path_bytes(path) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn decode_path(encoded: &str) -> Option<PathBuf> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_digit(bytes[index + 1])?;
            let low = hex_digit(bytes[index + 2])?;
            decoded.push(high << 4 | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(path_from_bytes(decoded))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PinsFile {
    #[serde(default)]
    pins: Vec<String>,
}

pub(crate) struct PinStore {
    path: PathBuf,
}

impl PinStore {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub(crate) fn load(&self) -> Vec<PathBuf> {
        let Ok(contents) = fs::read_to_string(&self.path) else {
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

    pub(crate) fn save(&self, pins: &[PathBuf]) {
        let file = PinsFile {
            pins: pins.iter().map(|path| encode_path(path)).collect(),
        };
        let Ok(contents) = toml::to_string_pretty(&file) else {
            return;
        };
        if let Some(parent) = self.path.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            tracing::warn!(path = %parent.display(), error = %error, "could not create pin config directory");
            return;
        }
        if let Err(error) = fs::write(&self.path, contents) {
            tracing::warn!(path = %self.path.display(), error = %error, "could not save pinned folders");
        }
    }
}

pub fn default_pins_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stoa")
        .join("pins.toml")
}

pub fn load_pins(path: &Path) -> Vec<PathBuf> {
    PinStore::new(path.to_path_buf()).load()
}

pub fn save_pins(path: &Path, pins: &[PathBuf]) {
    PinStore::new(path.to_path_buf()).save(pins);
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::ffi::OsString;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn pseudo_mounts_are_filtered_and_real_mounts_kept() {
        let contents = "\
udev /dev devtmpfs rw 0 0
proc /proc proc rw 0 0
none /sys sysfs rw 0 0
tmpfs /run tmpfs rw 0 0
none /sys/fs/cgroup cgroup2 rw 0 0
overlay / overlay ro 0 0
none /var/lib/squash squashfs ro 0 0
none /proc/sys/fs/binfmt_misc binfmt_misc rw 0 0
UUID=root / ext4 rw 0 0
/dev/sda1 /mnt/usb vfat rw 0 0
";
        let rows = parse_mounts(contents);
        let mounts: Vec<&Path> = rows.iter().filter_map(|row| row.path()).collect();

        assert_eq!(
            mounts,
            vec![Path::new("/"), Path::new("/mnt/usb")],
            "pseudo filesystems must not appear as drives"
        );
        assert_eq!(rows[0].label(), "/");
        assert_eq!(rows[0].detail(), Some("/"));
        assert_eq!(rows[1].label(), "usb");
        assert_eq!(rows[1].detail(), Some("/mnt/usb"));
    }

    #[test]
    fn mounts_are_deduped_by_mount_point() {
        let contents = "\
/dev/sdb1 /mnt/disk\\040one ext4 rw 0 0
/dev/sdc1 /mnt/disk\\040one fuseblk rw 0 0
/dev/sdd1 /mnt/other xfs rw 0 0
";
        let rows = parse_mounts(contents);
        let mounts: Vec<PathBuf> = rows
            .iter()
            .filter_map(|row| row.path().map(Path::to_path_buf))
            .collect();

        assert_eq!(
            mounts,
            vec![PathBuf::from("/mnt/disk one"), PathBuf::from("/mnt/other")]
        );
    }

    #[test]
    fn pins_round_trip_through_temporary_config() {
        let dir = tempdir().expect("temporary config directory");
        let path = dir.path().join("stoa").join("pins.toml");

        #[cfg(unix)]
        let pins = vec![
            PathBuf::from("/home/alice/Projects"),
            PathBuf::from(OsString::from_vec(b"/tmp/weird-\xff-name".to_vec())),
        ];
        #[cfg(not(unix))]
        let pins = vec![PathBuf::from("/home/alice/Projects")];

        save_pins(&path, &pins);
        let contents = fs::read_to_string(&path).expect("pins config written");
        assert!(contents.contains("/home/alice/Projects"));
        #[cfg(unix)]
        assert!(contents.contains("%FF"));
        assert_eq!(load_pins(&path), pins);

        let duplicate = tempdir().expect("second temporary config directory");
        let empty = duplicate.path().join("missing.toml");
        assert!(load_pins(&empty).is_empty());
    }

    #[test]
    fn malformed_pins_fall_back_to_empty() {
        let dir = tempdir().expect("temporary config directory");
        let path = dir.path().join("pins.toml");
        fs::write(&path, "pins = [not valid toml").expect("write malformed config");

        assert!(load_pins(&path).is_empty());
    }

    #[test]
    fn activation_and_unpin_events_carry_exact_paths() {
        let home = PathBuf::from("/home/alice");
        let drive = PathBuf::from("/mnt/usb");
        let pin = PathBuf::from("/home/alice/Projects");

        assert_eq!(
            activate_event(&SidebarRow::Place {
                label: "Home",
                path: home.clone(),
            }),
            SidebarEvent::Navigate(home)
        );
        assert_eq!(
            activate_event(&SidebarRow::Drive {
                label: "usb".to_owned(),
                path: drive.clone(),
                detail: "/mnt/usb".to_owned(),
            }),
            SidebarEvent::Navigate(drive)
        );
        assert_eq!(
            activate_event(&SidebarRow::Feedback),
            SidebarEvent::Feedback(FEEDBACK_PLACEHOLDER.to_owned())
        );
        assert_eq!(
            activate_event(&SidebarRow::Pin { path: pin.clone() }),
            SidebarEvent::Navigate(pin.clone())
        );
        assert_eq!(
            unpin_event(&SidebarRow::Pin { path: pin.clone() }),
            Some(SidebarEvent::Unpin(pin))
        );
        assert_eq!(unpin_event(&SidebarRow::Feedback), None);
    }
}
