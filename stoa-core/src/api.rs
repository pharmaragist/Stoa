use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use thiserror::Error;

pub type EntryId = u64;
pub type UndoToken = u64;
pub type CancelHandle = Arc<AtomicBool>;

pub const INVALID_UNDO_TOKEN: UndoToken = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: EntryId,
    pub name: OsString,
    pub path: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
    pub show_hidden: bool,
    pub sort_key: SortKey,
    pub sort_direction: SortDirection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    CreateFolder,
    Rename,
    Copy,
    Move,
    Trash,
    Delete,
    RestoreFromTrash,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    CreateFolder { path: PathBuf },
    Rename { from: PathBuf, to: PathBuf },
    Copy { from: PathBuf, to: PathBuf },
    Move { from: PathBuf, to: PathBuf },
    Trash { paths: Vec<PathBuf> },
    Delete { paths: Vec<PathBuf> },
    RestoreFromTrash { from: PathBuf, to: PathBuf },
}

impl Operation {
    pub fn kind(&self) -> OperationKind {
        match self {
            Self::CreateFolder { .. } => OperationKind::CreateFolder,
            Self::Rename { .. } => OperationKind::Rename,
            Self::Copy { .. } => OperationKind::Copy,
            Self::Move { .. } => OperationKind::Move,
            Self::Trash { .. } => OperationKind::Trash,
            Self::Delete { .. } => OperationKind::Delete,
            Self::RestoreFromTrash { .. } => OperationKind::RestoreFromTrash,
        }
    }

    pub fn is_undoable(&self) -> bool {
        !matches!(self, Self::Delete { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictResolution {
    #[default]
    Skip,
    Overwrite,
    Rename,
}

#[derive(Clone, Debug)]
pub struct ApplyOptions {
    pub resolution: ConflictResolution,
    pub cancel: CancelHandle,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            resolution: ConflictResolution::Skip,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationState {
    Queued,
    Running,
    Cancelled,
    Failed,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictReason {
    Exists,
    SameFile,
    DestinationInsideSource,
    CrossDevice,
    PermissionDenied,
    MissingSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub path: PathBuf,
    pub reason: ConflictReason,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub operation: Operation,
    pub steps: Vec<Operation>,
    pub conflicts: Vec<Conflict>,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub state: OperationState,
    pub done: u64,
    pub total: u64,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Created,
    Modified,
    Removed,
    Renamed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("path not found: {0}")]
    NotFound(PathBuf),
    #[error("already exists: {0}")]
    AlreadyExists(PathBuf),
    #[error("conflict at {path}: {reason:?}")]
    Conflict {
        path: PathBuf,
        reason: ConflictReason,
    },
    #[error("permission denied: {0}")]
    PermissionDenied(PathBuf),
    #[error("cross-device operation unsupported: {0}")]
    CrossDevice(PathBuf),
    #[error("cancelled")]
    Cancelled,
    #[error("invalid operation: {0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type CoreResult<T> = Result<T, CoreError>;
pub type ProgressSink = Arc<dyn Fn(Progress) + Send + Sync>;
pub type WatchSink = Arc<dyn Fn(Change) + Send + Sync>;

pub trait Backend: Send + Sync {
    fn list(&self, path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>>;
    fn plan(&self, operation: &Operation) -> CoreResult<Plan>;
    fn apply(&self, plan: &Plan, progress: ProgressSink) -> CoreResult<UndoToken>;
    fn apply_with_options(
        &self,
        plan: &Plan,
        progress: ProgressSink,
        options: ApplyOptions,
    ) -> CoreResult<UndoToken> {
        let _ = options;
        self.apply(plan, progress)
    }
    fn undo(&self, token: UndoToken) -> CoreResult<()>;
    fn watch(&self, path: &Path, sink: WatchSink) -> CoreResult<()>;
}
