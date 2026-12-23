use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use stoa_core::api::{
    ApplyOptions, Backend, Conflict, ConflictReason, ConflictResolution, CoreResult, Entry,
    EntryKind, INVALID_UNDO_TOKEN, ListOptions, Operation, OperationState, Plan, Progress,
    ProgressSink, UndoToken, WatchSink,
};

use crate::dialogs::cancel::{
    CancelOperation, CancelRegistry, NoopCancel, OperationId, is_cancelled, request_cancel,
};
use crate::dialogs::operations::{ApplyOutcome, OperationRunner, progress_sink, resolve_plan};
use crate::dialogs::state::{
    BatchRenameCommit, BatchRenameState, ConflictAction, ConflictChoiceState, ConflictDecision,
    DeleteConfirmation, InlineRenameState, ProgressState, delete_request, operation_path,
};

fn conflict(path: &str) -> Conflict {
    Conflict {
        path: PathBuf::from(path),
        reason: ConflictReason::Exists,
    }
}

fn entry(path: &str) -> Entry {
    Entry {
        id: 0,
        name: PathBuf::from(path)
            .file_name()
            .map(OsString::from)
            .unwrap_or_default(),
        path: PathBuf::from(path),
        kind: EntryKind::File,
        link_target: None,
        size: 0,
        modified: 0,
        created: 0,
        accessed: 0,
    }
}

fn exact_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

fn directory(path: &Path) -> Entry {
    Entry {
        id: 0,
        name: path.file_name().map(OsString::from).unwrap_or_default(),
        path: path.to_path_buf(),
        kind: EntryKind::Directory,
        link_target: None,
        size: 0,
        modified: 0,
        created: 0,
        accessed: 0,
    }
}

#[derive(Default)]
struct RecordingBackend {
    options: Mutex<Vec<ApplyOptions>>,
}

impl Backend for RecordingBackend {
    fn list(&self, _: &Path, _: &ListOptions) -> CoreResult<Vec<Entry>> {
        Ok(Vec::new())
    }

    fn plan(&self, operation: &Operation) -> CoreResult<Plan> {
        Ok(Plan {
            operation: operation.clone(),
            steps: vec![operation.clone()],
            conflicts: Vec::new(),
        })
    }

    fn apply(&self, _: &Plan, _: ProgressSink) -> CoreResult<UndoToken> {
        Ok(INVALID_UNDO_TOKEN)
    }

    fn apply_with_options(
        &self,
        plan: &Plan,
        progress: ProgressSink,
        options: ApplyOptions,
    ) -> CoreResult<UndoToken> {
        self.options.lock().unwrap().push(options);
        progress(Progress {
            state: OperationState::Done,
            done: 1,
            total: 1,
            path: operation_path(&plan.operation),
        });
        Ok(INVALID_UNDO_TOKEN)
    }

    fn undo(&self, _: UndoToken) -> CoreResult<()> {
        Ok(())
    }

    fn watch(&self, _: &Path, _: WatchSink) -> CoreResult<()> {
        Ok(())
    }
}

#[test]
fn conflict_state_skip_and_overwrite_choices() {
    let mut state = ConflictChoiceState::new(vec![conflict("/dest/a"), conflict("/dest/b")]);
    assert_eq!(
        state.current().map(|item| item.path.as_os_str()),
        Some(std::ffi::OsStr::new("/dest/a"))
    );

    state.set_action(ConflictAction::Skip);
    let decisions = state.confirm().expect("skip decision");
    assert_eq!(
        decisions,
        vec![ConflictDecision {
            path: PathBuf::from("/dest/a"),
            action: ConflictAction::Skip,
            rename_to: None,
            apply_to_all: false,
        }]
    );
    assert_eq!(
        state.current().map(|item| item.path.as_os_str()),
        Some(std::ffi::OsStr::new("/dest/b"))
    );

    state.set_action(ConflictAction::Overwrite);
    let decisions = state.confirm().expect("overwrite decision");
    assert_eq!(decisions[0].action, ConflictAction::Overwrite);
    assert_eq!(decisions[0].rename_to, None);
    assert!(!state.has_next());
    assert_eq!(state.confirm(), None);
}

