use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use stoa_core::api::{Entry, EntryKind};

/// Upper bound on recursive entries inspected by `dir_stats` so selecting a
/// massive tree (e.g. `~`, `/`, `target`) never stalls CPU or page cache.
pub const MAX_DIR_STATS_ENTRIES: usize = 25_000;

#[derive(Clone, Debug, Default)]
pub struct FileInfo {
    pub name: String,
    pub kind: String,
    pub mime: String,
    pub open_with: Option<String>,
    pub location: String,
    pub path: String,
    pub size: Option<String>,
    pub size_on_disk: Option<String>,
    pub created: String,
    pub modified: String,
    pub accessed: String,
    pub file_system: Option<String>,
    pub mounted_on: Option<String>,
    pub mounted_from: Option<String>,
    pub free_space: Option<String>,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub user_name: Option<String>,
    pub group_name: Option<String>,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub link_target: Option<String>,
    pub item_count: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FsInfo {
    pub file_system: Option<String>,
    pub mounted_on: Option<String>,
    pub mounted_from: Option<String>,
    pub free_space: Option<String>,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub block_size: Option<u64>,
}

pub fn collect(entry: &Entry) -> FileInfo {
    collect_cancellable(entry, &AtomicBool::new(false))
}

pub fn collect_cancellable(entry: &Entry, cancel: &AtomicBool) -> FileInfo {
    let meta = std::fs::symlink_metadata(&entry.path).ok();
    let fs = fs_info(&entry.path);
    let is_dir = entry.is_dir();
    let mode = meta.as_ref().map(|m| m.mode());
    let uid = meta.as_ref().map(|m| m.uid());
    let gid = meta.as_ref().map(|m| m.gid());
    let (size_bytes, size_on_disk_bytes, item_count) = if is_dir {
        let stats = dir_stats_cancellable(&entry.path, cancel, MAX_DIR_STATS_ENTRIES);
        let suffix = if stats.truncated { "+" } else { "" };
        (
            Some(stats.bytes),
            Some(stats.disk_bytes),
            Some(format!(
                "{}{suffix} files, {}{suffix} folders",
                stats.files, stats.dirs
            )),
        )
    } else {
        (
            meta.as_ref().map(|m| m.len()),
            meta.as_ref().map(|m| m.blocks().saturating_mul(512)),
            None,
        )
    };
    let size_on_disk = size_on_disk_bytes.map(crate::display::format_size);
    let location = entry
        .path
        .parent()
        .map(crate::display::display_path)
        .unwrap_or_default();
    let mime = crate::display::mime_essence(&entry.path);
    let open_with = if is_dir {
        None
    } else {
        crate::open_with::default_app_name(&mime)
    };
    let created = format_ts(meta.as_ref().and_then(|m| m.created().ok()).or_else(|| {
        (entry.created != 0).then(|| system_time_from_unix(entry.created))
    }));
    let modified = format_ts(meta.as_ref().and_then(|m| m.modified().ok()).or_else(|| {
        (entry.modified != 0).then(|| system_time_from_unix(entry.modified))
    }));
    let accessed = format_ts(meta.as_ref().and_then(|m| m.accessed().ok()).or_else(|| {
        (entry.accessed != 0).then(|| system_time_from_unix(entry.accessed))
    }));
    let user_name = uid.map(crate::permissions::lookup_user);
    let group_name = gid.map(crate::permissions::lookup_group);

    FileInfo {
        name: crate::display::display_name_owned(&entry.name),
        kind: crate::display::kind_label(entry.visual_kind()).to_owned(),
        mime,
        open_with,
        location,
        path: crate::display::display_path(&entry.path),
        size: size_bytes.map(crate::display::format_size),
        size_on_disk,
        created,
        modified,
        accessed,
        file_system: fs.file_system,
        mounted_on: fs.mounted_on,
        mounted_from: fs.mounted_from,
        free_space: fs.free_space,
        total_bytes: fs.total_bytes,
        available_bytes: fs.available_bytes,
        mode,
        uid,
        gid,
        user_name,
        group_name,
        is_dir,
        is_symlink: entry.kind == EntryKind::Symlink,
        link_target: entry.link_target.map(|k| crate::display::kind_label(k).to_owned()),
        item_count,
    }
}

fn system_time_from_unix(secs: i64) -> std::time::SystemTime {
    if secs >= 0 {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64)
    } else {
        std::time::UNIX_EPOCH - std::time::Duration::from_secs(secs.unsigned_abs())
    }
}

fn format_ts(ts: Option<std::time::SystemTime>) -> String {
    let Some(ts) = ts else { return "—".to_owned(); };
    let Ok(dur) = ts.duration_since(std::time::UNIX_EPOCH) else { return "—".to_owned(); };
    crate::display::format_modified(dur.as_secs() as i64)
}

