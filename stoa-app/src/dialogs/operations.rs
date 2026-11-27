use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use stoa_core::api::{
    Backend, CoreError, Operation, OperationState, Plan, Progress, ProgressSink, UndoToken,
};

use crate::dialogs::cancel::{CancelOperation, NoopCancel, OperationId};
use crate::dialogs::state::{OperationFailure, operation_path};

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
        OperationId(self.next_id.fetch_add(1, Ordering::Relaxed))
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
        if let Some(conflict) = plan.conflicts.first() {
            return Err(OperationFailure::from_conflict(
                &plan.operation,
                &conflict.reason,
                &conflict.path,
            ));
        }
        let total = plan.steps.len().max(1) as u64;
        if self.canceller.is_requested(id) {
            sink(Progress {
                state: OperationState::Cancelled,
                done: 0,
                total,
                path: operation_path(&plan.operation),
            });
            return Ok(ApplyOutcome::Cancelled);
        }
        let mut tokens = Vec::new();
        for (index, step) in plan.steps.iter().enumerate() {
            if self.canceller.is_requested(id) {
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
            let wrapped: ProgressSink = Arc::new(move |update| {
                let state = match update.state {
                    OperationState::Done => OperationState::Running,
                    other => other,
                };
                sink(Progress {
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
            match self.backend.apply(&step_plan, wrapped.clone()) {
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

pub fn progress_sink(state: Arc<Mutex<crate::dialogs::state::ProgressState>>) -> ProgressSink {
    Arc::new(move |progress| {
        state.lock().unwrap().update(progress);
    })
}
