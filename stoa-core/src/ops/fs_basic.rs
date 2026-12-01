use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::api::{
    ApplyOptions, CancelHandle, ConflictReason, CoreError, CoreResult, Operation, OperationState,
    Plan, Progress, ProgressSink,
};
use crate::error::classify_io;

pub fn apply(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    if let Some(conflict) = plan.conflicts.first() {
        return Err(CoreError::Conflict {
            path: conflict.path.clone(),
            reason: conflict.reason,
        });
    }

    let steps = if plan.steps.is_empty() {
        vec![plan.operation.clone()]
    } else {
        plan.steps.clone()
    };
    let total: u64 = steps
        .iter()
        .fold(0u64, |sum, step| sum.saturating_add(step_weight(step)));
    let mut done = 0u64;
    emit(&progress, OperationState::Running, done, total, None);
    let mut inverses = Vec::new();

    for step in &steps {
        match step {
            Operation::CreateFolder { path } => {
                check_cancel(&options.cancel, &progress, done, total, Some(path.clone()))?;
                if let Err(error) = ensure_well_formed(path) {
                    return Err(failed(&progress, done, total, Some(path.clone()), error));
                }
                if let Err(error) = ensure_absent(path) {
                    return Err(failed(&progress, done, total, Some(path.clone()), error));
                }
                if let Err(error) = fs::create_dir(path) {
                    return Err(failed(
                        &progress,
                        done,
                        total,
                        Some(path.clone()),
                        classify_io(path, error),
                    ));
                }
                inverses.push(Operation::Delete {
                    paths: vec![path.clone()],
                });
                done = done.saturating_add(1);
                emit(
                    &progress,
                    OperationState::Running,
                    done,
                    total,
                    Some(path.clone()),
                );
            }
            Operation::Rename { from, to } => {
                check_cancel(&options.cancel, &progress, done, total, Some(from.clone()))?;
                for path in [from, to] {
                    if let Err(error) = ensure_well_formed(path) {
                        return Err(failed(&progress, done, total, Some(path.clone()), error));
                    }
                }
                let source = match ensure_present(from) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        return Err(failed(&progress, done, total, Some(from.clone()), error));
                    }
                };
                if from == to {
                    return Err(failed(
                        &progress,
                        done,
                        total,
                        Some(to.clone()),
                        CoreError::Conflict {
                            path: to.clone(),
                            reason: ConflictReason::SameFile,
                        },
                    ));
                }
                if source.is_dir() && to.starts_with(from) {
                    return Err(failed(
                        &progress,
                        done,
                        total,
                        Some(to.clone()),
                        CoreError::Conflict {
                            path: to.clone(),
                            reason: ConflictReason::DestinationInsideSource,
                        },
                    ));
                }
                if let Err(error) = ensure_absent(to) {
                    return Err(failed(&progress, done, total, Some(to.clone()), error));
                }
                if let Err(error) = fs::rename(from, to) {
                    return Err(failed(
                        &progress,
                        done,
                        total,
                        Some(from.clone()),
                        map_rename_error(from, to, error),
                    ));
                }
                inverses.push(Operation::Rename {
                    from: to.clone(),
                    to: from.clone(),
                });
                done = done.saturating_add(1);
                emit(
                    &progress,
                    OperationState::Running,
                    done,
                    total,
                    Some(to.clone()),
                );
            }
            Operation::Trash { paths } => {
                let mut seen = match trash::os_limited::list() {
                    Ok(items) => items
                        .into_iter()
                        .map(|item| item.id)
                        .collect::<HashSet<_>>(),
                    Err(error) => {
                        return Err(failed(&progress, done, total, None, trash_error(error)));
                    }
                };
                for path in paths {
                    check_cancel(&options.cancel, &progress, done, total, Some(path.clone()))?;
                    if let Err(error) = ensure_well_formed(path) {
                        return Err(failed(&progress, done, total, Some(path.clone()), error));
                    }
                    if let Err(error) = ensure_present(path) {
                        return Err(failed(&progress, done, total, Some(path.clone()), error));
                    }
                    let expected = match canonical_target(path) {
                        Ok(target) => target,
                        Err(error) => {
                            return Err(failed(&progress, done, total, Some(path.clone()), error));
                        }
                    };
                    if let Err(error) = trash::delete(path) {
                        return Err(failed(
                            &progress,
                            done,
                            total,
                            Some(path.clone()),
                            trash_error(error),
                        ));
                    }
                    let current = match trash::os_limited::list() {
                        Ok(items) => items,
                        Err(error) => {
                            return Err(failed(
                                &progress,
                                done,
                                total,
                                Some(path.clone()),
                                trash_error(error),
                            ));
                        }
                    };
                    let restored = current
                        .into_iter()
                        .filter(|item| !seen.contains(&item.id) && item.original_path() == expected)
                        .collect::<Vec<_>>();
                    if restored.is_empty() {
                        return Err(failed(
                            &progress,
                            done,
                            total,
                            Some(path.clone()),
                            CoreError::Invalid(format!(
                                "trash did not report the destination of {}",
                                path.to_string_lossy()
                            )),
                        ));
                    }
                    for item in restored {
                        let from = match trash_source(&item) {
                            Ok(source) => source,
                            Err(error) => {
                                return Err(failed(
                                    &progress,
                                    done,
                                    total,
                                    Some(path.clone()),
                                    error,
                                ));
                            }
                        };
                        seen.insert(item.id.clone());
                        inverses.push(Operation::RestoreFromTrash {
                            from,
                            to: item.original_path(),
                        });
                    }
                    done = done.saturating_add(1);
                    emit(
                        &progress,
                        OperationState::Running,
                        done,
                        total,
                        Some(path.clone()),
                    );
                }
            }
            Operation::Delete { paths } => {
                for path in paths {
                    check_cancel(&options.cancel, &progress, done, total, Some(path.clone()))?;
                    if let Err(error) = ensure_well_formed(path) {
                        return Err(failed(&progress, done, total, Some(path.clone()), error));
                    }
                    let metadata = match ensure_present(path) {
                        Ok(metadata) => metadata,
                        Err(error) => {
                            return Err(failed(&progress, done, total, Some(path.clone()), error));
                        }
                    };
                    let removed = if metadata.is_dir() {
                        fs::remove_dir_all(path)
                    } else {
                        fs::remove_file(path)
                    };
                    if let Err(error) = removed {
                        return Err(failed(
                            &progress,
                            done,
                            total,
                            Some(path.clone()),
                            classify_io(path, error),
                        ));
                    }
                    done = done.saturating_add(1);
                    emit(
                        &progress,
                        OperationState::Running,
                        done,
                        total,
                        Some(path.clone()),
                    );
                }
            }
            Operation::RestoreFromTrash { from, to } => {
                check_cancel(&options.cancel, &progress, done, total, Some(from.clone()))?;
                for path in [from, to] {
                    if let Err(error) = ensure_well_formed(path) {
                        return Err(failed(&progress, done, total, Some(path.clone()), error));
                    }
                }
                if let Err(error) = ensure_present(from) {
                    return Err(failed(&progress, done, total, Some(from.clone()), error));
                }
                if let Err(error) = ensure_absent(to) {
                    return Err(failed(&progress, done, total, Some(to.clone()), error));
                }
                if let Err(error) = fs::rename(from, to) {
                    return Err(failed(
                        &progress,
                        done,
                        total,
                        Some(from.clone()),
                        map_rename_error(from, to, error),
                    ));
                }
                let info = trash_info_path(from)?;
                match fs::remove_file(&info) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(failed(
                            &progress,
                            done,
                            total,
                            Some(info.clone()),
                            classify_io(&info, error),
                        ));
                    }
                }
                inverses.push(Operation::Trash {
                    paths: vec![to.clone()],
                });
                done = done.saturating_add(1);
                emit(
                    &progress,
                    OperationState::Running,
                    done,
                    total,
                    Some(to.clone()),
                );
            }
            Operation::Copy { .. } | Operation::Move { .. } => {
                return Err(failed(
                    &progress,
                    done,
                    total,
                    None,
                    CoreError::Invalid("unsupported operation in fs_basic".into()),
                ));
            }
        }
    }

    emit(&progress, OperationState::Done, total, total, None);
    Ok(inverses)
}