pub struct DirStats {
    pub bytes: u64,
    pub disk_bytes: u64,
    pub files: usize,
    pub dirs: usize,
    pub truncated: bool,
}

pub fn dir_stats(root: &Path) -> DirStats {
    dir_stats_cancellable(root, &AtomicBool::new(false), MAX_DIR_STATS_ENTRIES)
}

/// Recursively sums sizes under `root`, staying on the same filesystem device
/// (`st_dev`), stopping early if `cancel` is set or `max_entries` is reached.
pub fn dir_stats_cancellable(root: &Path, cancel: &AtomicBool, max_entries: usize) -> DirStats {
    let mut stats = DirStats {
        bytes: 0,
        disk_bytes: 0,
        files: 0,
        dirs: 0,
        truncated: false,
    };
    let root_dev = std::fs::symlink_metadata(root).ok().map(|m| m.dev());
    let mut seen = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            stats.truncated = true;
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            if cancel.load(Ordering::Relaxed) || seen >= max_entries {
                stats.truncated = true;
                return stats;
            }
            seen += 1;
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                stats.files += 1;
                continue;
            }
            if ft.is_dir() {
                if let Some(dev) = root_dev
                    && meta.dev() != dev
                {
                    continue;
                }
                stats.dirs += 1;
                stats.disk_bytes = stats
                    .disk_bytes
                    .saturating_add(meta.blocks().saturating_mul(512));
                stack.push(path);
            } else {
                stats.files += 1;
                stats.bytes = stats.bytes.saturating_add(meta.len());
                stats.disk_bytes = stats
                    .disk_bytes
                    .saturating_add(meta.blocks().saturating_mul(512));
            }
        }
    }
    stats
}

pub fn fs_info(path: &Path) -> FsInfo {
    #[cfg(unix)]
    unsafe {
        let c_path = match CString::new(path.as_os_str().as_bytes()) {
            Ok(p) => p,
            Err(_) => return FsInfo::default(),
        };
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return FsInfo::default();
        }
        let bsize = if stat.f_frsize > 0 { stat.f_frsize as u64 } else { stat.f_bsize as u64 };
        let total = (stat.f_blocks as u64).saturating_mul(bsize);
        let free = (stat.f_bavail as u64).saturating_mul(bsize);
        let mut info = FsInfo {
            file_system: None,
            mounted_on: None,
            mounted_from: None,
            free_space: Some(crate::display::format_size(free)),
            total_bytes: (total > 0).then_some(total),
            available_bytes: (total > 0).then_some(free),
            block_size: Some(bsize),
        };
        // Parse /proc/self/mountinfo for filesystem/mount point/source.
        if let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo") {
            let mut best: Option<(usize, String, String, String)> = None; // (mount_len, mp, source, fstype)
            let path_s = path.to_string_lossy();
            for line in mountinfo.lines() {
                // mountinfo: id parent major:minor root mount_point options... - fstype source superopts
                let (left, right) = match line.split_once(" - ") {
                    Some(v) => v,
                    None => continue,
                };
                let left_parts: Vec<&str> = left.split_whitespace().collect();
                if left_parts.len() < 5 { continue; }
                let mount_point = unescape_mount(left_parts[4]);
                if !path_s.starts_with(&mount_point) { continue; }
                // ensure boundary
                if mount_point != "/" && !path_s[mount_point.len()..].starts_with('/') && path_s.len() != mount_point.len() {
                    continue;
                }
                let right_parts: Vec<&str> = right.split_whitespace().collect();
                if right_parts.len() < 2 { continue; }
                let fstype = right_parts[0].to_string();
                let source = unescape_mount(right_parts[1]);
                let mlen = mount_point.len();
                if best.as_ref().map(|b| b.0 < mlen).unwrap_or(true) {
                    best = Some((mlen, mount_point, source, fstype));
                }
            }
            if let Some((_, mp, source, fstype)) = best {
                info.mounted_on = Some(mp);
                info.mounted_from = Some(source);
                info.file_system = Some(fstype);
            }
        }
        info
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        FsInfo::default()
    }
}

#[cfg(unix)]
fn unescape_mount(s: &str) -> String {
    // mountinfo escapes space, tab, newline, backslash as octal
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let a = bytes[i + 1]; let b = bytes[i + 2]; let c = bytes[i + 3];
            if (b'0'..=b'7').contains(&a) && (b'0'..=b'7').contains(&b) && (b'0'..=b'7').contains(&c) {
                let v = ((a - b'0') as u8) * 64 + ((b - b'0') as u8) * 8 + ((c - b'0') as u8);
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    let bits = [
        (0o400, 'r'), (0o200, 'w'), (0o100, 'x'),
        (0o040, 'r'), (0o020, 'w'), (0o010, 'x'),
        (0o004, 'r'), (0o002, 'w'), (0o001, 'x'),
    ];
    for (bit, ch) in bits {
        s.push(if mode & bit != 0 { ch } else { '-' });
    }
    s
}
