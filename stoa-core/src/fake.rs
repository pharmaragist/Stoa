use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use std::sync::atomic::Ordering;

use crate::api::{
    ApplyOptions, Backend, Conflict, ConflictReason, CoreError, CoreResult, Entry, EntryId,
    EntryKind, INVALID_UNDO_TOKEN, ListOptions, Operation, Plan, Progress, ProgressSink,
    SortDirection, SortKey, UndoToken, WatchSink,
};
use crate::lock_or_recover;
use crate::undo::UndoStack;

pub struct FakeBackend {
    entries: Mutex<HashMap<PathBuf, Entry>>,
    undo: Mutex<UndoStack>,
    next_id: Mutex<EntryId>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    /// Deterministic trash key for an exact source path. Slashes are escaped
    /// so two same-named entries in different directories stay distinct.
    fn trash_key(path: &Path) -> PathBuf {
        let mut bytes = b"/.Trash/".to_vec();
        bytes.extend(
            path.as_os_str()
                .as_bytes()
                .iter()
                .map(|byte| if *byte == b'/' { 1 } else { *byte }),
        );
        PathBuf::from(OsString::from_vec(bytes))
    }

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
            undo: Mutex::new(UndoStack::new()),
            next_id: Mutex::new(1),
        }
    }

    pub fn seed(&self, entries: Vec<Entry>) {
        let mut store = lock_or_recover(&self.entries);
        let mut next = lock_or_recover(&self.next_id);
        for mut entry in entries {
            entry.id = *next;
            *next += 1;
            store.insert(entry.path.clone(), entry);
        }
    }

    fn inverses(operation: &Operation) -> Vec<Operation> {
        match operation {
            Operation::CreateFolder { path } => vec![Operation::Delete {
                paths: vec![path.clone()],
            }],
            Operation::Rename { from, to } => vec![Operation::Rename {
                from: to.clone(),
                to: from.clone(),
            }],
            Operation::Copy { from: _, to } => vec![Operation::Delete {
                paths: vec![to.clone()],
            }],
            Operation::Move { from, to } => vec![Operation::Move {
                from: to.clone(),
                to: from.clone(),
            }],
            Operation::Trash { paths } => paths
                .iter()
                .map(|path| Operation::RestoreFromTrash {
                    from: Self::trash_key(path),
                    to: path.clone(),
                })
                .collect(),
            Operation::Delete { .. } => Vec::new(),
            Operation::RestoreFromTrash { to, .. } => vec![Operation::Trash {
                paths: vec![to.clone()],
            }],
        }
    }

    fn apply_plan(&self, plan: &Plan, progress: ProgressSink) -> CoreResult<Vec<Operation>> {
        if let Some(conflict) = plan.conflicts.first() {
            return Err(CoreError::Conflict {
                path: conflict.path.clone(),
                reason: conflict.reason,
            });
        }

        let total = plan.steps.len() as u64;
        let mut inverse = Vec::new();
        let mut running = Vec::new();
        {
            let mut store = lock_or_recover(&self.entries);
            let mut next = lock_or_recover(&self.next_id);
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
                    Operation::Trash { paths } => {
                        for path in paths {
                            if let Some(mut entry) = store.remove(path) {
                                let key = Self::trash_key(path);
                                entry.path = key.clone();
                                store.insert(key, entry);
                            }
                        }
                    }
                    Operation::Delete { paths } => {
                        for path in paths {
                            store.remove(path);
                        }
                    }
                }
                inverse.extend(Self::inverses(step));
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
        Self::emit(
            &progress,
            crate::api::OperationState::Done,
            total,
            total,
            None,
        );
        Ok(inverse)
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
        let store = lock_or_recover(&self.entries);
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
        operation.validate()?;
        let store = lock_or_recover(&self.entries);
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
                if from == to {
                    conflicts.push(Conflict {
                        path: to.clone(),
                        reason: ConflictReason::SameFile,
                    });
                } else {
                    let from_trash = matches!(operation, Operation::RestoreFromTrash { .. });
                    if !from_trash && !store.contains_key(from) {
                        conflicts.push(Conflict {
                            path: from.clone(),
                            reason: ConflictReason::MissingSource,
                        });
                    }
                    if store.contains_key(to) {
                        conflicts.push(Conflict {
                            path: to.clone(),
                            reason: ConflictReason::Exists,
                        });
                    }
                    let from_directory = store
                        .get(from)
                        .is_some_and(|entry| entry.kind == EntryKind::Directory);
                    if (from_directory || from_trash) && to.starts_with(from) {
                        conflicts.push(Conflict {
                            path: to.clone(),
                            reason: ConflictReason::DestinationInsideSource,
                        });
                    }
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
        let inverse = self.apply_plan(plan, progress)?;
        if !plan.operation.is_undoable() || inverse.is_empty() {
            return Ok(INVALID_UNDO_TOKEN);
        }
        Ok(lock_or_recover(&self.undo).push(inverse))
    }

    fn apply_with_options(
        &self,
        plan: &Plan,
        progress: ProgressSink,
        options: ApplyOptions,
    ) -> CoreResult<UndoToken> {
        if options.cancel.load(Ordering::SeqCst) {
            return Err(CoreError::Cancelled);
        }
        self.apply(plan, progress)
    }

    fn undo(&self, token: UndoToken) -> CoreResult<()> {
        let mut undo = lock_or_recover(&self.undo);
        let steps = undo.peek(token)?;
        let noop: ProgressSink = std::sync::Arc::new(|_| {});
        for step in steps.iter().rev() {
            let plan = self.plan(step)?;
            self.apply_plan(&plan, noop.clone())?;
        }
        undo.pop(token)?;
        Ok(())
    }

    fn watch(&self, _path: &Path, _sink: WatchSink) -> CoreResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn entry(path: &str, kind: EntryKind) -> Entry {
        Entry {
            id: 0,
            name: PathBuf::from(path)
                .file_name()
                .map(OsString::from)
                .unwrap_or_default(),
            path: PathBuf::from(path),
            kind,
            size: 0,
            modified: 0,
        }
    }

    fn noop() -> ProgressSink {
        std::sync::Arc::new(|_: Progress| {})
    }

    fn apply_operation(backend: &FakeBackend, operation: Operation) -> UndoToken {
        let plan = backend.plan(&operation).expect("plan");
        backend.apply(&plan, noop()).expect("apply")
    }

    #[test]
    fn permanent_delete_returns_invalid_token() {
        let backend = FakeBackend::new();
        backend.seed(vec![entry("/gone", EntryKind::File)]);
        let token = apply_operation(
            &backend,
            Operation::Delete {
                paths: vec![PathBuf::from("/gone")],
            },
        );
        assert_eq!(token, INVALID_UNDO_TOKEN);
        assert!(matches!(backend.undo(token), Err(CoreError::Invalid(_))));
        assert!(
            backend
                .list(Path::new("/"), &ListOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn undo_is_lifo_and_tokens_cannot_be_replayed() {
        let backend = FakeBackend::new();
        backend.seed(vec![
            entry("/a", EntryKind::File),
            entry("/b", EntryKind::File),
        ]);
        let first = apply_operation(
            &backend,
            Operation::Rename {
                from: PathBuf::from("/a"),
                to: PathBuf::from("/renamed-a"),
            },
        );
        let second = apply_operation(
            &backend,
            Operation::Rename {
                from: PathBuf::from("/b"),
                to: PathBuf::from("/renamed-b"),
            },
        );
        assert_eq!(second, first + 1);

        assert!(backend.undo(first).is_err());
        assert!(backend.undo(second).is_ok());
        assert!(backend.undo(first).is_ok());
        assert!(backend.undo(second).is_err());
    }

    #[test]
    fn undo_trash_restores_every_path() {
        let backend = FakeBackend::new();
        backend.seed(vec![
            entry("/one", EntryKind::File),
            entry("/two", EntryKind::File),
        ]);
        let token = apply_operation(
            &backend,
            Operation::Trash {
                paths: vec![PathBuf::from("/one"), PathBuf::from("/two")],
            },
        );
        assert_ne!(token, INVALID_UNDO_TOKEN);
        assert!(
            backend
                .list(Path::new("/"), &ListOptions::default())
                .unwrap()
                .is_empty()
        );

        backend.undo(token).expect("undo trash");
        let names: Vec<_> = backend
            .list(Path::new("/"), &ListOptions::default())
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, vec![OsString::from("one"), OsString::from("two")]);
    }

    #[test]
    fn same_file_plan_does_not_report_other_conflicts() {
        let backend = FakeBackend::new();
        let file = PathBuf::from("/file");
        backend.seed(vec![entry("/file", EntryKind::File)]);
        let planned = backend
            .plan(&Operation::Copy {
                from: file.clone(),
                to: file.clone(),
            })
            .unwrap();
        assert_eq!(planned.conflicts.len(), 1);
        assert_eq!(planned.conflicts[0].reason, ConflictReason::SameFile);
    }
}
