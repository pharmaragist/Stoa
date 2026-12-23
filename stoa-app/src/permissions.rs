//! File permission and ownership changes.
//!
//! Permissions are changed with direct syscalls instead of shelling out. The
//! same change description is encoded for the privileged helper so recursive
//! updates and exact paths behave identically without and with elevation.

use std::ffi::{CStr, CString, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const MODE_MASK: u32 = 0o7777;
pub const STICKY: u32 = 0o1000;
pub const SETUID: u32 = 0o4000;
pub const SETGID: u32 = 0o2000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionChangeKind {
    Mode(u32),
    Owner { uid: Option<u32>, gid: Option<u32> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionChange {
    pub paths: Vec<PathBuf>,
    pub recursive: bool,
    pub kind: PermissionChangeKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError {
    PermissionDenied,
    Failed(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied => f.write_str("permission denied"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl PermissionChange {
    pub fn mode(path: PathBuf, mode: u32, recursive: bool) -> Self {
        Self {
            paths: vec![path],
            recursive,
            kind: PermissionChangeKind::Mode(mode & MODE_MASK),
        }
    }

    pub fn owner(
        path: PathBuf,
        uid: Option<u32>,
        gid: Option<u32>,
        recursive: bool,
    ) -> Self {
        Self {
            paths: vec![path],
            recursive,
            kind: PermissionChangeKind::Owner { uid, gid },
        }
    }
}

pub fn current_euid() -> u32 {
    #[cfg(unix)]
    unsafe {
        libc::geteuid()
    }
    #[cfg(not(unix))]
    0
}

fn io_error(error: std::io::Error) -> ApplyError {
    match error.raw_os_error() {
        Some(code) if code == libc::EPERM || code == libc::EACCES => ApplyError::PermissionDenied,
        _ => ApplyError::Failed(error.to_string()),
    }
}

fn c_path(path: &Path) -> Result<CString, ApplyError> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| ApplyError::Failed("path contains a NUL byte".to_owned()))
}

/// Applies a change to its paths, descending into directories when requested.
/// Symlinks are skipped: changing them would otherwise silently modify their
/// targets.
pub fn apply_local(change: &PermissionChange) -> Result<(), ApplyError> {
    let mut targets = Vec::new();
    let mut pending: Vec<PathBuf> = change.paths.clone();
    while let Some(path) = pending.pop() {
        let meta = std::fs::symlink_metadata(&path).map_err(io_error)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        targets.push(path.clone());
        if change.recursive && meta.file_type().is_dir() {
            let read = std::fs::read_dir(&path).map_err(io_error)?;
            for entry in read {
                let entry = entry.map_err(io_error)?;
                let file_type = entry.file_type().map_err(io_error)?;
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() || file_type.is_file() {
                    pending.push(entry.path());
                }
            }
        }
    }
    // Deepest entries first: a restrictive directory mode must not stop the
    // traversal before its children have been changed.
    for path in targets.into_iter().rev() {
        apply_one(&path, &change.kind)?;
    }
    Ok(())
}

fn apply_one(path: &Path, kind: &PermissionChangeKind) -> Result<(), ApplyError> {
    let path = c_path(path)?;
    let result = unsafe {
        match kind {
            PermissionChangeKind::Mode(mode) => libc::chmod(path.as_ptr(), *mode as libc::mode_t),
            PermissionChangeKind::Owner { uid, gid } => {
                let uid = uid.map(|id| id as libc::uid_t).unwrap_or(u32::MAX);
                let gid = gid.map(|id| id as libc::gid_t).unwrap_or(u32::MAX);
                libc::chown(path.as_ptr(), uid, gid)
            }
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io_error(std::io::Error::last_os_error()))
    }
}

/// Readable mode bits plus special-bit flags for UI controls.
pub fn mode_bits(mode: u32) -> ModeState {
    ModeState {
        owner_read: mode & 0o400 != 0,
        owner_write: mode & 0o200 != 0,
        owner_exec: mode & 0o100 != 0,
        group_read: mode & 0o040 != 0,
        group_write: mode & 0o020 != 0,
        group_exec: mode & 0o010 != 0,
        other_read: mode & 0o004 != 0,
        other_write: mode & 0o002 != 0,
        other_exec: mode & 0o001 != 0,
        setuid: mode & SETUID != 0,
        setgid: mode & SETGID != 0,
        sticky: mode & STICKY != 0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeState {
    pub owner_read: bool,
    pub owner_write: bool,
    pub owner_exec: bool,
    pub group_read: bool,
    pub group_write: bool,
    pub group_exec: bool,
    pub other_read: bool,
    pub other_write: bool,
    pub other_exec: bool,
    pub setuid: bool,
    pub setgid: bool,
    pub sticky: bool,
}

impl ModeState {
    pub fn to_mode(self) -> u32 {
        let mut mode = 0u32;
        mode |= (self.owner_read as u32) << 8;
        mode |= (self.owner_write as u32) << 7;
        mode |= (self.owner_exec as u32) << 6;
        mode |= (self.group_read as u32) << 5;
        mode |= (self.group_write as u32) << 4;
        mode |= (self.group_exec as u32) << 3;
        mode |= (self.other_read as u32) << 2;
        mode |= (self.other_write as u32) << 1;
        mode |= self.other_exec as u32;
        mode |= (self.setuid as u32) << 11;
        mode |= (self.setgid as u32) << 10;
        mode |= (self.sticky as u32) << 9;
        mode & MODE_MASK
    }
}

/// Encodes a change for the privileged helper. Paths stay exact byte strings.
pub fn encode_args(change: &PermissionChange) -> Vec<OsString> {
    let mut args = Vec::with_capacity(change.paths.len() + 4);
    match &change.kind {
        PermissionChangeKind::Mode(mode) => {
            args.push(OsString::from("mode"));
            args.push(OsString::from(format!("{:o}", mode & MODE_MASK)));
        }
        PermissionChangeKind::Owner { uid, gid } => {
            args.push(OsString::from("owner"));
            args.push(OsString::from(uid.map(|id| id.to_string()).unwrap_or_default()));
            args.push(OsString::from(gid.map(|id| id.to_string()).unwrap_or_default()));
        }
    }
    args.push(OsString::from(if change.recursive { "1" } else { "0" }));
    args.extend(change.paths.iter().map(|path| path.as_os_str().to_os_string()));
    args
}

pub fn decode_args(args: &[OsString]) -> Result<PermissionChange, String> {
    let op = args.first().ok_or_else(|| "missing permission operation".to_owned())?;
    let (kind, flag_index, path_start) = match op.to_str() {
        Some("mode") => {
            let raw = args
                .get(1)
                .and_then(|value| value.to_str())
                .ok_or_else(|| "missing mode".to_owned())?;
            let mode = u32::from_str_radix(raw, 8).map_err(|_| "invalid mode".to_owned())?;
            (PermissionChangeKind::Mode(mode & MODE_MASK), 2, 3)
        }
        Some("owner") => {
            let uid = parse_optional_id(args.get(1))?;
            let gid = parse_optional_id(args.get(2))?;
            (PermissionChangeKind::Owner { uid, gid }, 3, 4)
        }
        _ => return Err("invalid permission operation".to_owned()),
    };
    let recursive = match args.get(flag_index).and_then(|value| value.to_str()) {
        Some("1") => true,
        Some("0") => false,
        _ => return Err("invalid recursive flag".to_owned()),
    };
    let paths: Vec<PathBuf> = args[path_start..]
        .iter()
        .map(|value| PathBuf::from(OsString::from_vec(value.as_bytes().to_vec())))
        .collect();
    if paths.is_empty() {
        return Err("permission change needs a path".to_owned());
    }
    Ok(PermissionChange {
        paths,
        recursive,
        kind,
    })
}

fn parse_optional_id(value: Option<&OsString>) -> Result<Option<u32>, String> {
    let Some(value) = value.and_then(|value| value.to_str()) else {
        return Err("invalid owner id".to_owned());
    };
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u32>()
        .map(Some)
        .map_err(|_| "invalid owner id".to_owned())
}

#[cfg(unix)]
unsafe fn with_libc_record<T, R>(
    mut call: impl FnMut(*mut T, *mut libc::c_char, libc::size_t, *mut *mut T) -> libc::c_int,
    on_ok: impl FnOnce(&T) -> Option<R>,
) -> Option<R> {
    let mut record: T = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut result: *mut T = std::ptr::null_mut();
    loop {
        let code = call(&mut record, buffer.as_mut_ptr(), buffer.len(), &mut result);
        if code == libc::ERANGE && buffer.len() < 1 << 20 {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        return if code == 0 && !result.is_null() {
            on_ok(&record)
        } else {
            None
        };
    }
}

/// Resolves a user name or numeric ID to a UID.
pub fn resolve_user(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if let Ok(id) = trimmed.parse::<u32>() {
        return Some(id);
    }
    let name = CString::new(trimmed).ok()?;
    #[cfg(unix)]
    unsafe {
        with_libc_record::<libc::passwd, _>(
            |pwd, ptr, len, res| libc::getpwnam_r(name.as_ptr(), pwd, ptr, len, res),
            |pwd| Some(pwd.pw_uid),
        )
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Resolves a group name or numeric ID to a GID.
pub fn resolve_group(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if let Ok(id) = trimmed.parse::<u32>() {
        return Some(id);
    }
    let name = CString::new(trimmed).ok()?;
    #[cfg(unix)]
    unsafe {
        with_libc_record::<libc::group, _>(
            |grp, ptr, len, res| libc::getgrnam_r(name.as_ptr(), grp, ptr, len, res),
            |grp| Some(grp.gr_gid),
        )
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub fn lookup_user(uid: u32) -> String {
    #[cfg(unix)]
    unsafe {
        if let Some(name) = with_libc_record::<libc::passwd, _>(
            |pwd, ptr, len, res| libc::getpwuid_r(uid, pwd, ptr, len, res),
            |pwd| {
                let name = CStr::from_ptr(pwd.pw_name).to_string_lossy().into_owned();
                (!name.is_empty()).then_some(name)
            },
        ) {
            return name;
        }
    }
    uid.to_string()
}

pub fn lookup_group(gid: u32) -> String {
    #[cfg(unix)]
    unsafe {
        if let Some(name) = with_libc_record::<libc::group, _>(
            |grp, ptr, len, res| libc::getgrgid_r(gid, grp, ptr, len, res),
            |grp| {
                let name = CStr::from_ptr(grp.gr_name).to_string_lossy().into_owned();
                (!name.is_empty()).then_some(name)
            },
        ) {
            return name;
        }
    }
    gid.to_string()
}

/// Current permission bits, owner and group read from disk off the foreground.
pub fn read_state(path: &Path) -> std::io::Result<(u32, u32, u32)> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok((meta.permissions().mode() & MODE_MASK, meta.uid(), meta.gid()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_state_round_trips() {
        let mode = 0o6754;
        let state = mode_bits(mode);
        assert_eq!(state.to_mode(), mode);
    }

    #[test]
    fn permission_args_round_trip_exact_paths() {
        let odd = PathBuf::from(OsString::from_vec(b"a\xffb".to_vec()));
        let change = PermissionChange::mode(odd.clone(), 0o640, true);
        let decoded = decode_args(&encode_args(&change)).expect("decode");
        assert_eq!(decoded, change);

        let owner = PermissionChange::owner(odd, Some(1000), Some(100), false);
        let decoded = decode_args(&encode_args(&owner)).expect("decode");
        assert_eq!(decoded, owner);
    }

    #[test]
    fn resolve_numeric_ids() {
        assert_eq!(resolve_user("1000"), Some(1000));
        assert_eq!(resolve_group("42"), Some(42));
    }
}