fn step_weight(step: &Operation) -> u64 {
    match step {
        Operation::Trash { paths } | Operation::Delete { paths } => {
            u64::try_from(paths.len()).unwrap_or(u64::MAX)
        }
        _ => 1,
    }
}

fn emit(
    progress: &ProgressSink,
    state: OperationState,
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

fn check_cancel(
    cancel: &CancelHandle,
    progress: &ProgressSink,
    done: u64,
    total: u64,
    path: Option<PathBuf>,
) -> CoreResult<()> {
    if cancel.load(Ordering::SeqCst) {
        emit(progress, OperationState::Cancelled, done, total, path);
        return Err(CoreError::Cancelled);
    }
    Ok(())
}

fn failed(
    progress: &ProgressSink,
    done: u64,
    total: u64,
    path: Option<PathBuf>,
    error: CoreError,
) -> CoreError {
    emit(progress, OperationState::Failed, done, total, path);
    error
}

fn ensure_absent(path: &Path) -> CoreResult<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(CoreError::AlreadyExists(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(classify_io(path, error)),
    }
}

fn ensure_present(path: &Path) -> CoreResult<fs::Metadata> {
    fs::symlink_metadata(path).map_err(|error| classify_io(path, error))
}

fn ensure_well_formed(path: &Path) -> CoreResult<()> {
    if path.as_os_str().is_empty() || path.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "path has no file name: {}",
            path.display()
        )));
    }
    Ok(())
}

