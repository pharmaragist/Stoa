//! Per-folder sort order, remembered across sessions.
//!
//! The map is tiny and only changes when the user clicks a header, so it is
//! written as one TOML document by a debounced background task — the same
//! last-write-wins shape as the settings and pin stores.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::BackgroundExecutor;
use serde::{Deserialize, Serialize};
use stoa_core::api::{ListOptions, SortDirection, SortKey};

use crate::pathcode;

const SORT_FILE: &str = "sort.toml";
const WRITE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortPreference {
    pub key: SortKey,
    pub direction: SortDirection,
}

impl SortPreference {
    fn from_options(options: &ListOptions) -> Self {
        Self {
            key: options.sort_key,
            direction: options.sort_direction,
        }
    }

    fn apply(self, options: &mut ListOptions) {
        options.sort_key = self.key;
        options.sort_direction = self.direction;
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct SortEntry {
    key: String,
    direction: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SortFile {
    #[serde(default)]
    folders: std::collections::BTreeMap<String, SortEntry>,
}

#[derive(Clone)]
pub struct SortMemory {
    path: PathBuf,
    folders: Rc<RefCell<std::collections::BTreeMap<PathBuf, SortPreference>>>,
    write_epoch: Arc<AtomicU64>,
    write_lock: Arc<Mutex<()>>,
}

impl SortMemory {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("stoa")
            .join(SORT_FILE)
    }

    pub fn load(path: PathBuf) -> Self {
        let folders = read_folders(&path);
        Self {
            path,
            folders: Rc::new(RefCell::new(folders)),
            write_epoch: Arc::new(AtomicU64::new(0)),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn preference(&self, folder: &Path) -> Option<SortPreference> {
        self.folders.borrow().get(folder).copied()
    }

    /// Applies the remembered order for `folder`, if any, to `options`.
    pub fn apply(&self, folder: &Path, options: &mut ListOptions) -> bool {
        let Some(preference) = self.preference(folder) else {
            return false;
        };
        preference.apply(options);
        true
    }

    pub fn remember(&self, folder: &Path, options: &ListOptions, executor: &BackgroundExecutor) {
        if !self.record(folder, options) {
            return;
        }
        let Ok(bytes) = self.encoded() else {
            tracing::warn!("failed to encode sort preferences");
            return;
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        let timer = executor.clone();
        executor
            .spawn(async move {
                timer.timer(WRITE_DEBOUNCE).await;
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = write_file(&path, &bytes) {
                    tracing::warn!("failed to save sort preferences: {error}");
                }
            })
            .detach();
    }

    /// Stores the order for `folder` in memory. The caller owns persistence.
    pub fn record(&self, folder: &Path, options: &ListOptions) -> bool {
        let preference = SortPreference::from_options(options);
        if self.folders.borrow().get(folder) == Some(&preference) {
            return false;
        }
        self.folders
            .borrow_mut()
            .insert(folder.to_path_buf(), preference);
        true
    }

    fn encoded(&self) -> io::Result<Vec<u8>> {
        let mut file = SortFile::default();
        for (folder, preference) in self.folders.borrow().iter() {
            file.folders.insert(
                pathcode::encode(folder),
                SortEntry {
                    key: preference.key.as_str().to_owned(),
                    direction: preference.direction.as_str().to_owned(),
                },
            );
        }
        toml::to_string_pretty(&file)
            .map(String::into_bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }
}

fn read_folders(path: &Path) -> std::collections::BTreeMap<PathBuf, SortPreference> {
    let Some(file) = fs::read_to_string(path)
        .ok()
        .and_then(|contents| toml::from_str::<SortFile>(&contents).ok())
    else {
        return std::collections::BTreeMap::new();
    };
    file.folders
        .into_iter()
        .filter_map(|(encoded, entry)| {
            Some((
                pathcode::decode(&encoded)?,
                SortPreference {
                    key: parse_key(&entry.key)?,
                    direction: parse_direction(&entry.direction)?,
                },
            ))
        })
        .collect()
}

fn parse_key(value: &str) -> Option<SortKey> {
    SortKey::parse(value).ok()
}

fn parse_direction(value: &str) -> Option<SortDirection> {
    SortDirection::parse(value).ok()
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn options(key: SortKey, direction: SortDirection) -> ListOptions {
        ListOptions {
            sort_key: key,
            sort_direction: direction,
            ..ListOptions::default()
        }
    }

    #[test]
    fn remembers_orders_per_exact_folder() {
        let memory = SortMemory::load(PathBuf::from("/nonexistent/sort.toml"));
        let downloads = Path::new("/home/user/Downloads");
        let photos = Path::new("/home/user/Photos");

        memory.record(
            downloads,
            &options(SortKey::Modified, SortDirection::Descending),
        );
        assert_eq!(
            memory.preference(downloads),
            Some(SortPreference {
                key: SortKey::Modified,
                direction: SortDirection::Descending,
            })
        );
        assert_eq!(memory.preference(photos), None);
    }

    #[test]
    fn applies_a_remembered_order_to_fresh_options() {
        let memory = SortMemory::load(PathBuf::from("/nonexistent/sort.toml"));
        let folder = Path::new("/home/user/Downloads");
        memory.record(folder, &options(SortKey::Size, SortDirection::Ascending));

        let mut options = ListOptions::default();
        assert!(memory.apply(folder, &mut options));
        assert_eq!(options.sort_key, SortKey::Size);
        assert_eq!(options.sort_direction, SortDirection::Ascending);
    }
}
