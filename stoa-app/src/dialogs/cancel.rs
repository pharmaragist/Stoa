use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicBool, Ordering};

use stoa_core::api::CancelHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OperationId(pub u64);

pub trait CancelOperation: Send + Sync {
    fn cancel_handle(&self, id: OperationId) -> CancelHandle;
    fn pause_handle(&self, _id: OperationId) -> CancelHandle {
        Arc::new(AtomicBool::new(false))
    }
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
    pause: CancelHandle,
    stage: Stage,
}

#[derive(Debug, Default)]
pub struct CancelRegistry {
    registrations: Mutex<HashMap<OperationId, Registration>>,
}

impl CancelRegistry {
    fn lock_registrations(&self) -> MutexGuard<'_, HashMap<OperationId, Registration>> {
        // A poisoned registry must not take down the UI on every later cancel.
        self.registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn handle(&self, id: OperationId) -> CancelHandle {
        let mut registrations = self.lock_registrations();
        if let Some(registration) = registrations.get(&id) {
            // Never revive a finished id: hand back the same (possibly stale)
            // handle and leave the stage untouched. Only `clear` may remove it.
            return registration.handle.clone();
        }
        let handle = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        registrations.insert(
            id,
            Registration {
                handle: handle.clone(),
                pause,
                stage: Stage::Claimed,
            },
        );
        handle
    }

    pub fn pause_handle(&self, id: OperationId) -> CancelHandle {
        let mut registrations = self.lock_registrations();
        if let Some(registration) = registrations.get(&id) {
            return registration.pause.clone();
        }
        let handle = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        registrations.insert(
            id,
            Registration {
                handle,
                pause: pause.clone(),
                stage: Stage::Claimed,
            },
        );
        pause
    }

    pub fn set_paused(&self, id: OperationId, paused: bool) -> bool {
        let mut registrations = self.lock_registrations();
        match registrations.get_mut(&id) {
            Some(registration) if registration.stage == Stage::Finished => false,
            Some(registration) => {
                registration.pause.store(paused, Ordering::SeqCst);
                true
            }
            None => {
                registrations.insert(
                    id,
                    Registration {
                        handle: Arc::new(AtomicBool::new(false)),
                        pause: Arc::new(AtomicBool::new(paused)),
                        stage: Stage::Claimed,
                    },
                );
                true
            }
        }
    }

    pub fn is_paused(&self, id: OperationId) -> bool {
        let registrations = self.lock_registrations();
        registrations.get(&id).is_some_and(|registration| {
            registration.stage != Stage::Finished && registration.pause.load(Ordering::SeqCst)
        })
    }

    pub fn request(&self, id: OperationId) -> bool {
        let mut registrations = self.lock_registrations();
        match registrations.get_mut(&id) {
            Some(registration) if registration.stage == Stage::Finished => {
                // A finished operation is immutable until `clear`.
                false
            }
            Some(registration) => {
                // Repeated requests keep the same handle and the same flag.
                if !is_cancelled(&registration.handle) {
                    request_cancel(&registration.handle);
                }
                // Unblock a paused worker so cancellation completes promptly.
                registration.pause.store(false, Ordering::SeqCst);
                true
            }
            None => {
                // Cancel before the operation claims its handle.
                registrations.insert(
                    id,
                    Registration {
                        handle: Arc::new(AtomicBool::new(true)),
                        pause: Arc::new(AtomicBool::new(false)),
                        stage: Stage::Requested,
                    },
                );
                true
            }
        }
    }

    pub fn is_requested(&self, id: OperationId) -> bool {
        let registrations = self.lock_registrations();
        registrations.get(&id).is_some_and(|registration| {
            registration.stage != Stage::Finished && is_cancelled(&registration.handle)
        })
    }

    pub fn finish(&self, id: OperationId) -> bool {
        let mut registrations = self.lock_registrations();
        let Some(registration) = registrations.get_mut(&id) else {
            return false;
        };
        if registration.stage == Stage::Finished {
            return false;
        }
        registration.stage = Stage::Finished;
        registration.pause.store(false, Ordering::SeqCst);
        true
    }

