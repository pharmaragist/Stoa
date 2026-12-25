mod actions;
mod cancel;
mod operations;
mod state;
mod views;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use stoa_core::api::ProgressSink;

fn poison_safe_lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub use crate::actions::{
    ApplyToAll, Cancel, CancelOperation as CancelOperationAction, Confirm, OverwriteConflict,
    Rename, RenameConflict, SkipConflict,
};
pub use cancel::{CancelOperation, CancelRegistry, NoopCancel, OperationId};
pub use operations::{
    ApplyOutcome, OperationRunner, progress_sink, progress_sink_with, split_removal_at,
};
pub use state::{
    ConflictAction, ConflictDecision, DeleteRequest, InlineRenameState, OperationFailure,
    ProgressState, delete_request, operation_label, operation_path,
};
pub use views::{
    ItemErrorChoice, NameDialog, NameDialogToken, ProgressPanel, open_alert_dialog,
    open_confirm_dialog, open_conflict_dialog, open_delete_confirmation, open_error_dialog,
    open_item_error_dialog, open_ownership_dialog,
};

pub const DIALOG_CONTEXT: &str = "dialog";

#[derive(Clone, Debug, Default)]
pub struct DialogState {
    progress: Arc<Mutex<ProgressState>>,
    canceller: Arc<CancelRegistry>,
    active: Arc<Mutex<Option<OperationId>>>,
}

impl DialogState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn progress(&self) -> Arc<Mutex<ProgressState>> {
        self.progress.clone()
    }

    pub fn canceller(&self) -> Arc<CancelRegistry> {
        self.canceller.clone()
    }

    pub fn snapshot(&self) -> ProgressState {
        poison_safe_lock(&self.progress).clone()
    }

    pub fn begin(&self, id: OperationId, total: u64) {
        let mut active = poison_safe_lock(&self.active);
        *poison_safe_lock(&self.progress) = ProgressState::new(total);
        let _ = self.canceller.handle(id);
        *active = Some(id);
    }

    pub fn progress_sink(&self) -> ProgressSink {
        progress_sink(self.progress.clone())
    }

    pub fn progress_panel(&self, id: OperationId) -> ProgressPanel {
        ProgressPanel::new(self.progress.clone(), self.canceller.clone(), id)
    }

    pub fn request_cancel(&self, id: OperationId) -> bool {
        let requested = self.canceller.request(id);
        if requested {
            poison_safe_lock(&self.progress).cancel();
        }
        requested
    }

    pub fn is_cancelled(&self, id: OperationId) -> bool {
        self.canceller.is_requested(id)
    }

    pub fn complete(&self, id: OperationId) -> bool {
        let mut active = poison_safe_lock(&self.active);
        if *active != Some(id) {
            return false;
        }
        if !poison_safe_lock(&self.progress).is_terminal() {
            return false;
        }
        self.canceller.finish(id);
        let completed = self.canceller.clear(id);
        *active = None;
        completed
    }

    pub fn fail(&self, failure: OperationFailure) {
        poison_safe_lock(&self.progress).fail(failure);
    }
}

pub fn init(cx: &mut gpui::App) -> DialogState {
    actions::init(cx);
    DialogState::new()
}
