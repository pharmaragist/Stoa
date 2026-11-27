use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::api::{
    Backend, Change, ChangeKind, Conflict, ConflictReason, CoreError, CoreResult, Entry, EntryId,
    EntryKind, ListOptions, Operation, Plan, Progress, ProgressSink, SortDirection, SortKey,
    UndoToken, WatchSink,
};

pub struct FakeBackend {
    entries: Mutex<HashMap<PathBuf, Entry>>,
    undo: Mutex<HashMap<UndoToken, Vec<Operation>>>,
    next_id: Mutex<EntryId>,
    next_token: Mutex<UndoToken>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    pub fn new() -> Self {
        let mut entries = HashMap::new();
        let root = PathBuf::from("/");
        entries.insert(
            root.clone(),
            Entry {
                id: 0,
                name: OsString::from("/"),
                path: root,
                kind: EntryKind::Directory,
                size: 0,
                modified: 0,
            },
        );
        Self {
            entries: Mutex::new(entries),
            undo: Mutex::new(HashMap::new()),
            next_id: Mutex::new(1),
            next_token: Mutex::new(1),
        }
    }

    pub fn seed(&self, entries: Vec<Entry>) {
        let mut store = self.entries.lock().unwrap();
        let mut next = self.next_id.lock().unwrap();
        for mut entry in entries {
            entry.id = *next;
            *next += 1;
            store.insert(entry.path.clone(), entry);
        }
    }

    fn inverse(operation: &Operation) -> Option<Operation> {
        match operation {
            Operation::CreateFolder { path } => Some(Operation::Delete {
                paths: vec![path.clone()],
            }),
            Operation::Rename { from, to } => Some(Operation::Rename {
                from: to.clone(),
                to: from.clone(),
            }),
            Operation::Copy { from: _, to } => Some(Operation::Delete {
                paths: vec![to.clone()],
            }),
            Operation::Move { from, to } => Some(Operation::Move {
                from: to.clone(),
                to: from.clone(),
            }),
            Operation::Trash { paths } => Some(Operation::RestoreFromTrash {
                from: PathBuf::from("/.Trash"),
                to: paths
                    .first()
                    .cloned()
                    .unwrap_or_else(|| PathBuf::from("/.Trash")),
            }),
            Operation::Delete { .. } => None,
            Operation::RestoreFromTrash { to, .. } => Some(Operation::Trash {
                paths: vec![to.clone()],
            }),
        }
    }

    fn emit(
        progress: &ProgressSink,
        state: crate::api::OperationState,
        done: u64,
        total: u64,
        path: Option<PathBuf>,
    ) {
        progress(Progress {
            state,
            done,
            total,
            path,
        });
    }
}