#[test]
fn conflict_state_rename_requires_a_name() {
    let mut state = ConflictChoiceState::new(vec![conflict("/dest/a")]);
    state.set_action(ConflictAction::Rename);
    assert_eq!(state.confirm(), None);
    assert_eq!(state.error.as_deref(), Some("Enter a new name"));

    state.set_rename_to("renamed.txt");
    let decisions = state.confirm().expect("rename decision");
    assert_eq!(
        decisions[0].rename_to.as_deref(),
        Some(std::ffi::OsStr::new("renamed.txt"))
    );
    assert_eq!(state.error, None);
}

#[test]
fn conflict_state_apply_to_all_resolves_every_pending_conflict() {
    let mut state = ConflictChoiceState::new(vec![
        conflict("/dest/a"),
        conflict("/dest/b"),
        conflict("/dest/c"),
    ]);
    state.set_action(ConflictAction::Skip);
    state.set_apply_to_all(true);
    let decisions = state.confirm().expect("apply-to-all decisions");
    assert_eq!(decisions.len(), 3);
    assert!(decisions.iter().all(|decision| decision.apply_to_all));
    assert!(!state.has_next());
}

#[test]
fn conflict_state_apply_to_all_rename_generates_distinct_names() {
    let mut state = ConflictChoiceState::new(vec![conflict("/dest/a"), conflict("/dest/b")]);
    state.set_action(ConflictAction::Rename);
    state.set_apply_to_all(true);
    let decisions = state.confirm().expect("rename decisions");
    let names: Vec<_> = decisions
        .iter()
        .map(|decision| decision.rename_to.clone().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        vec![OsString::from("a (copy)"), OsString::from("b (copy)")]
    );
}

#[test]
fn conflict_state_cancel_leaves_no_decisions() {
    let mut state = ConflictChoiceState::new(vec![conflict("/dest/a")]);
    state.cancel();
    assert!(state.cancelled);
    assert_eq!(state.confirm(), None);
}

#[test]
fn conflict_actions_map_to_contract_resolutions() {
    assert_eq!(ConflictAction::Skip.resolution(), ConflictResolution::Skip);
    assert_eq!(
        ConflictAction::Overwrite.resolution(),
        ConflictResolution::Overwrite
    );
    assert_eq!(
        ConflictAction::Rename.resolution(),
        ConflictResolution::Rename
    );
}

#[test]
fn resolve_plan_skips_and_renames_conflicting_steps() {
    let first = Operation::Copy {
        from: PathBuf::from("/source/a"),
        to: PathBuf::from("/dest/a"),
    };
    let second = Operation::Copy {
        from: PathBuf::from("/source/b"),
        to: PathBuf::from("/dest/b"),
    };
    let plan = Plan {
        operation: Operation::Move {
            from: PathBuf::from("/source"),
            to: PathBuf::from("/dest"),
        },
        steps: vec![first, second],
        conflicts: vec![conflict("/dest/a"), conflict("/dest/b")],
    };
    let decisions = vec![
        ConflictDecision {
            path: PathBuf::from("/dest/a"),
            action: ConflictAction::Skip,
            rename_to: None,
            apply_to_all: false,
        },
        ConflictDecision {
            path: PathBuf::from("/dest/b"),
            action: ConflictAction::Rename,
            rename_to: Some(OsString::from("b-copy")),
            apply_to_all: false,
        },
    ];
    let resolved = resolve_plan(&plan, &decisions);
    assert_eq!(
        resolved.steps,
        vec![Operation::Copy {
            from: PathBuf::from("/source/b"),
            to: PathBuf::from("/dest/b-copy"),
        }]
    );
    assert!(resolved.conflicts.is_empty());
}

