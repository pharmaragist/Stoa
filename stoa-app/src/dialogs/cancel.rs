use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OperationId(pub u64);

pub trait CancelOperation: Send + Sync {
    fn cancel(&self, id: OperationId);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoopCancel;

impl CancelOperation for NoopCancel {
    fn cancel(&self, _: OperationId) {}
}

#[derive(Debug, Default)]
pub struct CancelRegistry {
    requested: Mutex<HashMap<OperationId, bool>>,
}

impl CancelRegistry {
    pub fn request(&self, id: OperationId) {
        self.requested.lock().unwrap().insert(id, true);
    }

    pub fn is_requested(&self, id: OperationId) -> bool {
        self.requested
            .lock()
            .unwrap()
            .get(&id)
            .copied()
            .unwrap_or(false)
    }

    pub fn clear(&self, id: OperationId) {
        self.requested.lock().unwrap().remove(&id);
    }
}

impl CancelOperation for CancelRegistry {
    fn cancel(&self, id: OperationId) {
        self.request(id);
    }
}
