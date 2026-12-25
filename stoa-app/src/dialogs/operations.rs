use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use stoa_core::api::{
    ApplyOptions, Backend, ConflictReason, ConflictResolution, CoreError, Operation,
    OperationState, Plan, Progress, ProgressSink, UndoToken,
};

use crate::dialogs::cancel::{CancelOperation, NoopCancel, OperationId, is_cancelled};
use crate::dialogs::state::{
    ConflictAction, ConflictDecision, OperationFailure, ProgressState, operation_label,
    operation_path,
};
use crate::elevated;

static UNDO_LOCK: Mutex<()> = Mutex::new(());
const COPY_SUFFIX: &str = " (copy)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Done(Vec<UndoToken>),
    /// An elevated retry succeeded on the failing item; `remaining` still
    /// needs to run unprivileged.
    DoneWithRemaining {
        tokens: Vec<UndoToken>,
        remaining: Operation,
    },
    /// A trash/delete stopped on a failing item. `remaining` holds untouched
    /// items from the same batch; `retry_elevated` holds the single failing
    /// item when retrying as administrator is possible.
    ItemFailed {
        failure: OperationFailure,
        retry_elevated: Option<Operation>,
        remaining: Option<Operation>,
    },
    Cancelled,
}

#[derive(Default)]
struct InFlight {
    ids: Mutex<HashSet<OperationId>>,
}

struct InFlightGuard {
    ids: Arc<InFlight>,
    id: OperationId,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut ids = self
            .ids
            .ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ids.remove(&self.id);
    }
}

#[derive(Clone)]
pub struct OperationRunner {
    backend: Arc<dyn Backend>,
    canceller: Arc<dyn CancelOperation>,
    next_id: Arc<AtomicU64>,
    in_flight: Arc<InFlight>,
}

impl OperationRunner {
    pub fn new(backend: Arc<dyn Backend>, canceller: Arc<dyn CancelOperation>) -> Self {
        Self {
            backend,
            canceller,
            next_id: Arc::new(AtomicU64::new(1)),
            in_flight: Arc::new(InFlight::default()),
        }
    }

    pub fn with_backend(backend: Arc<dyn Backend>) -> Self {
        Self::new(backend, Arc::new(NoopCancel))
    }

