use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::api::{
    Backend, CoreResult, Entry, ListOptions, Operation, Plan, ProgressSink, UndoToken, WatchSink,
};
use crate::ops::copy_move;
use crate::ops::fs_basic;
use crate::undo::UndoStack;
use crate::watch::WatchGuard;

pub struct LocalBackend {
    cancel: Arc<AtomicBool>,
    undo: Mutex<UndoStack>,
    watch: Mutex<Option<WatchGuard>>,
}

impl Default for LocalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalBackend {
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            undo: Mutex::new(UndoStack::new()),
            watch: Mutex::new(None),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn clear_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
    }

    pub fn is_undo_empty(&self) -> bool {
        self.undo.lock().unwrap().is_empty()
    }

    fn run_plan(&self, plan: &Plan, progress: ProgressSink) -> CoreResult<Vec<Operation>> {
        match &plan.operation {
            Operation::Copy { .. } => copy_move::copy(plan, progress, self.cancel.clone()),
            Operation::Move { .. } => copy_move::move_(plan, progress, self.cancel.clone()),
            Operation::CreateFolder { .. }
            | Operation::Rename { .. }
            | Operation::Trash { .. }
            | Operation::Delete { .. } => fs_basic::apply(plan, progress, self.cancel.clone()),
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
        self.clear_cancel();
        let inverses = self.run_plan(plan, progress)?;
        if !plan.operation.is_undoable() || inverses.is_empty() {
            return Ok(0);
        }
        Ok(self.undo.lock().unwrap().push(inverses))
    }

    fn undo(&self, token: UndoToken) -> CoreResult<()> {
        self.clear_cancel();
        let steps = self.undo.lock().unwrap().pop(token)?;
        let noop: ProgressSink = Arc::new(|_| {});
        for step in steps.iter().rev() {
            let plan = self.plan(step)?;
            self.run_plan(&plan, noop.clone())?;
        }
        Ok(())
    }

    fn watch(&self, path: &Path, sink: WatchSink) -> CoreResult<()> {
        let guard = crate::watch::watch(path, sink)?;
        *self.watch.lock().unwrap() = Some(guard);
        Ok(())
    }
}