fn is_cross_device(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::CrossesDevices || error.raw_os_error() == Some(18)
}

fn map_rename_error(from: &Path, to: &Path, error: std::io::Error) -> CoreError {
    if is_cross_device(&error) {
        CoreError::CrossDevice(to.to_path_buf())
    } else {
        classify_io(from, error)
    }
}

fn canonical_target(path: &Path) -> CoreResult<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(CoreError::Io)?.join(path)
    };
    let name = absolute
        .file_name()
        .ok_or_else(|| CoreError::Invalid("path has no file name".into()))?;
    let parent = absolute
        .parent()
        .ok_or_else(|| CoreError::Invalid("path has no parent".into()))?;
    let canonical = parent
        .canonicalize()
        .map_err(|error| classify_io(parent, error))?;
    Ok(canonical.join(name))
}

fn trash_info_path(from: &Path) -> CoreResult<PathBuf> {
    let name = from
        .file_name()
        .ok_or_else(|| CoreError::Invalid("trashed file has no name".into()))?;
    let root = from
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| CoreError::Invalid("trashed file has no trash folder".into()))?;
    let mut info_name = name.to_os_string();
    info_name.push(".trashinfo");
    Ok(root.join("info").join(info_name))
}

fn trash_source(item: &trash::TrashItem) -> CoreResult<PathBuf> {
    let info = Path::new(&item.id);
    let root = info
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| CoreError::Invalid("trash item id has no trash folder".into()))?;
    let name = info
        .file_stem()
        .ok_or_else(|| CoreError::Invalid("trash item id has no file name".into()))?;
    let source = root.join("files").join(name);
    ensure_present(&source)?;
    Ok(source)
}