    pub fn next_operation_id(&self) -> OperationId {
        OperationId(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn claim(&self, id: OperationId) -> Option<InFlightGuard> {
        let mut ids = self
            .in_flight
            .ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !ids.insert(id) {
            return None;
        }
        Some(InFlightGuard {
            ids: self.in_flight.clone(),
            id,
        })
    }

    /// Retry a denied operation once with pkexec. No undo token is produced:
    /// the privileged step is not reversible by the unprivileged backend.
    pub fn apply_elevated(
        &self,
        operation: &Operation,
        resolution: ConflictResolution,
        sink: &ProgressSink,
    ) -> Result<ApplyOutcome, OperationFailure> {
        self.elevated_apply(operation, resolution, sink)
    }

    /// A denial is retried once with pkexec. No undo token is produced: the
    /// privileged step is not reversible by the unprivileged backend.
    fn elevated_apply(
        &self,
        operation: &Operation,
        resolution: ConflictResolution,
        sink: &ProgressSink,
    ) -> Result<ApplyOutcome, OperationFailure> {
        let path = operation_path(operation);
        match elevated::apply(operation, resolution) {
            Ok(()) => {
                sink(Progress {
                    state: OperationState::Done,
                    done: 1,
                    total: 1,
                    path: None,
                });
                Ok(ApplyOutcome::Done(Vec::new()))
            }
            Err(error) => {
                sink(Progress {
                    state: OperationState::Failed,
                    done: 0,
                    total: 1,
                    path: path.clone(),
                });
                Err(OperationFailure::new(
                    operation_label(operation),
                    path,
                    error,
                ))
            }
        }
    }

    pub fn plan(&self, operation: &Operation) -> Result<Plan, OperationFailure> {
        self.backend
            .plan(operation)
            .map_err(|error| OperationFailure::from_core(operation, &error))
    }

    pub fn undo(&self, token: UndoToken) -> Result<(), OperationFailure> {
        let _guard = UNDO_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.backend
            .undo(token)
            .map_err(|error| OperationFailure::new("Undo", None, error.to_string()))
    }

    pub fn apply(
        &self,
        id: OperationId,
        plan: &Plan,
        sink: ProgressSink,
    ) -> Result<ApplyOutcome, OperationFailure> {
        self.apply_with_decisions(id, plan, &[], sink)
    }

    pub fn apply_with_decisions(
        &self,
        id: OperationId,
        plan: &Plan,
        decisions: &[ConflictDecision],
        sink: ProgressSink,
    ) -> Result<ApplyOutcome, OperationFailure> {
        // A second confirm for the same operation must not start a second apply.
        let Some(_guard) = self.claim(id) else {
            return Ok(ApplyOutcome::Cancelled);
        };
        validate_plan(plan)?;
        let decisions = canonical_decisions(decisions);
        validate_decisions(&decisions)?;
        let unresolved = plan
            .conflicts
            .iter()
            .find(|conflict| decision_for(&decisions, &conflict.path).is_none());
        if let Some(conflict) = unresolved {
            if conflict.reason == ConflictReason::PermissionDenied {
                return self.elevated_apply(&plan.operation, plan_resolution(&decisions), &sink);
            }
            return Err(OperationFailure::from_conflict(
                &plan.operation,
                &conflict.reason,
                &conflict.path,
            ));
        }
        let resolved = resolve_plan_canonical(plan, &decisions);
        let total = resolved.steps.len().max(1) as u64;
        let cancel = self.canceller.cancel_handle(id);
        if is_cancelled(&cancel) {
            report_cancelled(&sink, total, 0, operation_path(&plan.operation));
            return Ok(ApplyOutcome::Cancelled);
        }
        if resolved.steps.is_empty() {
            sink(Progress {
                state: OperationState::Done,
                done: total,
                total,
                path: None,
            });
            return Ok(ApplyOutcome::Done(Vec::new()));
        }
        if self.check_resolved_steps(&resolved, &decisions)? {
            return self.elevated_apply(&resolved.operation, plan_resolution(&decisions), &sink);
        }
        // Validation replans steps; a cancel raised there is still authoritative.
        if is_cancelled(&cancel) {
            report_cancelled(&sink, total, 0, operation_path(&resolved.operation));
            return Ok(ApplyOutcome::Cancelled);
        }
        let pause = self.canceller.pause_handle(id);
        let options = ApplyOptions {
            resolution: plan_resolution(&decisions),
            cancel: cancel.clone(),
            pause,
        };
        let path = operation_path(&resolved.operation);
        let last_done = Arc::new(AtomicU64::new(0));
        let last_path = Arc::new(Mutex::new(None::<PathBuf>));
        let sink_path = path.clone();
        let sink_last_done = last_done.clone();
        let sink_last_path = last_path.clone();
        let step_sink = sink.clone();
        let wrapped: ProgressSink = Arc::new(move |update| {
            let (done, reported_total) = if update.total > 0 {
                (update.done.min(update.total), update.total)
            } else {
                (update.done.min(total), total)
            };
            sink_last_done.store(done, Ordering::Relaxed);
            if let Some(p) = &update.path {
                *sink_last_path
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(p.clone());
            }
            let state = match update.state {
                OperationState::Done => OperationState::Running,
                other => other,
            };
            step_sink(Progress {
                state,
                done,
                total: reported_total,
                path: update.path.or_else(|| sink_path.clone()),
            });
        });
        match self.backend.apply_with_options(&resolved, wrapped, options) {
            Ok(token) => {
                sink(Progress {
                    state: OperationState::Done,
                    done: total,
                    total,
                    path: None,
                });
                Ok(ApplyOutcome::Done(vec![token]))
            }
            Err(CoreError::Cancelled) => {
                sink(Progress {
                    state: OperationState::Cancelled,
                    done: last_done.load(Ordering::Relaxed),
                    total,
                    path,
                });
                Ok(ApplyOutcome::Cancelled)
            }
            Err(CoreError::PermissionDenied(denied_path)) if !is_cancelled(&cancel) => {
                let resolution = plan_resolution(&decisions);
                if let Some((current, remaining)) =
                    split_removal_at(&resolved.operation, last_done.load(Ordering::Relaxed), Some(&denied_path))
                {
                    match self.elevated_apply(&current, resolution, &sink) {
                        Ok(ApplyOutcome::Done(tokens)) => match remaining {
                            Some(remaining) => {
                                Ok(ApplyOutcome::DoneWithRemaining { tokens, remaining })
                            }
                            None => Ok(ApplyOutcome::Done(tokens)),
                        },
                        Ok(other) => Ok(other),
                        Err(failure) => Ok(ApplyOutcome::ItemFailed {
                            failure,
                            retry_elevated: Some(current),
                            remaining,
                        }),
                    }
                } else {
                    self.elevated_apply(&resolved.operation, resolution, &sink)
                }
            }
            Err(error) => {
                let done = last_done.load(Ordering::Relaxed);
                let failed_path = last_path
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let mut failure = OperationFailure::from_core(&resolved.operation, &error);
                if let Some(p) = failed_path.as_ref() {
                    failure.path = Some(p.clone());
                }
                sink(Progress {
                    state: OperationState::Failed,
                    done,
                    total,
                    path: failed_path.clone().or(path),
                });
                if let Some((_current, Some(remaining))) =
                    split_removal_at(&resolved.operation, done, failed_path.as_deref())
                {
                    Ok(ApplyOutcome::ItemFailed {
                        failure,
                        retry_elevated: None,
                        remaining: Some(remaining),
                    })
                } else {
                    Err(failure)
                }
            }
        }
    }

    /// Returns true when a fresh plan shows a permission conflict that should
    /// be retried with elevation rather than reported to the user.
    fn check_resolved_steps(
        &self,
        resolved: &Plan,
        decisions: &[ConflictDecision],
    ) -> Result<bool, OperationFailure> {
        for step in &resolved.steps {
            let fresh = self
                .backend
                .plan(step)
                .map_err(|error| OperationFailure::from_core(step, &error))?;
            for conflict in fresh.conflicts {
                if conflict.path.as_os_str().is_empty() {
                    return Err(OperationFailure::new(
                        operation_label(step),
                        None,
                        "conflict without a path",
                    ));
                }
                if conflict.reason == ConflictReason::PermissionDenied {
                    return Ok(true);
                }
                if !operation_paths(step).contains(&conflict.path) {
                    continue;
                }
                let overwrite = matches!(conflict.reason, ConflictReason::Exists)
                    && decision_for(decisions, &conflict.path)
                        .is_some_and(|decision| decision.action == ConflictAction::Overwrite);
                if overwrite {
                    continue;
                }
                return Err(OperationFailure::from_conflict(
                    &resolved.operation,
                    &conflict.reason,
                    &conflict.path,
                ));
            }
        }
        Ok(false)
    }

    /// Syntax-only check for a typed rename target. Existence, missing sources
    /// and nesting are detected by the background plan in `run_operation`.
    pub fn check_rename(&self, from: &Path, to: &Path) -> Result<(), OperationFailure> {
        let operation = Operation::Rename {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        };
        if !has_valid_path_syntax(from) || !has_valid_path_syntax(to) {
            return Err(OperationFailure::new(
                operation_label(&operation),
                None,
                "invalid source or destination path",
            ));
        }
        Ok(())
    }

    /// Syntax-only check for a typed `CreateFolder` target. Existence is
    /// detected by the background plan in `run_operation`.
    pub fn check_create(&self, path: &Path) -> Result<(), OperationFailure> {
        let operation = Operation::CreateFolder {
            path: path.to_path_buf(),
        };
        if !has_valid_path_syntax(path) {
            return Err(OperationFailure::new(
                operation_label(&operation),
                None,
                "invalid target path",
            ));
        }
        Ok(())
    }
}

fn lock_progress(state: &Mutex<ProgressState>) -> MutexGuard<'_, ProgressState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn report_cancelled(sink: &ProgressSink, total: u64, done: u64, path: Option<PathBuf>) {
    sink(Progress {
        state: OperationState::Cancelled,
        done,
        total,
        path,
    });
}

/// Validate an exact `PathBuf` without reading the filesystem. Lossy text is
/// never used as an operation key, so names are checked byte for byte.
fn has_valid_path_syntax(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|component| match component {
            Component::Prefix(_) | Component::RootDir => true,
            Component::Normal(name) => !name.as_encoded_bytes().contains(&0),
            Component::CurDir | Component::ParentDir => false,
        })
        && path.file_name().is_some()
}

