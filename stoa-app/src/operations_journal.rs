//! Persistent journal for unfinished and paused file operations.
//!
//! All paths are encoded through [`crate::pathcode`] so non-UTF-8 Unix paths
//! survive restarts losslessly. Entries are written atomically (temp file +
//! rename) on every lifecycle transition so a sudden exit or crash leaves the
//! queue recoverable on the next launch.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use stoa_core::api::{ConflictResolution, Operation};

use crate::pathcode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedOperation {
    pub id: u64,
    pub operation: Operation,
    pub resolution: ConflictResolution,
    pub paused: bool,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct JournalFile {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    operations: Vec<StoredEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredEntry {
    id: u64,
    kind: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    resolution: String,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    done: u64,
    #[serde(default)]
    total: u64,
}

impl StoredEntry {
    fn from_saved(saved: &SavedOperation) -> Self {
        let mut entry = Self {
            id: saved.id,
            kind: String::new(),
            from: None,
            to: None,
            path: None,
            paths: Vec::new(),
            resolution: encode_resolution(saved.resolution).to_owned(),
            paused: saved.paused,
            done: saved.done,
            total: saved.total,
        };
        match &saved.operation {
            Operation::CreateFolder { path } => {
                entry.kind = "create_folder".to_owned();
                entry.path = Some(pathcode::encode(path));
            }
            Operation::Rename { from, to } => {
                entry.kind = "rename".to_owned();
                entry.from = Some(pathcode::encode(from));
                entry.to = Some(pathcode::encode(to));
            }
            Operation::Copy { from, to } => {
                entry.kind = "copy".to_owned();
                entry.from = Some(pathcode::encode(from));
                entry.to = Some(pathcode::encode(to));
            }
            Operation::Move { from, to } => {
                entry.kind = "move".to_owned();
                entry.from = Some(pathcode::encode(from));
                entry.to = Some(pathcode::encode(to));
            }
            Operation::Trash { paths } => {
                entry.kind = "trash".to_owned();
                entry.paths = paths.iter().map(|p| pathcode::encode(p)).collect();
            }
            Operation::Delete { paths } => {
                entry.kind = "delete".to_owned();
                entry.paths = paths.iter().map(|p| pathcode::encode(p)).collect();
            }
            Operation::RestoreFromTrash { from, to } => {
                entry.kind = "restore_from_trash".to_owned();
                entry.from = Some(pathcode::encode(from));
                entry.to = Some(pathcode::encode(to));
            }
        }
        entry
    }

    fn into_saved(self) -> Option<SavedOperation> {
        let operation = match self.kind.as_str() {
            "create_folder" => Operation::CreateFolder {
                path: pathcode::decode(self.path.as_deref()?)?,
            },
            "rename" => Operation::Rename {
                from: pathcode::decode(self.from.as_deref()?)?,
                to: pathcode::decode(self.to.as_deref()?)?,
            },
            "copy" => Operation::Copy {
                from: pathcode::decode(self.from.as_deref()?)?,
                to: pathcode::decode(self.to.as_deref()?)?,
            },
            "move" => Operation::Move {
                from: pathcode::decode(self.from.as_deref()?)?,
                to: pathcode::decode(self.to.as_deref()?)?,
            },
            "trash" => {
                let paths: Vec<PathBuf> = self
                    .paths
                    .iter()
                    .filter_map(|p| pathcode::decode(p))
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                Operation::Trash { paths }
            }
            "delete" => {
                let paths: Vec<PathBuf> = self
                    .paths
                    .iter()
                    .filter_map(|p| pathcode::decode(p))
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                Operation::Delete { paths }
            }
            "restore_from_trash" => Operation::RestoreFromTrash {
                from: pathcode::decode(self.from.as_deref()?)?,
                to: pathcode::decode(self.to.as_deref()?)?,
            },
            _ => return None,
        };
        Some(SavedOperation {
            id: self.id,
            operation,
            resolution: decode_resolution(&self.resolution),
            paused: true,
            done: self.done,
            total: self.total,
        })
    }
}

fn encode_resolution(resolution: ConflictResolution) -> &'static str {
    match resolution {
        ConflictResolution::Skip => "skip",
        ConflictResolution::Overwrite => "overwrite",
        ConflictResolution::Rename => "rename",
    }
}

fn decode_resolution(value: &str) -> ConflictResolution {
    match value {
        "overwrite" => ConflictResolution::Overwrite,
        "rename" => ConflictResolution::Rename,
        _ => ConflictResolution::Skip,
    }
}

pub fn default_journal_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stoa")
        .join("operations.toml")
}