#[test]
fn progress_state_tracks_running_counts_and_terminal_states() {
    let mut state = ProgressState::new(3);
    assert_eq!(state.state, OperationState::Queued);
    assert!(state.update(Progress {
        state: OperationState::Running,
        done: 1,
        total: 3,
        path: Some(PathBuf::from("/a")),
    }));
    assert_eq!(state.state, OperationState::Running);
    assert_eq!(state.done, 1);
    assert_eq!(state.path.as_deref(), Some(std::path::Path::new("/a")));
    assert!((state.percent() - 100.0 / 3.0).abs() < 1e-4);

    assert!(state.update(Progress {
        state: OperationState::Running,
        done: 9,
        total: 3,
        path: None,
    }));
    assert_eq!(state.done, 3);

    assert!(state.update(Progress {
        state: OperationState::Done,
        done: 3,
        total: 3,
        path: None,
    }));
    assert_eq!(state.state, OperationState::Done);
    assert!(!state.cancel());
    assert!(!state.update(Progress {
        state: OperationState::Running,
        done: 0,
        total: 3,
        path: None,
    }));
    assert_eq!(state.state, OperationState::Done);
}

#[test]
fn progress_state_cancel_is_terminal() {
    let mut state = ProgressState::new(2);
    assert!(state.cancel());
    assert_eq!(state.state, OperationState::Cancelled);
    assert!(!state.finish());
    assert!(!state.update(Progress {
        state: OperationState::Running,
        done: 1,
        total: 2,
        path: None,
    }));
}

#[test]
fn progress_state_failure_keeps_the_reason() {
    let mut state = ProgressState::new(1);
    state.fail(crate::dialogs::state::OperationFailure::new(
        "Copy",
        Some(PathBuf::from("/dest")),
        "already exists: /dest",
    ));
    assert_eq!(state.state, OperationState::Failed);
    let failure = state.failure.expect("failure");
    assert!(failure.to_string().contains("Copy failed at /dest"));
    assert!(failure.to_string().contains("already exists"));
}

#[test]
fn delete_request_only_confirms_permanent_delete() {
    let paths = vec![PathBuf::from("/a")];
    assert!(matches!(
        delete_request(paths.clone(), false),
        crate::dialogs::state::DeleteRequest::Trash(Operation::Trash { .. })
    ));
    assert!(matches!(
        delete_request(paths.clone(), true),
        crate::dialogs::state::DeleteRequest::Confirm(Operation::Delete { .. })
    ));

    let mut confirmation = DeleteConfirmation::new(paths, true);
    assert_eq!(
        confirmation.confirm(),
        Some(Operation::Delete {
            paths: vec![PathBuf::from("/a")],
        })
    );
    assert_eq!(confirmation.confirm(), None);
}

#[test]
fn backend_conflicts_are_reported_before_apply() {
    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    backend.seed(vec![entry("/source/a"), entry("/dest/a")]);
    let runner = OperationRunner::with_backend(backend.clone());
    let operation = Operation::Copy {
        from: PathBuf::from("/source/a"),
        to: PathBuf::from("/dest/a"),
    };
    let plan = runner.plan(&operation).expect("plan");
    assert_eq!(plan.conflicts.len(), 1);

    let sink = Arc::new(|_: Progress| {});
    let failure = runner
        .apply(OperationId(1), &plan, sink)
        .expect_err("conflicting plan is refused");
    assert!(failure.to_string().contains("conflict"));
    assert!(failure.to_string().contains("/dest/a"));
}

#[test]
fn apply_with_decisions_passes_resolution_and_cancel_handle() {
    let backend = Arc::new(RecordingBackend::default());
    let canceller = Arc::new(CancelRegistry::default());
    let runner = OperationRunner::new(backend.clone() as Arc<dyn Backend>, canceller.clone());
    let id = runner.next_operation_id();
    let operation = Operation::Copy {
        from: PathBuf::from("/source/a"),
        to: PathBuf::from("/dest/a"),
    };
    let plan = Plan {
        operation: operation.clone(),
        steps: vec![operation],
        conflicts: Vec::new(),
    };
    let decisions = vec![ConflictDecision {
        path: PathBuf::from("/dest/a"),
        action: ConflictAction::Overwrite,
        rename_to: None,
        apply_to_all: false,
    }];
    let sink = Arc::new(|_: Progress| {});
    runner
        .apply_with_decisions(id, &plan, &decisions, sink)
        .expect("apply");
    let options = backend.options.lock().unwrap();
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].resolution, ConflictResolution::Overwrite);
    assert!(Arc::ptr_eq(
        &options[0].cancel,
        &canceller.cancel_handle(id)
    ));
}

