//! Shared display formatting.
//!
//! Filesystem identity stays exact everywhere else in the app. These helpers
//! are the only place where paths, names, timestamps, sizes, and entry kinds
//! are turned into human-readable text.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::OnceLock;

use stoa_core::api::{Entry, EntryKind};

/// Lossy display form of an exact `OsStr`.
pub fn display_name(value: &OsStr) -> Cow<'_, str> {
    value.to_string_lossy()
}

/// Owned lossy display form of an exact `OsStr`.
pub fn display_name_owned(value: &OsStr) -> String {
    display_name(value).into_owned()
}

/// Owned lossy display form of an exact path. This never touches the
/// filesystem, so missing paths, broken symlinks and permission errors are
/// displayed without failing.
pub fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// UTC timestamp formatted for detail views. Out-of-range values are reported
/// as `Unknown` rather than silently wrapped.
pub fn format_modified(timestamp: i64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return "Unknown".to_owned();
    };
    let utc = datetime.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        utc.year(),
        utc.month() as u8,
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}

/// Compact timestamp for list rows. Out-of-range values are blank rather than
/// misleading.
pub fn format_modified_compact(timestamp: i64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        datetime.year(),
        datetime.month() as u8,
        datetime.day(),
        datetime.hour(),
        datetime.minute()
    )
}

/// Decimal size used by the file list and properties.
pub fn format_size(bytes: u64) -> String {
    humansize::format_size(bytes, humansize::DECIMAL)
}

/// Binary size used by the status bar.
pub fn format_binary_size(bytes: u64) -> String {
    humansize::format_size(bytes, humansize::BINARY)
}

/// Canonical kind label. [`type_label`] shows MIME essence for regular files.
pub fn kind_label(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "File",
        EntryKind::Directory => "Folder",
        EntryKind::Symlink => "Symbolic link",
        EntryKind::Other => "Other",
    }
}

fn mime_info() -> &'static xdg_mime::SharedMimeInfo {
    static INFO: OnceLock<xdg_mime::SharedMimeInfo> = OnceLock::new();
    INFO.get_or_init(xdg_mime::SharedMimeInfo::new)
}

/// MIME essence inferred from the exact path, without reading the file. Empty
/// and extensionless paths fall back to `application/octet-stream`; missing,
/// invalid and non-UTF-8 paths are handled by extension alone.
pub fn mime_essence(path: &Path) -> String {
    mime_info()
        .guess_mime_type()
        .path(path)
        .guess()
        .mime_type()
        .to_string()
}

/// MIME type inferred from the file name alone, without opening the file.
pub fn mime_from_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    mime_info()
        .get_mime_types_from_file_name(name)
        .into_iter()
        .next()
        .map(|mime| mime.to_string())
}

/// Whether `mime` is `base` or a subtype of it in the shared MIME database.
pub fn mime_is_subclass(mime: &str, base: &str) -> bool {
    let (Ok(mime), Ok(base)) = (mime.parse::<mime::Mime>(), base.parse::<mime::Mime>()) else {
        return false;
    };
    mime_info().mime_type_subclass(&mime, &base)
}

/// Type label matching the file list: folders, links and other kinds get a
/// plain name; regular files show their MIME essence. Links keep their link
/// label even when the target is gone, because no path is followed here.
pub fn type_label(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::File => mime_essence(&entry.path),
        other => kind_label(other).to_owned(),
    }
}
