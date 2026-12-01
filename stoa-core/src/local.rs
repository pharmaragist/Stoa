use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::api::{
    ApplyOptions, Backend, CoreError, CoreResult, Entry, INVALID_UNDO_TOKEN, ListOptions,
    Operation, Plan, ProgressSink, UndoToken, WatchSink,
};
use crate::lock_or_recover;
use crate::ops::copy_move;
use crate::ops::fs_basic;
use crate::undo::UndoStack;
use crate::watch::WatchGuard;

// Test-only pause point used to prove the undo stack lock is released while
// inverse operations touch the filesystem. Thread-local so parallel tests
// cannot consume another test's hook.
#[cfg(test)]
struct UndoPause {
    reached: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
std::thread_local! {
    static UNDO_PAUSE: std::cell::RefCell<Option<UndoPause>> = const { std::cell::RefCell::new(None) };
}

fn path_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// True when an inverse step has already taken effect, so a resumed undo can
/// skip it instead of failing on the first partially completed operation.
fn undo_step_already_done(step: &Operation) -> bool {
    match step {
        Operation::Delete { paths } | Operation::Trash { paths } => {
            paths.iter().all(|path| !path_exists(path))
        }
        Operation::Move { from, to }
        | Operation::Rename { from, to }
        | Operation::RestoreFromTrash { from, to } => !path_exists(from) && path_exists(to),
        Operation::CreateFolder { .. } | Operation::Copy { .. } => false,
    }
}

pub struct LocalBackend {
    undo: Mutex<UndoStack>,
    watch: Mutex<Option<WatchGuard>>,
}

impl Default for LocalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalBackend {
    pub fn new() -> Self {
        Self {
            undo: Mutex::new(UndoStack::new()),
            watch: Mutex::new(None),
        }
    }

    pub fn is_undo_empty(&self) -> bool {
        lock_or_recover(&self.undo).is_empty()
    }