#[test]
fn rename_collision_is_reported_by_background_planning() {
    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    backend.seed(vec![entry("/source/a"), entry("/dest/a")]);
    let runner = OperationRunner::with_backend(backend);
    let from = Path::new("/source/a");
    let taken = Path::new("/dest/a");
    assert!(runner.check_rename(from, taken).is_ok());
    assert!(runner.check_rename(from, Path::new("/dest/free")).is_ok());

    let plan = runner
        .plan(&Operation::Rename {
            from: from.to_path_buf(),
            to: taken.to_path_buf(),
        })
        .expect("plan");
    assert!(plan.conflicts.iter().any(|conflict| conflict.path == taken));
}

#[test]
fn create_collision_is_reported_by_planning_only() {
    let directory = tempfile::tempdir().expect("temporary parent");
    let taken = directory.path().join("New folder");
    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    backend.seed(vec![entry(taken.to_str().expect("UTF-8 path"))]);
    let runner = OperationRunner::with_backend(backend);

    assert!(runner.check_create(&taken).is_ok());
    let plan = runner
        .plan(&Operation::CreateFolder {
            path: taken.clone(),
        })
        .expect("plan");
    assert!(plan.conflicts.iter().any(|conflict| conflict.path == taken));

    let free = directory.path().join("Free");
    assert!(runner.check_create(&free).is_ok());
}

#[test]
fn name_dialog_rename_commit_keeps_the_exact_source_and_parent() {
    let source = exact_path(b"/parent\xff/old.txt");

    let mut unchanged = InlineRenameState::new(source.clone());
    let commit = unchanged.commit().expect("unchanged commit");
    assert_eq!(commit.target(), source.as_path());
    assert_eq!(commit.operation(), None);

    let mut renamed = InlineRenameState::new(source.clone());
    renamed.set_value("new.txt");
    let commit = renamed.commit().expect("typed commit");
    let target = exact_path(b"/parent\xff/new.txt");
    assert_eq!(commit.target(), target.as_path());
    assert_eq!(
        commit.operation(),
        Some(Operation::Rename {
            from: source,
            to: target,
        })
    );
}

#[test]
fn name_dialog_create_commit_and_planning_use_the_exact_path() {
    let parent = exact_path(b"/parent\xff");
    let mut state = InlineRenameState::new_create(parent.clone());
    let commit = state.commit().expect("create commit");
    let target = exact_path(b"/parent\xff/New folder");
    assert_eq!(commit.target(), target.as_path());
    assert_eq!(
        commit.operation(),
        Some(Operation::CreateFolder {
            path: target.clone(),
        })
    );

    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    let runner = OperationRunner::with_backend(backend.clone());
    assert!(runner.check_create(&target).is_ok());
    backend.seed(vec![directory(&target)]);
    let plan = runner
        .plan(&Operation::CreateFolder {
            path: target.clone(),
        })
        .expect("plan");
    assert!(
        plan.conflicts
            .iter()
            .any(|conflict| conflict.path == target)
    );

    // A lossy stand-in must not be mistaken for the real target: planning
    // receives the exact path produced by the dialog.
    let lossy = PathBuf::from("/parent\u{fffd}/New folder");
    assert!(runner.check_create(&lossy).is_ok());
    let lossy_plan = runner
        .plan(&Operation::CreateFolder { path: lossy })
        .expect("plan");
    assert!(lossy_plan.conflicts.is_empty());
}

#[test]
fn name_dialog_rename_validation_checks_the_exact_target() {
    let source = exact_path(b"/source\xff/item.txt");
    let taken = exact_path(b"/source\xff/taken.txt");
    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    backend.seed(vec![directory(&source)]);
    let runner = OperationRunner::with_backend(backend.clone());

    let lossy_free = Path::new("/source\u{fffd}/free.txt");
    assert!(runner.check_rename(&source, lossy_free).is_ok());

    backend.seed(vec![directory(&taken)]);
    let plan = runner
        .plan(&Operation::Rename {
            from: source.clone(),
            to: taken.clone(),
        })
        .expect("plan");
    assert!(plan.conflicts.iter().any(|conflict| conflict.path == taken));
    assert!(runner.check_rename(&source, lossy_free).is_ok());
}