/// A rename target must be a single path component, never a path or traversal.
fn is_component(name: &OsStr) -> bool {
    let text = name.to_string_lossy();
    if text.contains(std::path::MAIN_SEPARATOR) || (cfg!(windows) && text.contains('/')) {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn rename_target(decision: &ConflictDecision, path: &Path) -> Option<OsString> {
    if let Some(name) = &decision.rename_to
        && is_component(name)
    {
        return Some(name.clone());
    }
    if decision.apply_to_all {
        let mut name = path.file_name()?.to_os_string();
        name.push(COPY_SUFFIX);
        if is_component(&name) {
            return Some(name);
        }
    }
    None
}

/// Latest decision for a path wins; an explicit decision outranks apply-to-all.
fn canonical_decisions(decisions: &[ConflictDecision]) -> Vec<ConflictDecision> {
    let mut canonical: Vec<ConflictDecision> = Vec::new();
    for decision in decisions {
        if decision.path.as_os_str().is_empty() {
            continue;
        }
        if let Some(existing) = canonical
            .iter_mut()
            .find(|existing| existing.path == decision.path)
        {
            *existing = decision.clone();
        } else {
            canonical.push(decision.clone());
        }
    }
    canonical
}

fn decision_for<'a>(
    decisions: &'a [ConflictDecision],
    path: &Path,
) -> Option<&'a ConflictDecision> {
    decisions
        .iter()
        .find(|decision| decision.path.as_path() == path)
        .or_else(|| {
            decisions
                .iter()
                .rev()
                .find(|decision| decision.apply_to_all)
        })
}