    fn run_plan(
        &self,
        plan: &Plan,
        progress: ProgressSink,
        options: &ApplyOptions,
    ) -> CoreResult<Vec<Operation>> {
        match &plan.operation {
            Operation::Copy { .. } => copy_move::copy(plan, progress, options),
            Operation::Move { .. } => copy_move::move_(plan, progress, options),
            Operation::CreateFolder { .. }
            | Operation::Rename { .. }
            | Operation::Trash { .. }
            | Operation::Delete { .. }
            | Operation::RestoreFromTrash { .. } => fs_basic::apply(plan, progress, options),
        }
    }
}

impl Backend for LocalBackend {
    fn list(&self, path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>> {
        crate::listing::list(path, options)
    }

    fn plan(&self, operation: &Operation) -> CoreResult<Plan> {
        crate::plan::plan(operation)
    }

    fn apply(&self, plan: &Plan, progress: ProgressSink) -> CoreResult<UndoToken> {
        self.apply_with_options(plan, progress, ApplyOptions::default())
    }

    fn apply_with_options(
        &self,
        plan: &Plan,
        progress: ProgressSink,
        options: ApplyOptions,
    ) -> CoreResult<UndoToken> {
        let inverses = self.run_plan(plan, progress, &options)?;
        if !plan.operation.is_undoable() || inverses.is_empty() {
            return Ok(INVALID_UNDO_TOKEN);
        }
        Ok(lock_or_recover(&self.undo).push(inverses))
    }

    fn undo(&self, token: UndoToken) -> CoreResult<()> {
        // Snapshot under the lock, then release it before any planning or IO.
        // The guard is a temporary and is dropped at the end of this statement.
        let steps = lock_or_recover(&self.undo).peek(token)?;

        #[cfg(test)]
        let pause = UNDO_PAUSE.with(|slot| slot.borrow_mut().take());
        #[cfg(test)]
        if let Some(pause) = pause {
            let _ = pause.reached.send(());
            let _ = pause.resume.recv_timeout(std::time::Duration::from_secs(5));
        }

        let options = ApplyOptions::default();
        let noop: ProgressSink = Arc::new(|_| {});
        for step in steps.iter().rev() {
            // A previous undo may have stopped part-way through. Steps whose
            // effect is already visible are skipped so a retry resumes instead
            // of failing on the first completed inverse.
            if undo_step_already_done(step) {
                continue;
            }
            let plan = self.plan(step)?;
            if let Some(conflict) = plan.conflicts.first() {
                return Err(CoreError::Conflict {
                    path: conflict.path.clone(),
                    reason: conflict.reason,
                });
            }
            self.run_plan(&plan, noop.clone(), &options)?;
        }
        // UndoStack::pop re-checks that this token is still the top of the
        // single linear stack before removing it: a stale token cannot pop a
        // newer entry that was pushed while the inverses were running.
        lock_or_recover(&self.undo).pop(token)?;
        Ok(())
    }

    fn watch(&self, path: &Path, sink: WatchSink) -> CoreResult<()> {
        let guard = crate::watch::watch(path, sink)?;
        let previous = lock_or_recover(&self.watch).replace(guard);
        drop(previous);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use tempfile::tempdir;

    use super::{LocalBackend, UNDO_PAUSE, UndoPause};
    use crate::api::{
        Backend, ConflictReason, CoreError, INVALID_UNDO_TOKEN, ListOptions, Operation, Plan,
        ProgressSink, WatchSink,
    };

    fn plan_for(operation: Operation) -> Plan {
        Plan {
            operation: operation.clone(),
            steps: vec![operation],
            conflicts: Vec::new(),
        }
    }

    fn noop() -> ProgressSink {
        Arc::new(|_| {})
    }

    #[test]
    fn missing_directory_and_source_are_typed_errors() {
        let root = tempdir().unwrap();
        let missing_dir = root.path().join("absent-dir");
        let backend = LocalBackend::new();

        let error = backend
            .list(&missing_dir, &ListOptions::default())
            .unwrap_err();
        assert!(
            matches!(error, CoreError::NotFound(ref path) if path.as_path() == missing_dir.as_path())
        );

        let missing_source = root.path().join("absent.txt");
        let plan = plan_for(Operation::Copy {
            from: missing_source.clone(),
            to: root.path().join("copy.txt"),
        });
        let error = backend.apply(&plan, noop()).unwrap_err();
        assert!(
            matches!(error, CoreError::NotFound(ref path) if path.as_path() == missing_source.as_path())
                || matches!(
                    error,
                    CoreError::Conflict {
                        ref path,
                        reason: ConflictReason::MissingSource
                    } if path.as_path() == missing_source.as_path()
                ),
            "unexpected error: {error:?}"
        );
        assert!(backend.is_undo_empty());
    }

    #[test]
    fn permission_conflict_is_reported_without_panicking() {
        let root = tempdir().unwrap();
        let source = root.path().join("source.txt");
        fs::write(&source, b"payload").unwrap();
        let locked = root.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let to = locked.join("copy.txt");

        let backend = LocalBackend::new();
        let operation = Operation::Copy {
            from: source.clone(),
            to,
        };
        let plan = backend.plan(&operation).unwrap();
        assert!(plan.conflicts.iter().any(|conflict| {
            conflict.path.as_path() == locked.as_path()
                && conflict.reason == ConflictReason::PermissionDenied
        }));
        match backend.apply(&plan, noop()) {
            Ok(_) | Err(CoreError::PermissionDenied(_)) | Err(CoreError::Conflict { .. }) => {}
            Err(error) => panic!("unexpected error: {error:?}"),
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn symlink_loops_do_not_panic_and_are_copied_as_links() {
        let root = tempdir().unwrap();
        let from = root.path().join("source");
        let to = root.path().join("destination");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("payload.txt"), b"payload").unwrap();
        symlink("loop-b", from.join("loop-a")).unwrap();
        symlink("loop-a", from.join("loop-b")).unwrap();
        symlink("nowhere", from.join("broken")).unwrap();

        let backend = LocalBackend::new();
        let operation = Operation::Copy {
            from: from.clone(),
            to: to.clone(),
        };
        let plan = backend.plan(&operation).unwrap();
        assert!(plan.conflicts.is_empty());
        backend.apply(&plan, noop()).unwrap();

        assert_eq!(fs::read(to.join("payload.txt")).unwrap(), b"payload");
        assert_eq!(
            fs::read_link(to.join("loop-a")).unwrap(),
            PathBuf::from("loop-b")
        );
        assert_eq!(
            fs::read_link(to.join("loop-b")).unwrap(),
            PathBuf::from("loop-a")
        );
        assert!(
            fs::symlink_metadata(to.join("broken"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn non_utf8_copy_uses_temp_then_rename_and_leaves_no_temporaries() {
        let root = tempdir().unwrap();
        let from_name = OsString::from_vec(b"source-\xff.txt".to_vec());
        let to_name = OsString::from_vec(b"copy-\xfe.txt".to_vec());
        let from = root.path().join(&from_name);
        let to = root.path().join(&to_name);
        fs::write(&from, b"raw bytes").unwrap();

        let backend = LocalBackend::new();
        let operation = Operation::Copy {
            from: from.clone(),
            to: to.clone(),
        };
        let plan = backend.plan(&operation).unwrap();
        let token = backend.apply(&plan, noop()).unwrap();
        assert!(token > INVALID_UNDO_TOKEN);

        assert_eq!(fs::read(&to).unwrap(), b"raw bytes");
        assert_eq!(fs::read(&from).unwrap(), b"raw bytes");
        assert_eq!(to.file_name().unwrap().as_bytes(), &b"copy-\xfe.txt"[..]);

        let temporaries: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().as_bytes().starts_with(b".stoa-copy-"))
            .collect();
        assert!(
            temporaries.is_empty(),
            "leftover temporary files: {temporaries:?}"
        );

        backend.undo(token).unwrap();
        assert!(fs::symlink_metadata(&to).is_err());
        assert_eq!(fs::read(&from).unwrap(), b"raw bytes");
    }

    #[test]
    fn cross_device_copy_preserves_content_without_rename() {
        let Ok(source_root) = tempfile::Builder::new()
            .prefix("stoa-local-")
            .tempdir_in("/dev/shm")
        else {
            eprintln!("SKIP cross-device: /dev/shm unavailable");
            return;
        };
        let destination_root = tempdir().unwrap();
        if fs::metadata(source_root.path()).unwrap().dev()
            == fs::metadata(destination_root.path()).unwrap().dev()
        {
            eprintln!("SKIP cross-device: source and destination share a filesystem");
            return;
        }

        let from = source_root.path().join("payload.bin");
        let to = destination_root.path().join("payload.bin");
        fs::write(&from, b"cross device payload").unwrap();

        let backend = LocalBackend::new();
        let operation = Operation::Copy {
            from: from.clone(),
            to: to.clone(),
        };
        let plan = backend.plan(&operation).unwrap();
        backend.apply(&plan, noop()).unwrap();

        assert_eq!(fs::read(&to).unwrap(), b"cross device payload");
        assert_eq!(fs::read(&from).unwrap(), b"cross device payload");
    }

    #[test]
    fn watch_reports_missing_path_and_registers_a_valid_directory() {
        let root = tempdir().unwrap();
        let missing = root.path().join("absent");
        let sink: WatchSink = Arc::new(|_| {});
        let backend = LocalBackend::new();

        match backend.watch(&missing, sink.clone()) {
            Err(CoreError::NotFound(path)) => {
                assert_eq!(path.as_path(), missing.as_path());
            }
            Err(CoreError::Invalid(_)) => {}
            other => panic!("expected a typed watch error, got {other:?}"),
        }
        assert!(backend.watch(root.path(), sink).is_ok());
    }

    #[test]
    fn watch_replaces_the_previous_guard() {
        let root = tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        let first_sink: WatchSink = Arc::new(|_| {});
        let second_sink: WatchSink = Arc::new(|_| {});
        let backend = LocalBackend::new();

        assert!(backend.watch(&first, first_sink.clone()).is_ok());
        assert_eq!(Arc::strong_count(&first_sink), 2);
        assert!(backend.watch(&second, second_sink.clone()).is_ok());
        assert_eq!(Arc::strong_count(&first_sink), 1);
        assert_eq!(Arc::strong_count(&second_sink), 2);
        assert!(backend.watch.lock().unwrap().is_some());
    }

    #[test]
    fn poisoned_locks_are_recovered_without_panicking() {
        let backend = Arc::new(LocalBackend::new());

        let undo_target = Arc::clone(&backend);
        let _ = std::thread::spawn(move || {
            let _guard = undo_target.undo.lock().unwrap();
            panic!("poison undo lock");
        })
        .join();

        let watch_target = Arc::clone(&backend);
        let _ = std::thread::spawn(move || {
            let _guard = watch_target.watch.lock().unwrap();
            panic!("poison watch lock");
        })
        .join();

        assert!(backend.is_undo_empty());

        let root = tempdir().unwrap();
        let folder = root.path().join("folder");
        let plan = plan_for(Operation::CreateFolder {
            path: folder.clone(),
        });
        let token = backend.apply(&plan, noop()).unwrap();
        assert!(token > INVALID_UNDO_TOKEN);
        assert!(folder.is_dir());

        let sink: WatchSink = Arc::new(|_| {});
        assert!(backend.watch(root.path(), sink).is_ok());
    }

    #[test]
    fn undo_releases_stack_lock_and_refuses_to_pop_a_stale_token() {
        let backend = Arc::new(LocalBackend::new());
        let root = tempdir().unwrap();
        let folder = root.path().join("folder");
        let plan = plan_for(Operation::CreateFolder {
            path: folder.clone(),
        });
        let token = backend.apply(&plan, noop()).unwrap();
        assert!(folder.is_dir());

        let (reached_tx, reached_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();

        let worker = Arc::clone(&backend);
        let handle = std::thread::spawn(move || {
            UNDO_PAUSE.with(|slot| {
                *slot.borrow_mut() = Some(UndoPause {
                    reached: reached_tx,
                    resume: resume_rx,
                });
            });
            worker.undo(token)
        });

        reached_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("undo did not reach the unlocked IO phase");

        // The snapshot is taken, but the inverses have not run yet. The stack
        // lock must already be free for another operation.
        assert!(backend.undo.try_lock().is_ok());

        let other = root.path().join("other");
        let other_plan = plan_for(Operation::CreateFolder {
            path: other.clone(),
        });
        let other_token = backend.apply(&other_plan, noop()).unwrap();
        assert!(other_token > token);

        let _ = resume_tx.send(());
        let result = handle.join().unwrap();
        assert!(
            matches!(result, Err(CoreError::Invalid(_))),
            "a stale token must not pop the newer entry: {result:?}"
        );

        assert!(!folder.exists());
        assert!(other.is_dir());
        backend.undo(other_token).unwrap();
        assert!(!other.exists());
    }

    #[test]
    fn undo_resumes_past_steps_that_already_took_effect() {
        let backend = LocalBackend::new();
        let root = tempdir().unwrap();
        let first_from = root.path().join("first.source");
        let first_to = root.path().join("first.copy");
        let second_from = root.path().join("second.source");
        let second_to = root.path().join("second.copy");
        fs::write(&first_from, b"first").unwrap();
        fs::write(&second_from, b"second").unwrap();
        let plan = Plan {
            operation: Operation::Copy {
                from: first_from,
                to: first_to.clone(),
            },
            steps: vec![
                Operation::Copy {
                    from: root.path().join("first.source"),
                    to: first_to.clone(),
                },
                Operation::Copy {
                    from: second_from,
                    to: second_to.clone(),
                },
            ],
            conflicts: Vec::new(),
        };
        let token = backend.apply(&plan, noop()).unwrap();
        assert!(first_to.exists());
        assert!(second_to.exists());

        // Simulate an undo that stopped after reversing the second step.
        fs::remove_file(&second_to).unwrap();

        backend.undo(token).unwrap();
        assert!(!first_to.exists());
        assert!(backend.is_undo_empty());
    }
}
