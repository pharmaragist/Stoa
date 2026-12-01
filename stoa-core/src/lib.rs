use std::sync::{Mutex, MutexGuard};

/// Recover a mutex guard after a panic in another thread poisoned the lock.
/// Keeping the backend usable avoids turning an unrelated failure into a
/// second panic on every later call.
pub(crate) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub mod api;
pub mod error;
pub mod fake;
pub mod listing;
pub mod local;
pub mod ops;
pub mod plan;
pub mod undo;
pub mod watch;

pub use api::*;
pub use fake::FakeBackend;
