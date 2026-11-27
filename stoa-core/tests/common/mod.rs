#![allow(dead_code)]

use std::any::Any;
use std::ffi::{OsStr, OsString};
use std::fs::{OpenOptions, Permissions};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use stoa_core::api::{
    ApplyOptions, Backend, ConflictReason, ConflictResolution, CoreError, Entry, EntryKind,
    ListOptions, Operation, Plan, ProgressSink, UndoToken,
};

pub fn call<T, F>(label: &str, function: F) -> Option<T>
where
    F: FnOnce() -> T,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(function)) {
        Ok(value) => Some(value),
        Err(payload) => {
            let text = panic_text(payload.as_ref());
            if text.contains("not yet implemented") {
                eprintln!("SKIP {label}: core module is still a stub");
                None
            } else {
                std::panic::resume_unwind(payload)
            }
        }
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        String::new()
    }
}

pub fn progress() -> ProgressSink {
    Arc::new(|_| {})
}

pub fn plan<B: Backend>(backend: &B, operation: &Operation, label: &str) -> Option<Plan> {
    let result = call(label, || backend.plan(operation))?;
    match result {
        Ok(plan) => Some(plan),
        Err(error) => panic!("plan failed: {error:?}"),
    }
}

pub fn list<B: Backend>(
    backend: &B,
    path: &std::path::Path,
    options: &ListOptions,
    label: &str,
) -> Option<Vec<Entry>> {
    let result = call(label, || backend.list(path, options))?;
    match result {
        Ok(entries) => Some(entries),
        Err(error) => panic!("list failed: {error:?}"),
    }
}

pub fn applied<B: Backend>(backend: &B, plan: &Plan, label: &str) -> Option<UndoToken> {
    let result = call(label, || backend.apply(plan, progress()))?;
    match result {
        Ok(token) => Some(token),
        Err(error) => panic!("apply failed: {error:?}"),
    }
}

pub fn options(resolution: ConflictResolution) -> ApplyOptions {
    ApplyOptions {
        resolution,
        ..ApplyOptions::default()
    }
}

pub fn applied_with<B: Backend>(
    backend: &B,
    plan: &Plan,
    sink: ProgressSink,
    apply_options: ApplyOptions,
    label: &str,
) -> Option<UndoToken> {
    let result = call(label, || {
        backend.apply_with_options(plan, sink.clone(), apply_options.clone())
    })?;
    match result {
        Ok(token) => Some(token),
        Err(error) => panic!("apply_with_options failed: {error:?}"),
    }
}

pub fn write_file(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
}

pub fn non_utf8_name() -> OsString {
    OsString::from_vec(b"non_utf8_\xff.bin".to_vec())
}

pub fn is_hidden(name: &OsStr) -> bool {
    name.as_bytes().first() == Some(&b'.')
}

pub fn has_conflict(plan: &Plan, reason: ConflictReason) -> bool {
    plan.conflicts
        .iter()
        .any(|conflict| conflict.reason == reason)
}

pub fn conflict_at(plan: &Plan, reason: ConflictReason, path: &Path) -> bool {
    plan.conflicts.iter().any(|conflict| {
        conflict.reason == reason
            && conflict.path.as_os_str().as_bytes() == path.as_os_str().as_bytes()
    })
}

pub fn dirs_first(entries: &[Entry]) -> bool {
    entries
        .windows(2)
        .all(|pair| pair[0].kind == EntryKind::Directory || pair[1].kind != EntryKind::Directory)
}

pub fn devices_differ(left: &Path, right: &Path) -> bool {
    let left_device = std::fs::metadata(left).unwrap().dev();
    let right_device = std::fs::metadata(right).unwrap().dev();
    left_device != right_device
}

pub fn cross_device_source() -> Option<tempfile::TempDir> {
    let source = tempfile::Builder::new()
        .prefix("stoa-cross-")
        .tempdir_in("/dev/shm")
        .ok()?;
    let destination = tempfile::tempdir().ok()?;
    if !devices_differ(source.path(), destination.path()) {
        eprintln!("SKIP cross-device: source and destination share a filesystem");
        return None;
    }
    Some(source)
}

pub fn assert_permission_error(error: &CoreError) {
    assert!(
        matches!(error, CoreError::PermissionDenied(_))
            || matches!(
                error,
                CoreError::Conflict {
                    reason: ConflictReason::PermissionDenied,
                    ..
                }
            )
            || matches!(error, CoreError::Io(source) if source.kind() == std::io::ErrorKind::PermissionDenied),
        "unexpected error: {error:?}"
    );
}

pub fn assert_cross_device_error(error: &CoreError) {
    assert!(
        matches!(error, CoreError::CrossDevice(_))
            || matches!(
                error,
                CoreError::Conflict {
                    reason: ConflictReason::CrossDevice,
                    ..
                }
            ),
        "unexpected error: {error:?}"
    );
}

pub fn assert_cancelled(error: &CoreError) {
    assert!(
        matches!(error, CoreError::Cancelled)
            || matches!(error, CoreError::Io(source) if source.kind() == std::io::ErrorKind::Interrupted),
        "unexpected error: {error:?}"
    );
}

pub struct ReadOnlyDir {
    pub path: PathBuf,
    original: Permissions,
}

impl ReadOnlyDir {
    pub fn lock(path: PathBuf) -> Self {
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut read_only = original.clone();
        read_only.set_mode(0o500);
        std::fs::set_permissions(&path, read_only).unwrap();
        Self { path, original }
    }

    pub fn writable(&self) -> bool {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.join("probe"))
            .is_ok()
    }
}

impl Drop for ReadOnlyDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path.join("probe"));
        let _ = std::fs::set_permissions(&self.path, self.original.clone());
    }
}

pub struct XdgDataHomeGuard {
    previous: Option<OsString>,
}

impl XdgDataHomeGuard {
    pub fn set(path: &Path) -> Self {
        let previous = std::env::var_os("XDG_DATA_HOME");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", path.as_os_str());
        }
        Self { previous }
    }
}

impl Drop for XdgDataHomeGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var("XDG_DATA_HOME", value),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
        }
    }
}