    pub fn clear(&self, id: OperationId) -> bool {
        let mut registrations = self.lock_registrations();
        let removable = registrations.get(&id).is_some_and(|registration| {
            // Finished registrations may still have stale handles alive; drop
            // the registry entry anyway. Live registrations are only dropped
            // when nobody outside the registry holds their handle.
            registration.stage == Stage::Finished || Arc::strong_count(&registration.handle) == 1
        });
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

    fn pause_handle(&self, id: OperationId) -> CancelHandle {
        self.pause_handle(id)
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    #[test]
    fn repeated_requests_keep_one_live_handle() {
        let registry = CancelRegistry::default();
        let id = OperationId(1);
        let handle = registry.handle(id);

        assert!(registry.request(id));
        assert!(registry.request(id));
        assert!(is_cancelled(&handle));
        assert!(Arc::ptr_eq(&handle, &registry.handle(id)));
    }

    #[test]
    fn request_before_claim_survives_until_the_handle_is_taken() {
        let registry = CancelRegistry::default();
        let id = OperationId(2);

        assert!(registry.request(id));
        assert!(registry.is_requested(id));
        assert!(registry.request(id));

        let handle = registry.handle(id);
        assert!(is_cancelled(&handle));
        assert!(Arc::ptr_eq(&handle, &registry.handle(id)));
    }

    #[test]
    fn clear_removes_a_pre_start_request_that_was_never_claimed() {
        let registry = CancelRegistry::default();
        let id = OperationId(3);

        assert!(registry.request(id));
        assert!(registry.is_requested(id));
        assert!(registry.clear(id));
        assert!(!registry.clear(id));
        assert!(!registry.is_requested(id));

        let fresh = registry.handle(id);
        assert!(!is_cancelled(&fresh));
    }

    #[test]
    fn clear_waits_for_outstanding_live_handles() {
        let registry = CancelRegistry::default();
        let id = OperationId(4);
        let handle = registry.handle(id);

        assert!(!registry.clear(id));
        drop(handle);
        assert!(registry.clear(id));
    }

    #[test]
    fn finished_id_stays_finished_until_clear() {
        let registry = CancelRegistry::default();
        let id = OperationId(5);
        let handle = registry.handle(id);

        assert!(registry.finish(id));
        assert!(!registry.finish(id));
        assert!(!registry.request(id));
        assert!(!registry.is_requested(id));

        // `handle` returns the same stale handle; it must not mint a fresh
        // cancellable handle for a reused id.
        assert!(Arc::ptr_eq(&handle, &registry.handle(id)));

        assert!(registry.clear(id));
        let fresh = registry.handle(id);
        assert!(!Arc::ptr_eq(&handle, &fresh));
        assert!(!is_cancelled(&fresh));
        assert!(!registry.is_requested(id));
    }

    #[test]
    fn stale_handle_cannot_cancel_a_reused_id() {
        let registry = CancelRegistry::default();
        let id = OperationId(6);
        let stale = registry.handle(id);

        assert!(registry.finish(id));
        assert!(registry.clear(id));

        let fresh = registry.handle(id);
        request_cancel(&stale);
        assert!(is_cancelled(&stale));
        assert!(!is_cancelled(&fresh));
        assert!(!registry.is_requested(id));

        // A live registration still cancels normally after a stale click.
        assert!(registry.request(id));
        assert!(is_cancelled(&fresh));
        assert!(registry.is_requested(id));
    }

    #[test]
    fn poisoned_registry_remains_usable() {
        let registry = CancelRegistry::default();
        let poisoned = catch_unwind(AssertUnwindSafe(|| {
            let _guard = registry.lock_registrations();
            panic!("poison the registry");
        }));
        assert!(poisoned.is_err());

        let id = OperationId(7);
        let handle = registry.handle(id);
        assert!(registry.request(id));
        assert!(is_cancelled(&handle));
        assert!(registry.is_requested(id));
        assert!(registry.finish(id));
        assert!(registry.clear(id));
    }
}
