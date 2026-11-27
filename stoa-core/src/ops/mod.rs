use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub type CancelFlag = Arc<AtomicBool>;

pub mod copy_move;
pub mod fs_basic;