fn trash_error(error: trash::Error) -> CoreError {
    match error {
        trash::Error::Unknown { description } => CoreError::Invalid(description),
        trash::Error::Os {
            code,
            description: _,
        } => CoreError::Io(std::io::Error::from_raw_os_error(code)),
        trash::Error::FileSystem { path, source } => classify_io(&path, source),
        trash::Error::TargetedRoot => CoreError::Invalid("cannot trash a root path".into()),
        trash::Error::CouldNotAccess { target } => {
            CoreError::PermissionDenied(PathBuf::from(target))
        }
        trash::Error::CanonicalizePath { original } => CoreError::NotFound(original),
        trash::Error::ConvertOsString { original } => CoreError::Invalid(format!(
            "trash could not encode path: {}",
            original.to_string_lossy()
        )),
        trash::Error::RestoreCollision { path, .. } => CoreError::Conflict {
            path,
            reason: ConflictReason::Exists,
        },
        trash::Error::RestoreTwins { path, .. } => CoreError::Conflict {
            path,
            reason: ConflictReason::SameFile,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tempfile::TempDir;

    use crate::api::{
        ApplyOptions, Conflict, ConflictReason, CoreError, Operation, OperationState, Plan,
        Progress, ProgressSink,
    };

    use super::{apply, map_rename_error};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn os_name(bytes: &[u8]) -> OsString {
        OsString::from_vec(bytes.to_vec())
    }

    fn plan_for(operation: Operation) -> Plan {
        Plan {
            operation,
            steps: vec![],
            conflicts: vec![],
        }
    }

    fn plan_steps(steps: Vec<Operation>) -> Plan {
        Plan {
            operation: steps.first().cloned().unwrap(),
            steps,
            conflicts: vec![],
        }
    }

    fn options(cancelled: bool) -> ApplyOptions {
        ApplyOptions {
            cancel: Arc::new(AtomicBool::new(cancelled)),
            ..ApplyOptions::default()
        }
    }

    fn recorder() -> (ProgressSink, Arc<Mutex<Vec<Progress>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = events.clone();
        let sink: ProgressSink = Arc::new(move |event| {
            sink_events.lock().unwrap().push(event);
        });
        (sink, events)
    }

    fn states(events: &Arc<Mutex<Vec<Progress>>>) -> Vec<OperationState> {
        events
            .lock()
            .unwrap()
            .iter()
            .map(|event| event.state)
            .collect()
    }

    fn assert_already_exists(error: CoreError, path: &Path) {
        match error {
            CoreError::AlreadyExists(found) => assert_eq!(&found, path),
            other => panic!("expected AlreadyExists, got {other:?}"),
        }
    }

    fn assert_not_found(error: CoreError, path: &Path) {
        match error {
            CoreError::NotFound(found) => assert_eq!(&found, path),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    fn assert_conflict(error: CoreError, path: &Path, reason: ConflictReason) {
        match error {
            CoreError::Conflict {
                path: found,
                reason: found_reason,
            } => {
                assert_eq!(&found, path);
                assert_eq!(found_reason, reason);
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
    }

    fn assert_cancelled(error: CoreError) {
        match error {
            CoreError::Cancelled => {}
            other => panic!("expected Cancelled, got {other:?}"),
        }
    }

    struct EnvGuard {
        previous: Option<OsString>,
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.previous {
                    Some(value) => std::env::set_var("XDG_DATA_HOME", value),
                    None => std::env::remove_var("XDG_DATA_HOME"),
                }
            }
        }
    }

    fn isolated_trash() -> (TempDir, EnvGuard) {
        let root = TempDir::new().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let previous = std::env::var_os("XDG_DATA_HOME");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", &data);
        }
        (root, EnvGuard { previous })
    }

    fn trash_file_path(root: &Path, name: &OsString) -> PathBuf {
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let folder = root.join("data/Trash/info");
        if folder.join(&info_name).exists() {
            return root.join("data/Trash/files").join(name);
        }
        let mut suffix_name = name.clone();
        suffix_name.push(".2.trashinfo");
        if folder.join(&suffix_name).exists() {
            let mut files_name = name.clone();
            files_name.push(".2");
            return root.join("data/Trash/files").join(files_name);
        }
        root.join("data/Trash/files").join(name)
    }

    #[test]
    fn create_folder_emits_progress_and_returns_delete_inverse() {
        let root = TempDir::new().unwrap();
        let name = os_name(b"new-\xff-folder");
        let path = root.path().join(&name);
        let (sink, events) = recorder();
        let inverses = apply(
            &plan_for(Operation::CreateFolder { path: path.clone() }),
            sink,
            &options(false),
        )
        .unwrap();
        assert!(path.is_dir());
        assert_eq!(
            inverses,
            vec![Operation::Delete {
                paths: vec![path.clone()]
            }]
        );
        assert_eq!(
            states(&events),
            vec![
                OperationState::Running,
                OperationState::Running,
                OperationState::Done
            ]
        );

        let (undo_sink, undo_events) = recorder();
        apply(
            &plan_for(Operation::Delete {
                paths: vec![path.clone()],
            }),
            undo_sink,
            &options(false),
        )
        .unwrap();
        assert!(!path.exists());
        assert_eq!(
            states(&undo_events),
            vec![
                OperationState::Running,
                OperationState::Running,
                OperationState::Done
            ]
        );
    }

    #[test]
    fn create_folder_rejects_existing_path() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("taken");
        std::fs::create_dir(&path).unwrap();
        let (sink, _) = recorder();
        let error = apply(
            &plan_for(Operation::CreateFolder { path: path.clone() }),
            sink,
            &options(false),
        )
        .unwrap_err();
        assert_already_exists(error, &path);
    }

    #[test]
    fn create_folder_honours_plan_conflicts() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("conflicted");
        let plan = Plan {
            operation: Operation::CreateFolder { path: path.clone() },
            steps: vec![],
            conflicts: vec![Conflict {
                path: path.clone(),
                reason: ConflictReason::Exists,
            }],
        };
        let (sink, _) = recorder();
        let error = apply(&plan, sink, &options(false)).unwrap_err();
        assert_conflict(error, &path, ConflictReason::Exists);
    }

    #[test]
    fn cancelled_before_start_changes_nothing() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("cancelled");
        let (sink, events) = recorder();
        let error = apply(
            &plan_for(Operation::CreateFolder { path: path.clone() }),
            sink,
            &options(true),
        )
        .unwrap_err();
        assert_cancelled(error);
        assert!(!path.exists());
        assert_eq!(
            states(&events),
            vec![OperationState::Running, OperationState::Cancelled]
        );
    }

    #[test]
    fn rename_preserves_exact_paths_and_returns_reverse_inverse() {
        let root = TempDir::new().unwrap();
        let from = root.path().join(os_name(b"old-\xff"));
        let to = root.path().join(os_name(b"new-\xfe"));
        std::fs::write(&from, b"content").unwrap();
        let (sink, events) = recorder();
        let inverses = apply(
            &plan_for(Operation::Rename {
                from: from.clone(),
                to: to.clone(),
            }),
            sink,
            &options(false),
        )
        .unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"content");
        assert_eq!(
            inverses,
            vec![Operation::Rename {
                from: to.clone(),
                to: from.clone()
            }]
        );
        assert_eq!(states(&events).last(), Some(&OperationState::Done));
    }

    #[test]
    fn rename_rejects_collision_missing_source_and_nested_destination() {
        let root = TempDir::new().unwrap();
        let from = root.path().join("source");
        let to = root.path().join("taken");
        std::fs::write(&from, b"a").unwrap();
        std::fs::write(&to, b"b").unwrap();
        let (sink, _) = recorder();
        let error = apply(
            &plan_for(Operation::Rename {
                from: from.clone(),
                to: to.clone(),
            }),
            sink.clone(),
            &options(false),
        )
        .unwrap_err();
        assert_already_exists(error, &to);

        let missing = root.path().join("missing");
        let error = apply(
            &plan_for(Operation::Rename {
                from: missing.clone(),
                to: root.path().join("free"),
            }),
            sink.clone(),
            &options(false),
        )
        .unwrap_err();
        assert_not_found(error, &missing);

        std::fs::remove_file(&from).unwrap();
        std::fs::create_dir(&from).unwrap();
        let error = apply(
            &plan_for(Operation::Rename {
                from: from.clone(),
                to: from.join("child"),
            }),
            sink,
            &options(false),
        )
        .unwrap_err();
        assert_conflict(
            error,
            &from.join("child"),
            ConflictReason::DestinationInsideSource,
        );
    }

    #[test]
    fn delete_removes_symlink_without_following_it() {
        let root = TempDir::new().unwrap();
        let target = root.path().join("target");
        let link = root.path().join("link");
        let dir = root.path().join("dir");
        std::fs::write(&target, b"keep").unwrap();
        symlink(&target, &link).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("child"), b"gone").unwrap();
        let plan = plan_steps(vec![Operation::Delete {
            paths: vec![link.clone(), dir.clone()],
        }]);
        let (sink, events) = recorder();
        let inverses = apply(&plan, sink, &options(false)).unwrap();
        assert!(inverses.is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        assert!(!link.exists() && !link.symlink_metadata().is_ok());
        assert!(!dir.exists());
        assert_eq!(
            states(&events),
            vec![
                OperationState::Running,
                OperationState::Running,
                OperationState::Running,
                OperationState::Done
            ]
        );
    }

    #[test]
    fn trash_returns_deterministic_restore_inverses() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (root, _env) = isolated_trash();
        let first = root.path().join(os_name(b"trash-\xff.txt"));
        let second_dir = root.path().join("other");
        std::fs::create_dir(&second_dir).unwrap();
        let second = second_dir.join(os_name(b"trash-\xff.txt"));
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();
        let (sink, events) = recorder();
        let inverses = apply(
            &plan_for(Operation::Trash {
                paths: vec![first.clone(), second.clone()],
            }),
            sink,
            &options(false),
        )
        .unwrap();
        assert!(!first.exists() && !second.exists());
        assert_eq!(inverses.len(), 2);
        let (from_first, to_first) = match &inverses[0] {
            Operation::RestoreFromTrash { from, to } => (from, to),
            other => panic!("expected RestoreFromTrash, got {other:?}"),
        };
        let (from_second, to_second) = match &inverses[1] {
            Operation::RestoreFromTrash { from, to } => (from, to),
            other => panic!("expected RestoreFromTrash, got {other:?}"),
        };
        assert_eq!(to_first, &first);
        assert_eq!(to_second, &second);
        assert_ne!(from_first, from_second);
        assert_eq!(from_first.file_name().unwrap(), first.file_name().unwrap());
        assert_eq!(std::fs::read(from_first).unwrap(), b"one");
        assert_eq!(std::fs::read(from_second).unwrap(), b"two");
        assert_eq!(states(&events).last(), Some(&OperationState::Done));
    }

    #[test]
    fn trash_cancel_and_missing_source_are_typed() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (root, _env) = isolated_trash();
        let path = root.path().join("kept.txt");
        std::fs::write(&path, b"keep").unwrap();
        let (sink, events) = recorder();
        let error = apply(
            &plan_for(Operation::Trash {
                paths: vec![path.clone()],
            }),
            sink,
            &options(true),
        )
        .unwrap_err();
        assert_cancelled(error);
        assert!(path.exists());
        assert_eq!(
            states(&events),
            vec![OperationState::Running, OperationState::Cancelled]
        );

        let missing = root.path().join("absent.txt");
        let (sink, _) = recorder();
        let error = apply(
            &plan_for(Operation::Trash {
                paths: vec![missing.clone()],
            }),
            sink,
            &options(false),
        )
        .unwrap_err();
        assert_not_found(error, &missing);
    }

    #[test]
    fn trash_inverse_points_at_reported_trash_file() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (root, _env) = isolated_trash();
        let name = os_name(b"reported-\xfd.txt");
        let path = root.path().join(&name);
        std::fs::write(&path, b"payload").unwrap();
        let (sink, _) = recorder();
        let inverses = apply(
            &plan_for(Operation::Trash {
                paths: vec![path.clone()],
            }),
            sink,
            &options(false),
        )
        .unwrap();
        let (from, to) = match &inverses[0] {
            Operation::RestoreFromTrash { from, to } => (from, to),
            other => panic!("expected RestoreFromTrash, got {other:?}"),
        };
        let expected = trash_file_path(root.path(), &name);
        assert_eq!(from, &expected);
        assert_eq!(to, &path);
        assert!(from.exists());
        let info = {
            let mut info_name = name.clone();
            info_name.push(".trashinfo");
            root.path().join("data/Trash/info").join(info_name)
        };
        assert!(info.exists());
        let (undo_sink, undo_events) = recorder();
        let undo_inverses = apply(
            &plan_for(Operation::RestoreFromTrash {
                from: from.clone(),
                to: to.clone(),
            }),
            undo_sink,
            &options(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"payload");
        assert!(!from.exists());
        assert!(!info.exists());
        assert_eq!(
            undo_inverses,
            vec![Operation::Trash {
                paths: vec![path.clone()]
            }]
        );
        assert_eq!(states(&undo_events).last(), Some(&OperationState::Done));
    }

    #[test]
    fn malformed_paths_are_rejected_without_touching_the_filesystem() {
        let root = TempDir::new().unwrap();
        let kept = root.path().join("kept");
        std::fs::write(&kept, b"keep").unwrap();
        let (sink, _) = recorder();

        let error = apply(
            &plan_for(Operation::CreateFolder {
                path: PathBuf::new(),
            }),
            sink.clone(),
            &options(false),
        )
        .unwrap_err();
        assert!(matches!(error, CoreError::Invalid(_)));

        let error = apply(
            &plan_for(Operation::Rename {
                from: PathBuf::from("/"),
                to: kept.clone(),
            }),
            sink.clone(),
            &options(false),
        )
        .unwrap_err();
        assert!(matches!(error, CoreError::Invalid(_)));

        let error = apply(
            &plan_for(Operation::Delete {
                paths: vec![PathBuf::new()],
            }),
            sink,
            &options(false),
        )
        .unwrap_err();
        assert!(matches!(error, CoreError::Invalid(_)));
        assert_eq!(std::fs::read(&kept).unwrap(), b"keep");
    }

    #[test]
    fn rename_missing_source_leaves_existing_destination_untouched() {
        let root = TempDir::new().unwrap();
        let missing = root.path().join("missing");
        let taken = root.path().join("taken");
        std::fs::write(&taken, b"keep").unwrap();
        let (sink, events) = recorder();

        let error = apply(
            &plan_for(Operation::Rename {
                from: missing.clone(),
                to: taken.clone(),
            }),
            sink,
            &options(false),
        )
        .unwrap_err();

        assert_not_found(error, &missing);
        assert_eq!(std::fs::read(&taken).unwrap(), b"keep");
        assert_eq!(states(&events).last(), Some(&OperationState::Failed));
    }

    #[test]
    fn delete_missing_source_is_typed() {
        let root = TempDir::new().unwrap();
        let missing = root.path().join("missing");
        let (sink, _) = recorder();

        let error = apply(
            &plan_for(Operation::Delete {
                paths: vec![missing.clone()],
            }),
            sink,
            &options(false),
        )
        .unwrap_err();

        assert_not_found(error, &missing);
    }

    #[test]
    fn cross_device_rename_error_is_typed() {
        let from = PathBuf::from("/local/source");
        let to = PathBuf::from("/other/destination");
        let error = map_rename_error(
            &from,
            &to,
            std::io::Error::from(std::io::ErrorKind::CrossesDevices),
        );
        assert!(
            matches!(&error, CoreError::CrossDevice(path) if path == &to),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn cancellation_between_delete_steps_keeps_remaining_paths() {
        let root = TempDir::new().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        let trigger = cancel.clone();
        let sink: ProgressSink = Arc::new(move |event| {
            if event.state == OperationState::Running && event.done > 0 {
                trigger.store(true, Ordering::SeqCst);
            }
            recorder.lock().unwrap().push(event);
        });
        let configuration = ApplyOptions {
            cancel,
            ..ApplyOptions::default()
        };

        let error = apply(
            &plan_steps(vec![Operation::Delete {
                paths: vec![first.clone(), second.clone()],
            }]),
            sink,
            &configuration,
        )
        .unwrap_err();

        assert_cancelled(error);
        assert!(!first.exists());
        assert!(second.exists());
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        assert_eq!(states(&events).last(), Some(&OperationState::Cancelled));
    }
}
