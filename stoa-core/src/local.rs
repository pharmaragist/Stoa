use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::api::{
    ApplyOptions, Backend, CoreError, CoreResult, Entry, INVALID_UNDO_TOKEN, ListOptions,
    Operation, Plan, ProgressSink, UndoToken, WatchSink,
};
use crate::ops::copy_move;
use crate::ops::fs_basic;
use crate::undo::UndoStack;
use crate::watch::WatchGuard;

pub struct LocalBackend {
    undo: Mutex<UndoStack>,
    watch: Mutex<Vec<WatchGuard>>,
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
            watch: Mutex::new(Vec::new()),
        }
    }

    pub fn is_undo_empty(&self) -> bool {
        self.undo.lock().unwrap().is_empty()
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
        Ok(self.undo.lock().unwrap().push(inverses))
    }

    fn undo(&self, token: UndoToken) -> CoreResult<()> {
        let mut undo = self.undo.lock().unwrap();
        let steps = undo.peek(token)?;
        let options = ApplyOptions::default();
        let noop: ProgressSink = Arc::new(|_| {});
        for step in steps.iter().rev() {
            let plan = self.plan(step)?;
            if let Some(conflict) = plan.conflicts.first() {
                return Err(CoreError::Conflict {
                    path: conflict.path.clone(),
                    reason: conflict.reason,
                });
            }
            self.run_plan(&plan, noop.clone(), &options)?;
        }
        undo.pop(token)?;
        Ok(())
    }

    fn watch(&self, path: &Path, sink: WatchSink) -> CoreResult<()> {
        let guard = crate::watch::watch(path, sink)?;
        self.watch.lock().unwrap().push(guard);
        Ok(())
    }
}
