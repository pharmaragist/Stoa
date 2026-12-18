//! Files in the freedesktop Templates directory, offered as "New > name" in
//! the context menu. The directory is small and read only when the menu opens.

use std::path::PathBuf;

pub fn files() -> Vec<PathBuf> {
    let Some(dir) = dirs::template_dir() else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    files
}
