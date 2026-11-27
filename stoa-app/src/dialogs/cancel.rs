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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Requested,
    Claimed,
    Finished,
}

#[derive(Debug)]
struct Registration {
    handle: CancelHandle,
    stage: Stage,
}

#[derive(Debug, Default)]
pub struct CancelRegistry {
    registrations: Mutex<HashMap<OperationId, Registration>>,
}

impl CancelRegistry {
    pub fn handle(&self, id: OperationId) -> CancelHandle {
        let mut registrations = self.registrations.lock().unwrap();
        let registration = registrations.entry(id).or_insert_with(|| Registration {
            handle: Arc::new(AtomicBool::new(false)),
            stage: Stage::Claimed,
        });
        if registration.stage == Stage::Finished {
            registration.handle = Arc::new(AtomicBool::new(false));
        }
        registration.stage = Stage::Claimed;
        registration.handle.clone()
    }

    pub fn request(&self, id: OperationId) -> bool {
        let mut registrations = self.registrations.lock().unwrap();
        let registration = registrations.entry(id).or_insert_with(|| Registration {
            handle: Arc::new(AtomicBool::new(true)),
            stage: Stage::Requested,
        });
        if registration.stage == Stage::Finished {
            registration.handle = Arc::new(AtomicBool::new(true));
            registration.stage = Stage::Requested;
        }
        request_cancel(&registration.handle);
        true
    }

    pub fn is_requested(&self, id: OperationId) -> bool {
        let registrations = self.registrations.lock().unwrap();
        registrations
            .get(&id)
            .is_some_and(|registration| is_cancelled(&registration.handle))
    }

    pub fn finish(&self, id: OperationId) -> bool {
        let mut registrations = self.registrations.lock().unwrap();
        let Some(registration) = registrations.get_mut(&id) else {
            return false;
        };
        if registration.stage == Stage::Finished {
            return false;
        }
        registration.stage = Stage::Finished;
        true
    }

    pub fn clear(&self, id: OperationId) -> bool {
        let mut registrations = self.registrations.lock().unwrap();
        let removable = match registrations.get(&id) {
            Some(registration) => match registration.stage {
                Stage::Finished => true,
                Stage::Requested => false,
                Stage::Claimed => Arc::strong_count(&registration.handle) == 1,
            },
            None => false,
        };
        if removable {
            registrations.remove(&id);
        }
        removable
    }
}

impl CancelOperation for CancelRegistry {
    fn cancel_handle(&self, id: OperationId) -> CancelHandle {
        self.handle(id)
    }
}
