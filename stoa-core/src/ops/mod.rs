//! Filesystem operation execution.
//!
//! Invariants shared by both backends in this module:
//! - copies are staged in a temporary sibling and published by rename, so a
//!   destination is never partially written;
//! - there is no operation journal: recovery relies on atomic rename and on
//!   best-effort cleanup of temporary paths;
//! - permanent deletes produce no inverse, and every operation produces at
//!   most one inverse entry for the single linear undo stack;
//! - paths are passed to the OS as the original `OsString`/`PathBuf`, never
//!   through lossy string conversions.

pub type CancelFlag = crate::api::CancelHandle;

pub mod copy_move;
pub mod fs_basic;
