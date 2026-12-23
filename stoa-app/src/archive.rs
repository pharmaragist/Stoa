//! Lightweight archive detection, listing, and extraction via system tools.
//! All operations may block and must be called on the background executor.

use std::path::{Path, PathBuf};
use std::process::Command;

const ARCHIVE_MIMES: &[&str] = &[
    "application/zip",
    "application/x-tar",
    "application/gzip",
    "application/x-gzip",
    "application/x-bzip2",
    "application/x-xz",
    "application/zstd",
    "application/x-7z-compressed",
    "application/x-rar",
];

pub fn is_archive(path: &Path) -> bool {
    let mime = crate::display::mime_essence(path);
    ARCHIVE_MIMES.contains(&mime.as_str())
        || matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("zip" | "tar" | "tgz" | "tbz2" | "txz" | "tzst" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar")
        )
}

pub fn list_entries(archive: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("bsdtar")
        .arg("-tf")
        .arg(archive)
        .output()
        .or_else(|_| Command::new("tar").arg("-tf").arg(archive).output())
        .map_err(|err| format!("Unable to list archive: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

pub fn extract_to(archive: &Path, destination: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(destination)
        .map_err(|err| format!("Cannot create destination directory: {err}"))?;
    let output = Command::new("bsdtar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(destination)
        .output()
        .or_else(|_| {
            Command::new("tar")
                .arg("-xf")
                .arg(archive)
                .arg("-C")
                .arg(destination)
                .output()
        })
        .map_err(|err| format!("Unable to extract archive: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(destination.to_path_buf())
}