impl Backend for FakeBackend {
    fn list(&self, path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>> {
        let store = self.entries.lock().unwrap();
        let mut result: Vec<Entry> = store
            .values()
            .filter(|entry| entry.path.parent() == Some(path))
            .filter(|entry| options.show_hidden || !entry.name.to_string_lossy().starts_with('.'))
            .cloned()
            .collect();

        result.sort_by(|a, b| {
            let key_order = match options.sort_key {
                SortKey::Name => a.name.cmp(&b.name),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Modified => a.modified.cmp(&b.modified),
                SortKey::Kind => a.kind.cmp(&b.kind),
            };
            match options.sort_direction {
                SortDirection::Ascending => key_order,
                SortDirection::Descending => key_order.reverse(),
            }
        });

        result.sort_by_key(|entry| match entry.kind {
            EntryKind::Directory => 0,
            _ => 1,
        });
        Ok(result)
    }

    fn plan(&self, operation: &Operation) -> CoreResult<Plan> {
        let store = self.entries.lock().unwrap();
        let mut conflicts = Vec::new();
        match operation {
            Operation::CreateFolder { path } => {
                if store.contains_key(path) {
                    conflicts.push(Conflict {
                        path: path.clone(),
                        reason: ConflictReason::Exists,
                    });
                }
            }
            Operation::Rename { from, to }
            | Operation::Move { from, to }
            | Operation::Copy { from, to }
            | Operation::RestoreFromTrash { from, to } => {
                if !store.contains_key(from) {
                    conflicts.push(Conflict {
                        path: from.clone(),
                        reason: ConflictReason::MissingSource,
                    });
                }
                if from == to {
                    conflicts.push(Conflict {
                        path: to.clone(),
                        reason: ConflictReason::SameFile,
                    });
                }
                if store.contains_key(to) {
                    conflicts.push(Conflict {
                        path: to.clone(),
                        reason: ConflictReason::Exists,
                    });
                }
                if to.starts_with(from) {
                    conflicts.push(Conflict {
                        path: to.clone(),
                        reason: ConflictReason::DestinationInsideSource,
                    });
                }
            }
            Operation::Trash { paths } | Operation::Delete { paths } => {
                for path in paths {
                    if !store.contains_key(path) {
                        conflicts.push(Conflict {
                            path: path.clone(),
                            reason: ConflictReason::MissingSource,
                        });
                    }
                }
            }
        }
        Ok(Plan {
            operation: operation.clone(),
            steps: vec![operation.clone()],
            conflicts,
        })
    }

    fn apply(&self, plan: &Plan, progress: ProgressSink) -> CoreResult<UndoToken> {
        if !plan.conflicts.is_empty() {
            return Err(CoreError::Conflict {
                path: plan.conflicts[0].path.clone(),
                reason: plan.conflicts[0].reason,
            });
        }

        let total = plan.steps.len() as u64;
        let mut inverse = Vec::new();
        let mut running = Vec::new();
        {
            let mut store = self.entries.lock().unwrap();
            let mut next = self.next_id.lock().unwrap();
            for (ix, step) in plan.steps.iter().enumerate() {
                running.push(ix as u64);
                match step {
                    Operation::CreateFolder { path } => {
                        let kind = EntryKind::Directory;
                        let name = path.file_name().map(OsString::from).unwrap_or_default();
                        store.insert(
                            path.clone(),
                            Entry {
                                id: *next,
                                name,
                                path: path.clone(),
                                kind,
                                size: 0,
                                modified: 0,
                            },
                        );
                        *next += 1;
                    }
                    Operation::Rename { from, to }
                    | Operation::Move { from, to }
                    | Operation::RestoreFromTrash { from, to } => {
                        if let Some(mut entry) = store.remove(from) {
                            entry.path = to.clone();
                            entry.name = to.file_name().map(OsString::from).unwrap_or_default();
                            store.insert(to.clone(), entry);
                        }
                    }
                    Operation::Copy { from, to } => {
                        if let Some(mut entry) = store.get(from).cloned() {
                            entry.path = to.clone();
                            entry.id = *next;
                            *next += 1;
                            store.insert(to.clone(), entry);
                        }
                    }
                    Operation::Trash { paths } | Operation::Delete { paths } => {
                        for path in paths {
                            store.remove(path);
                        }
                    }
                }
                if let Some(op) = Self::inverse(step) {
                    inverse.push(op);
                }
            }
        }

        for done in running {
            Self::emit(
                &progress,
                crate::api::OperationState::Running,
                done,
                total,
                None,
            );
        }

        let token = {
            let mut next = self.next_token.lock().unwrap();
            let token = *next;
            *next += 1;
            token
        };
        self.undo.lock().unwrap().insert(token, inverse);
        Self::emit(
            &progress,
            crate::api::OperationState::Done,
            total,
            total,
            None,
        );
        Ok(token)
    }

    fn undo(&self, token: UndoToken) -> CoreResult<()> {
        let inverse = self
            .undo
            .lock()
            .unwrap()
            .get(&token)
            .cloned()
            .ok_or_else(|| CoreError::Invalid("unknown undo token".into()))?;
        for step in inverse.iter().rev() {
            let plan = self.plan(step)?;
            let noop: ProgressSink = std::sync::Arc::new(|_| {});
            self.apply(&plan, noop)?;
        }
        self.undo.lock().unwrap().remove(&token);
        Ok(())
    }

    fn watch(&self, _path: &Path, _sink: WatchSink) -> CoreResult<()> {
        let _ = Change {
            path: PathBuf::new(),
            kind: ChangeKind::Modified,
        };
        Ok(())
    }
}