fn validate_plan(plan: &Plan) -> Result<(), OperationFailure> {
    let label = operation_label(&plan.operation);
    for conflict in &plan.conflicts {
        if conflict.path.as_os_str().is_empty() {
            return Err(OperationFailure::new(
                label.clone(),
                None,
                format!("conflict without a path: {:?}", conflict.reason),
            ));
        }
    }
    if !plan.steps.is_empty() {
        if operation_path(&plan.operation).is_none() {
            return Err(OperationFailure::new(
                label,
                None,
                "operation without a path",
            ));
        }
        for step in &plan.steps {
            let paths = operation_paths(step);
            if paths.is_empty() || paths.iter().any(|path| path.as_os_str().is_empty()) {
                return Err(OperationFailure::new(
                    operation_label(step),
                    None,
                    "step without a path",
                ));
            }
        }
    }
    Ok(())
}

fn validate_decisions(decisions: &[ConflictDecision]) -> Result<(), OperationFailure> {
    for decision in decisions {
        if decision.path.as_os_str().is_empty() {
            return Err(OperationFailure::new(
                "Conflict resolution",
                None,
                "conflict without a path",
            ));
        }
        if decision.action == ConflictAction::Rename {
            match decision.rename_to.as_ref() {
                Some(name) if !is_component(name) => {
                    return Err(OperationFailure::new(
                        "Conflict resolution",
                        Some(decision.path.clone()),
                        "invalid rename target",
                    ));
                }
                None if !decision.apply_to_all => {
                    return Err(OperationFailure::new(
                        "Conflict resolution",
                        Some(decision.path.clone()),
                        "missing rename target",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn resolve_plan(plan: &Plan, decisions: &[ConflictDecision]) -> Plan {
    resolve_plan_canonical(plan, &canonical_decisions(decisions))
}

fn resolve_plan_canonical(plan: &Plan, decisions: &[ConflictDecision]) -> Plan {
    let steps = plan
        .steps
        .iter()
        .filter_map(|step| {
            let Some(destination) = operation_path(step) else {
                return Some(step.clone());
            };
            if destination.as_os_str().is_empty() {
                return Some(step.clone());
            }
            let Some(decision) = decision_for(decisions, &destination) else {
                return Some(step.clone());
            };
            match decision.action {
                ConflictAction::Skip => None,
                ConflictAction::Rename => rename_target(decision, &destination)
                    .map(|name| with_destination(step, destination.with_file_name(name)))
                    .or_else(|| Some(step.clone())),
                _ => Some(step.clone()),
            }
        })
        .collect();
    Plan {
        operation: plan.operation.clone(),
        steps,
        conflicts: Vec::new(),
    }
}

fn plan_resolution(decisions: &[ConflictDecision]) -> ConflictResolution {
    decisions
        .iter()
        .rev()
        .find(|decision| decision.action == ConflictAction::Overwrite)
        .map(|decision| decision.action.resolution())
        .unwrap_or_default()
}

pub fn split_removal_at(
    operation: &Operation,
    done: u64,
    failed_path: Option<&Path>,
) -> Option<(Operation, Option<Operation>)> {
    let (paths, is_trash) = match operation {
        Operation::Trash { paths } => (paths, true),
        Operation::Delete { paths } => (paths, false),
        _ => return None,
    };
    if paths.is_empty() {
        return None;
    }
    let index = failed_path
        .and_then(|target| paths.iter().position(|p| p == target))
        .unwrap_or_else(|| (done as usize).min(paths.len() - 1));
    let wrap = |slice: Vec<PathBuf>| {
        if is_trash {
            Operation::Trash { paths: slice }
        } else {
            Operation::Delete { paths: slice }
        }
    };
    let current = wrap(vec![paths[index].clone()]);
    let remaining = (index + 1 < paths.len()).then(|| wrap(paths[index + 1..].to_vec()));
    Some((current, remaining))
}

fn operation_paths(operation: &Operation) -> Vec<PathBuf> {
    match operation {
        Operation::CreateFolder { path } => vec![path.clone()],
        Operation::Rename { from, to }
        | Operation::Copy { from, to }
        | Operation::Move { from, to }
        | Operation::RestoreFromTrash { from, to } => vec![from.clone(), to.clone()],
        Operation::Trash { paths } | Operation::Delete { paths } => paths.clone(),
    }
}

fn with_destination(operation: &Operation, to: PathBuf) -> Operation {
    match operation {
        Operation::CreateFolder { .. } => Operation::CreateFolder { path: to },
        Operation::Rename { from, .. } => Operation::Rename {
            from: from.clone(),
            to,
        },
        Operation::Copy { from, .. } => Operation::Copy {
            from: from.clone(),
            to,
        },
        Operation::Move { from, .. } => Operation::Move {
            from: from.clone(),
            to,
        },
        Operation::RestoreFromTrash { from, .. } => Operation::RestoreFromTrash {
            from: from.clone(),
            to,
        },
        Operation::Trash { paths } => {
            let mut paths = paths.clone();
            if let Some(first) = paths.first_mut() {
                *first = to;
            } else {
                paths.push(to);
            }
            Operation::Trash { paths }
        }
        Operation::Delete { paths } => {
            let mut paths = paths.clone();
            if let Some(first) = paths.first_mut() {
                *first = to;
            } else {
                paths.push(to);
            }
            Operation::Delete { paths }
        }
    }
}

pub fn progress_sink(state: Arc<Mutex<ProgressState>>) -> ProgressSink {
    progress_sink_with(state, || {})
}

pub fn progress_sink_with(
    state: Arc<Mutex<ProgressState>>,
    on_change: impl Fn() + Send + Sync + 'static,
) -> ProgressSink {
    Arc::new(move |progress| {
        let changed = lock_progress(&state).update(progress);
        if changed {
            on_change();
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use stoa_core::api::{
        ApplyOptions, Conflict, ConflictReason, ConflictResolution, CoreResult, Entry, ListOptions,
        WatchSink,
    };

    use super::*;
    use crate::dialogs::cancel::CancelRegistry;

    #[derive(Default)]
    struct TestBackend {
        plans: AtomicUsize,
        applies: AtomicUsize,
        cancel_on_plan: Mutex<Option<(OperationId, Arc<CancelRegistry>)>>,
    }

    impl TestBackend {
        fn request_cancel_on_plan(&self, id: OperationId, canceller: Arc<CancelRegistry>) {
            *self
                .cancel_on_plan
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((id, canceller));
        }
    }

    impl Backend for TestBackend {
        fn list(&self, _: &Path, _: &ListOptions) -> CoreResult<Vec<Entry>> {
            Ok(Vec::new())
        }

        fn plan(&self, operation: &Operation) -> CoreResult<Plan> {
            if self.plans.fetch_add(1, Ordering::Relaxed) == 0 {
                let pending = self
                    .cancel_on_plan
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some((id, canceller)) = pending.as_ref() {
                    canceller.request(*id);
                }
            }
            Ok(Plan {
                operation: operation.clone(),
                steps: vec![operation.clone()],
                conflicts: Vec::new(),
            })
        }

        fn apply(&self, _: &Plan, _: ProgressSink) -> CoreResult<UndoToken> {
            Ok(1)
        }

        fn apply_with_options(
            &self,
            _: &Plan,
            _: ProgressSink,
            _: ApplyOptions,
        ) -> CoreResult<UndoToken> {
            self.applies.fetch_add(1, Ordering::Relaxed);
            Ok(1)
        }

        fn undo(&self, _: UndoToken) -> CoreResult<()> {
            Ok(())
        }

        fn watch(&self, _: &Path, _: WatchSink) -> CoreResult<()> {
            Ok(())
        }
    }

    fn copy_plan() -> Plan {
        let operation = Operation::Copy {
            from: PathBuf::from("/source/a"),
            to: PathBuf::from("/dest/a"),
        };
        Plan {
            operation: operation.clone(),
            steps: vec![operation],
            conflicts: Vec::new(),
        }
    }

    fn silent_sink() -> ProgressSink {
        Arc::new(|_| {})
    }

    fn decision(path: &str, action: ConflictAction, rename_to: Option<&str>) -> ConflictDecision {
        ConflictDecision {
            path: PathBuf::from(path),
            action,
            rename_to: rename_to.map(OsString::from),
            apply_to_all: false,
        }
    }

    #[test]
    fn progress_sink_survives_poisoned_state() {
        let state = Arc::new(Mutex::new(ProgressState::new(1)));
        let poisoned = state.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = poisoned.lock().expect("progress lock");
            panic!("poison progress state");
        }));
        let sink = progress_sink(state.clone());
        sink(Progress {
            state: OperationState::Running,
            done: 1,
            total: 1,
            path: None,
        });
        let snapshot = lock_progress(&state);
        assert_eq!(snapshot.state, OperationState::Running);
        assert_eq!(snapshot.done, 1);
    }

    #[test]
    fn resolve_plan_uses_latest_decision_and_safe_apply_to_all_rename() {
        let plan = Plan {
            operation: Operation::Move {
                from: PathBuf::from("/source"),
                to: PathBuf::from("/dest"),
            },
            steps: vec![
                Operation::Copy {
                    from: PathBuf::from("/source/a"),
                    to: PathBuf::from("/dest/a"),
                },
                Operation::Copy {
                    from: PathBuf::from("/source/b"),
                    to: PathBuf::from("/dest/b"),
                },
            ],
            conflicts: Vec::new(),
        };
        let mut apply_all = decision("/dest/b", ConflictAction::Rename, None);
        apply_all.apply_to_all = true;
        let decisions = vec![
            decision("/dest/a", ConflictAction::Overwrite, None),
            decision("/dest/a", ConflictAction::Skip, None),
            apply_all,
        ];
        let resolved = resolve_plan(&plan, &decisions);
        assert_eq!(
            resolved.steps,
            vec![Operation::Copy {
                from: PathBuf::from("/source/b"),
                to: PathBuf::from("/dest/b (copy)"),
            }]
        );
    }

    #[test]
    fn plan_resolution_honors_the_latest_overwrite_decision() {
        let decisions = vec![
            decision("/dest/a", ConflictAction::Overwrite, None),
            decision("/dest/a", ConflictAction::Skip, None),
            decision("/dest/a", ConflictAction::Overwrite, None),
        ];
        assert_eq!(plan_resolution(&decisions), ConflictResolution::Overwrite);
    }

    #[test]
    fn malformed_rename_target_is_rejected_before_apply() {
        let backend = Arc::new(TestBackend::default());
        let runner = OperationRunner::new(backend.clone(), Arc::new(NoopCancel));
        let mut plan = copy_plan();
        plan.conflicts = vec![Conflict {
            path: PathBuf::from("/dest/a"),
            reason: ConflictReason::Exists,
        }];
        let decisions = vec![decision(
            "/dest/a",
            ConflictAction::Rename,
            Some("../escape"),
        )];
        let failure = runner
            .apply_with_decisions(runner.next_operation_id(), &plan, &decisions, silent_sink())
            .expect_err("malformed rename target");
        assert!(failure.to_string().contains("invalid rename target"));
        assert_eq!(backend.applies.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn malformed_plan_state_is_rejected_before_apply() {
        let backend = Arc::new(TestBackend::default());
        let runner = OperationRunner::new(backend.clone(), Arc::new(NoopCancel));
        let plan = Plan {
            operation: Operation::Trash { paths: Vec::new() },
            steps: vec![Operation::Trash {
                paths: vec![PathBuf::new()],
            }],
            conflicts: vec![Conflict {
                path: PathBuf::new(),
                reason: ConflictReason::Exists,
            }],
        };
        let failure = runner
            .apply(runner.next_operation_id(), &plan, silent_sink())
            .expect_err("malformed plan");
        assert!(failure.to_string().contains("conflict without a path"));
        assert_eq!(backend.applies.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn malformed_validation_paths_are_rejected() {
        let backend = Arc::new(TestBackend::default());
        let runner = OperationRunner::new(backend.clone(), Arc::new(NoopCancel));
        assert!(
            runner
                .check_rename(Path::new(""), Path::new("/dest/a"))
                .is_err()
        );
        assert!(runner.check_create(Path::new("")).is_err());
        for invalid in [
            Path::new(".."),
            Path::new("/dest/../a"),
            Path::new("/dest/a\0b"),
            Path::new("/"),
        ] {
            assert!(runner.check_create(invalid).is_err(), "{invalid:?}");
            assert!(
                runner
                    .check_rename(Path::new("/source/a"), invalid)
                    .is_err(),
                "{invalid:?}"
            );
            assert!(
                runner.check_rename(invalid, Path::new("/dest/a")).is_err(),
                "{invalid:?}"
            );
        }
        assert!(
            runner
                .check_rename(Path::new("/source/a"), Path::new("/dest/a"))
                .is_ok()
        );
        assert!(runner.check_create(Path::new("/dest/a")).is_ok());
        assert_eq!(backend.plans.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn duplicate_apply_does_not_start_a_second_operation() {
        let backend = Arc::new(TestBackend::default());
        let runner = OperationRunner::new(backend.clone(), Arc::new(NoopCancel));
        let id = runner.next_operation_id();
        let plan = copy_plan();
        // A second confirm while the first apply is still in flight is a
        // no-op. Sequential applies are allowed: the host owns the operation
        // epoch and never issues the same id twice after completion.
        let guard = runner.claim(id).expect("first claim");
        assert_eq!(
            runner
                .apply(id, &plan, silent_sink())
                .expect("duplicate apply"),
            ApplyOutcome::Cancelled
        );
        assert_eq!(backend.applies.load(Ordering::Relaxed), 0);
        drop(guard);
        assert_eq!(
            runner.apply(id, &plan, silent_sink()).expect("first apply"),
            ApplyOutcome::Done(vec![1])
        );
        assert_eq!(backend.applies.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cancel_raised_during_validation_stops_apply() {
        let backend = Arc::new(TestBackend::default());
        let canceller = Arc::new(CancelRegistry::default());
        let runner = OperationRunner::new(backend.clone(), canceller.clone());
        let id = runner.next_operation_id();
        backend.request_cancel_on_plan(id, canceller);
        assert_eq!(
            runner
                .apply(id, &copy_plan(), silent_sink())
                .expect("cancelled apply"),
            ApplyOutcome::Cancelled
        );
        assert_eq!(backend.applies.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn progress_sink_notifies_only_on_real_changes() {
        let state = Arc::new(Mutex::new(ProgressState::new(2)));
        let calls = Arc::new(AtomicUsize::new(0));
        let sink_calls = calls.clone();
        let sink = super::progress_sink_with(state, move || {
            sink_calls.fetch_add(1, Ordering::SeqCst);
        });
        let running = Progress {
            state: OperationState::Running,
            done: 1,
            total: 2,
            path: None,
        };
        sink(running.clone());
        sink(running);
        sink(Progress {
            state: OperationState::Done,
            done: 2,
            total: 2,
            path: None,
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn split_removal_at_matches_failed_path_or_done_index() {
        let a = PathBuf::from("/dir/a");
        let b = PathBuf::from("/dir/b");
        let c = PathBuf::from("/dir/c");
        let op = Operation::Delete {
            paths: vec![a.clone(), b.clone(), c.clone()],
        };
        let (current, remaining) = split_removal_at(&op, 1, Some(&b)).expect("split");
        assert_eq!(current, Operation::Delete { paths: vec![b] });
        assert_eq!(remaining, Some(Operation::Delete { paths: vec![c.clone()] }));

        let (current, remaining) = split_removal_at(&op, 2, None).expect("split last");
        assert_eq!(current, Operation::Delete { paths: vec![c] });
        assert_eq!(remaining, None);

        let trash = Operation::Trash { paths: vec![a.clone()] };
        let (current, remaining) = split_removal_at(&trash, 0, Some(&a)).expect("split single");
        assert_eq!(current, trash);
        assert_eq!(remaining, None);

        let copy = Operation::Copy { from: a.clone(), to: a };
        assert!(split_removal_at(&copy, 0, None).is_none());
    }
}