#[test]
fn name_dialog_batch_rename_applies_to_each_selected_entry() {
    let mut state = BatchRenameState::new(vec![
        (PathBuf::from("/tmp/IMG_1.jpg"), false),
        (PathBuf::from("/tmp/IMG_2.jpg"), false),
    ]);
    state.set_pattern("holiday-{n}");
    let commit = state.commit().expect("commit");
    assert_eq!(
        commit,
        BatchRenameCommit::Replacements(vec![
            (
                PathBuf::from("/tmp/IMG_1.jpg"),
                PathBuf::from("/tmp/holiday-1.jpg")
            ),
            (
                PathBuf::from("/tmp/IMG_2.jpg"),
                PathBuf::from("/tmp/holiday-2.jpg")
            ),
        ])
    );
}

#[test]
fn name_dialog_cancelled_commit_produces_no_operation() {
    let parent = exact_path(b"/parent\xff");
    let mut state = InlineRenameState::new_create(parent);
    state.set_value("Should not be created");
    state.cancel();

    let operation = state.commit().and_then(|commit| commit.operation());
    assert!(operation.is_none());
    assert!(state.target().is_none());
    assert_eq!(state.original_name(), OsStr::new("New folder"));
    assert!(state.commit().is_none());
}

#[test]
fn name_dialog_validation_failure_can_be_retried_with_a_free_exact_path() {
    let parent = PathBuf::from("/parent");
    let mut state = InlineRenameState::new_create(parent.clone());
    let first = state.commit().expect("first commit");
    let taken = first.target().to_path_buf();

    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    backend.seed(vec![directory(&taken)]);
    let runner = OperationRunner::with_backend(backend);
    assert!(runner.check_create(&taken).is_ok());
    let plan = runner
        .plan(&Operation::CreateFolder { path: taken })
        .expect("plan");
    assert!(!plan.conflicts.is_empty());

    state.fail("conflict: Exists");
    state.set_value("Free");
    let retry = state.commit().expect("retry commit");
    assert_eq!(retry.target(), Path::new("/parent/Free"));
    assert!(runner.check_create(retry.target()).is_ok());
}

#[test]
fn cancellation_stops_apply_before_it_starts() {
    let backend = Arc::new(stoa_core::fake::FakeBackend::new());
    let canceller = Arc::new(CancelRegistry::default());
    let runner = OperationRunner::new(backend.clone() as Arc<dyn Backend>, canceller.clone());
    let id = runner.next_operation_id();
    canceller.request(id);
    let plan = Plan {
        operation: Operation::CreateFolder {
            path: PathBuf::from("/new"),
        },
        steps: vec![
            Operation::CreateFolder {
                path: PathBuf::from("/new"),
            },
            Operation::CreateFolder {
                path: PathBuf::from("/other"),
            },
        ],
        conflicts: Vec::new(),
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let recorder = updates.clone();
    let sink = Arc::new(move |progress: Progress| recorder.lock().unwrap().push(progress));
    assert_eq!(
        runner.apply(id, &plan, sink).expect("cancelled apply"),
        ApplyOutcome::Cancelled
    );
    let updates = updates.lock().unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].state, OperationState::Cancelled);
    assert_eq!(updates[0].total, 2);
    let options = stoa_core::api::ListOptions::default();
    assert!(
        backend
            .list(std::path::Path::new("/"), &options)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn progress_sink_updates_shared_progress_state() {
    let state = Arc::new(Mutex::new(ProgressState::new(2)));
    let sink = progress_sink(state.clone());
    sink(Progress {
        state: OperationState::Running,
        done: 1,
        total: 2,
        path: Some(PathBuf::from("/a")),
    });
    sink(Progress {
        state: OperationState::Done,
        done: 2,
        total: 2,
        path: None,
    });
    let snapshot = state.lock().unwrap().clone();
    assert_eq!(snapshot.state, OperationState::Done);
    assert_eq!(snapshot.done, 2);
}

#[test]
fn noop_canceller_accepts_requests() {
    let canceller = NoopCancel;
    let handle = canceller.cancel_handle(OperationId(1));
    assert!(!is_cancelled(&handle));
    request_cancel(&handle);
    assert!(is_cancelled(&handle));
}
