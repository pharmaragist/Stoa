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
        let mut tokens = Vec::new();
        for (index, step) in resolved.steps.iter().enumerate() {
            if is_cancelled(&cancel) {
                sink(Progress {
                    state: OperationState::Cancelled,
                    done: index as u64,
                    total,
                    path: operation_path(step),
                });
                return Ok(ApplyOutcome::Cancelled);
            }
            let base = index as u64;
            let step_path = operation_path(step);
            let path_for_sink = step_path.clone();
            let step_sink = sink.clone();
            let wrapped: ProgressSink = Arc::new(move |update| {
                let state = match update.state {
                    OperationState::Done => OperationState::Running,
                    other => other,
                };
                step_sink(Progress {
                    state,
                    done: base + update.done.min(1),
                    total,
                    path: update.path.or_else(|| path_for_sink.clone()),
                });
            });
            let step_plan = Plan {
                operation: step.clone(),
                steps: vec![step.clone()],
                conflicts: Vec::new(),
            };
            let options = ApplyOptions {
                resolution: resolution_for(step, decisions),
                cancel: cancel.clone(),
            };
            match self
                .backend
                .apply_with_options(&step_plan, wrapped, options)
            {
                Ok(token) => tokens.push(token),
                Err(CoreError::Cancelled) => {
                    sink(Progress {
                        state: OperationState::Cancelled,
                        done: base,
                        total,
                        path: step_path,
                    });
                    return Ok(ApplyOutcome::Cancelled);
                }
                Err(error) => {
                    let failure = OperationFailure::from_core(step, &error);
                    sink(Progress {
                        state: OperationState::Failed,
                        done: base,
                        total,
                        path: step_path,
                    });
                    return Err(failure);
                }
            }
        }
        sink(Progress {
            state: OperationState::Done,
            done: total,
            total,
            path: None,
        });
        Ok(ApplyOutcome::Done(tokens))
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

fn resolution_for(step: &Operation, decisions: &[ConflictDecision]) -> ConflictResolution {
    let destination = operation_path(step);
    decisions
        .iter()
        .find(|decision| destination.as_ref() == Some(&decision.path))
        .map(|decision| decision.action.resolution())
        .unwrap_or_default()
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
