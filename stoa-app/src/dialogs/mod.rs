mod actions;
mod cancel;
mod operations;
mod state;
mod views;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::Mutex;

use stoa_core::api::ProgressSink;

pub use crate::actions::{
    ApplyToAll, Cancel, CancelOperation as CancelOperationAction, Confirm, OverwriteConflict,
    Rename, RenameConflict, SkipConflict,
};
pub use cancel::{CancelOperation, CancelRegistry, NoopCancel, OperationId};
pub use operations::{ApplyOutcome, OperationRunner, progress_sink};
pub use state::{
    ConflictAction, ConflictDecision, DeleteRequest, InlineRenameState, OperationFailure,
    ProgressState, delete_request,
};
pub use views::{
    InlineRenameView, ProgressPanel, open_conflict_dialog, open_delete_confirmation,
    open_error_dialog,
};

pub const DIALOG_CONTEXT: &str = "dialog";

#[derive(Clone, Debug, Default)]
pub struct DialogState {
    progress: Arc<Mutex<ProgressState>>,
    canceller: Arc<CancelRegistry>,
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
        self.progress.lock().unwrap().clone()
    }

    pub fn begin(&self, id: OperationId, total: u64) {
        *self.progress.lock().unwrap() = ProgressState::new(total);
        let _ = self.canceller.handle(id);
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
            self.progress.lock().unwrap().cancel();
        }
        requested
    }

    pub fn is_cancelled(&self, id: OperationId) -> bool {
        self.canceller.is_requested(id)
    }

    pub fn complete(&self, id: OperationId) -> bool {
        let finished = self.progress.lock().unwrap().is_terminal();
        if finished {
            self.canceller.clear(id)
        } else {
            false
        }
    }

    pub fn fail(&self, failure: OperationFailure) {
        self.progress.lock().unwrap().fail(failure);
    }
}

pub fn init(cx: &mut gpui::App) -> DialogState {
    actions::init(cx);
    DialogState::new()
}
