use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use stoa_core::api::{
    ApplyOptions, Backend, ConflictResolution, CoreError, Operation, OperationState, Plan,
    Progress, ProgressSink, UndoToken,
};

use crate::dialogs::cancel::{CancelOperation, NoopCancel, OperationId, is_cancelled};
use crate::dialogs::state::{ConflictAction, ConflictDecision, OperationFailure, operation_path};

static UNDO_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Done(Vec<UndoToken>),
    Cancelled,
}

#[derive(Clone)]
pub struct OperationRunner {
    backend: Arc<dyn Backend>,
    canceller: Arc<dyn CancelOperation>,
    next_id: Arc<AtomicU64>,
}

impl OperationRunner {
    pub fn new(backend: Arc<dyn Backend>, canceller: Arc<dyn CancelOperation>) -> Self {
        Self {
            backend,
            canceller,
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn with_backend(backend: Arc<dyn Backend>) -> Self {
        Self::new(backend, Arc::new(NoopCancel))
    }

    pub fn next_operation_id(&self) -> OperationId {
        OperationId(
            self.next_id
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        )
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
        let unresolved = plan.conflicts.iter().find(|conflict| {
            !decisions
                .iter()
                .any(|decision| decision.apply_to_all || decision.path == conflict.path)
        });
        if let Some(conflict) = unresolved {
            return Err(OperationFailure::from_conflict(
                &plan.operation,
                &conflict.reason,
                &conflict.path,
            ));
        }
        let resolved = resolve_plan(plan, decisions);
        let total = resolved.steps.len().max(1) as u64;
        let cancel = self.canceller.cancel_handle(id);
        if is_cancelled(&cancel) {
            sink(Progress {
                state: OperationState::Cancelled,
                done: 0,
                total,
                path: operation_path(&plan.operation),
            });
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
        self.check_resolved_steps(&resolved, decisions)?;
        let options = ApplyOptions {
            resolution: plan_resolution(decisions),
            cancel: cancel.clone(),
        };
        let path = operation_path(&resolved.operation);
        let last_done = Arc::new(AtomicU64::new(0));
        let sink_path = path.clone();
        let sink_last_done = last_done.clone();
        let step_sink = sink.clone();
        let wrapped: ProgressSink = Arc::new(move |update| {
            let done = update.done.min(total);
            sink_last_done.store(done, std::sync::atomic::Ordering::Relaxed);
            let state = match update.state {
                OperationState::Done => OperationState::Running,
                other => other,
            };
            step_sink(Progress {
                state,
                done,
                total,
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
                    done: last_done.load(std::sync::atomic::Ordering::Relaxed),
                    total,
                    path,
                });
                Ok(ApplyOutcome::Cancelled)
            }
            Err(error) => {
                let failure = OperationFailure::from_core(&resolved.operation, &error);
                sink(Progress {
                    state: OperationState::Failed,
                    done: last_done.load(std::sync::atomic::Ordering::Relaxed),
                    total,
                    path,
                });
                Err(failure)
            }
        }
    }

    fn check_resolved_steps(
        &self,
        resolved: &Plan,
        decisions: &[ConflictDecision],
    ) -> Result<(), OperationFailure> {
        for step in &resolved.steps {
            let fresh = self
                .backend
                .plan(step)
                .map_err(|error| OperationFailure::from_core(step, &error))?;
            for conflict in fresh.conflicts {
                if !operation_paths(step).contains(&conflict.path) {
                    continue;
                }
                if matches!(conflict.reason, stoa_core::api::ConflictReason::Exists)
                    && decisions.iter().any(|decision| {
                        decision.path == conflict.path
                            && decision.action == ConflictAction::Overwrite
                    })
                {
                    continue;
                }
                return Err(OperationFailure::from_conflict(
                    &resolved.operation,
                    &conflict.reason,
                    &conflict.path,
                ));
            }
        }
        Ok(())
    }

    pub fn check_rename(&self, from: &Path, to: &Path) -> Result<(), OperationFailure> {
        let operation = Operation::Rename {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        };
        let plan = self.plan(&operation)?;
        for conflict in &plan.conflicts {
            if matches!(
                conflict.reason,
                stoa_core::api::ConflictReason::Exists
                    | stoa_core::api::ConflictReason::DestinationInsideSource
                    | stoa_core::api::ConflictReason::MissingSource
            ) {
                return Err(OperationFailure::from_conflict(
                    &operation,
                    &conflict.reason,
                    &conflict.path,
                ));
            }
        }
        Ok(())
    }

    /// Validate a future `CreateFolder` target without touching the filesystem.
    pub fn check_create(&self, path: &Path) -> Result<(), OperationFailure> {
        let operation = Operation::CreateFolder {
            path: path.to_path_buf(),
        };
        let plan = self.plan(&operation)?;
        if let Some(conflict) = plan.conflicts.first() {
            return Err(OperationFailure::from_conflict(
                &operation,
                &conflict.reason,
                &conflict.path,
            ));
        }
        Ok(())
    }
}

pub fn resolve_plan(plan: &Plan, decisions: &[ConflictDecision]) -> Plan {
    let steps = plan
        .steps
        .iter()
        .filter_map(|step| {
            let destination = operation_path(step);
            let decision = decisions
                .iter()
                .find(|decision| destination.as_ref() == Some(&decision.path));
            match decision {
                Some(decision) if decision.action == ConflictAction::Skip => None,
                Some(decision) if decision.action == ConflictAction::Rename => {
                    let name = decision.rename_to.clone().unwrap_or_default();
                    Some(with_destination(step, decision.path.with_file_name(name)))
                }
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
        .find(|decision| decision.action == ConflictAction::Overwrite)
        .map(|decision| decision.action.resolution())
        .unwrap_or_default()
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

pub fn progress_sink(state: Arc<Mutex<crate::dialogs::state::ProgressState>>) -> ProgressSink {
    Arc::new(move |progress| {
        state.lock().unwrap().update(progress);
    })
}
