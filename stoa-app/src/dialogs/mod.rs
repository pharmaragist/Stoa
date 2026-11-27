mod actions;
mod cancel;
mod operations;
mod state;
mod views;

#[cfg(test)]
mod tests;

pub use actions::{CancelRename, ConfirmRename, RENAME_CONTEXT};
pub use cancel::{
    CancelOperation, CancelRegistry, NoopCancel, OperationId, is_cancelled, request_cancel,
};
pub use operations::{ApplyOutcome, OperationRunner, progress_sink, resolve_plan};
pub use state::{
    ConflictAction, ConflictChoiceState, ConflictDecision, DeleteConfirmation, DeleteRequest,
    InlineRenameState, OperationFailure, ProgressState, delete_request, operation_label,
    operation_path,
};
pub use views::{
    InlineRenameView, ProgressPanel, open_conflict_dialog, open_delete_confirmation,
    open_error_dialog,
};

pub fn init(cx: &mut gpui::App) {
    actions::init(cx);
}