pub struct OperationsJournal {
    path: PathBuf,
    next_id: u64,
    entries: Vec<SavedOperation>,
}

impl OperationsJournal {
    pub fn load_default() -> (Self, Vec<SavedOperation>) {
        Self::load(default_journal_path())
    }

    pub fn load(path: PathBuf) -> (Self, Vec<SavedOperation>) {
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|contents| toml::from_str::<JournalFile>(&contents).ok())
            .unwrap_or_default();
        let entries: Vec<SavedOperation> = parsed
            .operations
            .into_iter()
            .filter_map(StoredEntry::into_saved)
            .collect();
        let max_id = entries.iter().map(|e| e.id).max().unwrap_or(0);
        let next_id = parsed.next_id.max(max_id.saturating_add(1)).max(1);
        let recovered = entries.clone();
        (
            Self {
                path,
                next_id,
                entries,
            },
            recovered,
        )
    }

    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn record(&mut self, operation: &Operation, resolution: ConflictResolution) -> u64 {
        let id = self.allocate_id();
        self.entries.push(SavedOperation {
            id,
            operation: operation.clone(),
            resolution,
            paused: false,
            done: 0,
            total: 0,
        });
        self.persist();
        id
    }

    pub fn set_resolution(&mut self, id: u64, resolution: ConflictResolution) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id)
            && entry.resolution != resolution
        {
            entry.resolution = resolution;
            self.persist();
        }
    }

    pub fn set_paused(&mut self, id: u64, paused: bool, done: u64, total: u64) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.paused = paused;
            if total > 0 {
                entry.done = done.min(total);
                entry.total = total;
            }
            self.persist();
        }
    }

    pub fn remove(&mut self, id: u64) {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        if self.entries.len() != before {
            self.persist();
        }
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.persist();
        }
    }

    pub fn entries(&self) -> &[SavedOperation] {
        &self.entries
    }

    fn persist(&self) {
        save_file(&self.path, self.next_id, &self.entries);
    }
}

fn save_file(path: &Path, next_id: u64, entries: &[SavedOperation]) {
    if entries.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    let file = JournalFile {
        next_id,
        operations: entries.iter().map(StoredEntry::from_saved).collect(),
    };
    let Ok(contents) = toml::to_string_pretty(&file) else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        tracing::warn!(
            path = %parent.display(),
            error = %error,
            "could not create operations journal directory"
        );
        return;
    }
    let temp = path.with_extension("tmp");
    if let Err(error) = fs::write(&temp, contents) {
        tracing::warn!(
            path = %temp.display(),
            error = %error,
            "could not write operations journal"
        );
        return;
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        tracing::warn!(
            path = %path.display(),
            error = %error,
            "could not persist operations journal"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_unfinished_operations_as_paused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("operations.toml");

        let (mut journal, recovered) = OperationsJournal::load(path.clone());
        assert!(recovered.is_empty());

        let id1 = journal.record(
            &Operation::Copy {
                from: PathBuf::from("/tmp/src dir"),
                to: PathBuf::from("/tmp/dst dir"),
            },
            ConflictResolution::Overwrite,
        );
        let id2 = journal.record(
            &Operation::Move {
                from: PathBuf::from("/tmp/a.bin"),
                to: PathBuf::from("/tmp/b.bin"),
            },
            ConflictResolution::Rename,
        );
        journal.set_paused(id1, true, 42, 100);
        journal.remove(id2);

        let (_, loaded) = OperationsJournal::load(path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, id1);
        assert!(loaded[0].paused);
        assert_eq!(loaded[0].resolution, ConflictResolution::Overwrite);
        assert_eq!(loaded[0].done, 42);
        assert_eq!(loaded[0].total, 100);
    }
}
