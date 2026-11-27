use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use stoa_core::api::CancelHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OperationId(pub u64);

pub trait CancelOperation: Send + Sync {
    fn cancel_handle(&self, id: OperationId) -> CancelHandle;
}

pub fn request_cancel(handle: &CancelHandle) {
    handle.store(true, Ordering::SeqCst);
}

pub fn is_cancelled(handle: &CancelHandle) -> bool {
    handle.load(Ordering::SeqCst)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoopCancel;

impl CancelOperation for NoopCancel {
    fn cancel_handle(&self, _: OperationId) -> CancelHandle {
        Arc::new(AtomicBool::new(false))
    }
}

#[derive(Debug, Default)]
pub struct CancelRegistry {
    handles: Mutex<HashMap<OperationId, CancelHandle>>,
}

impl CancelRegistry {
    pub fn handle(&self, id: OperationId) -> CancelHandle {
        self.handles
            .lock()
            .unwrap()
            .entry(id)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    pub fn request(&self, id: OperationId) {
        request_cancel(&self.handle(id));
    }

    pub fn is_requested(&self, id: OperationId) -> bool {
        is_cancelled(&self.handle(id))
    }

    pub fn clear(&self, id: OperationId) {
        self.handles.lock().unwrap().remove(&id);
    }
}

impl CancelOperation for CancelRegistry {
    fn cancel_handle(&self, id: OperationId) -> CancelHandle {
        self.handle(id)
    }
}
