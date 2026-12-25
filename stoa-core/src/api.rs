use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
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
    /// For a symlink, the kind of the entry it points at when it resolves.
    /// `None` for every other kind or when the link is broken.
    pub link_target: Option<EntryKind>,
    pub size: u64,
    pub modified: i64,
    pub created: i64,
    pub accessed: i64,
}

impl Entry {
    /// The kind to present in the UI: a symlink shows its target's kind and
    /// falls back to `Symlink` for a broken link.
    pub fn visual_kind(&self) -> EntryKind {
        self.link_target.unwrap_or(self.kind)
    }

    pub fn is_dir(&self) -> bool {
        self.visual_kind() == EntryKind::Directory
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    Created,
    Accessed,
    Kind,
}

impl SortKey {
    pub const ALL: [Self; 6] = [
        Self::Name,
        Self::Size,
        Self::Modified,
        Self::Created,
        Self::Accessed,
        Self::Kind,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Accessed => "accessed",
            Self::Kind => "kind",
        }
    }

    pub fn parse(value: &str) -> CoreResult<Self> {
        match value.trim() {
            "name" => Ok(Self::Name),
            "size" => Ok(Self::Size),
            "modified" => Ok(Self::Modified),
            "created" => Ok(Self::Created),
            "accessed" => Ok(Self::Accessed),
            "kind" => Ok(Self::Kind),
            other => Err(CoreError::Invalid(format!("unknown sort key: {other}"))),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "ascending",
            Self::Descending => "descending",
        }
    }

    pub fn parse(value: &str) -> CoreResult<Self> {
        match value.trim() {
            "ascending" => Ok(Self::Ascending),
            "descending" => Ok(Self::Descending),
            other => Err(CoreError::Invalid(format!(
                "unknown sort direction: {other}"
            ))),
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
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

    pub fn validate(&self) -> CoreResult<()> {
        match self {
            Self::CreateFolder { path } => validate_path(path),
            Self::Rename { from, to }
            | Self::Copy { from, to }
            | Self::Move { from, to }
            | Self::RestoreFromTrash { from, to } => {
                validate_path(from)?;
                validate_path(to)
            }
            Self::Trash { paths } | Self::Delete { paths } => {
                if paths.is_empty() {
                    return Err(CoreError::Invalid("operation has no paths".into()));
                }
                let mut seen = HashSet::with_capacity(paths.len());
                for path in paths {
                    validate_path(path)?;
                    if !seen.insert(path.as_path()) {
                        return Err(CoreError::Invalid("operation repeats a path".into()));
                    }
                }
                Ok(())
            }
        }
    }
}

fn validate_path(path: &Path) -> CoreResult<()> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::Invalid("operation path is empty".into()));
    }
    if path.as_os_str().as_bytes().contains(&0) {
        return Err(CoreError::Invalid("operation path contains NUL".into()));
    }
    if path.file_name().is_none() {
        return Err(CoreError::Invalid("operation path has no file name".into()));
    }
    Ok(())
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
    pub pause: CancelHandle,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            resolution: ConflictResolution::Skip,
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationState {
    Queued,
    Running,
    Paused,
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

impl CoreError {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::NotFound(path)
            | Self::AlreadyExists(path)
            | Self::PermissionDenied(path)
            | Self::CrossDevice(path)
            | Self::Conflict { path, .. } => Some(path),
            Self::Cancelled | Self::Invalid(_) | Self::Io(_) => None,
        }
    }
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
    ) -> CoreResult<UndoToken>;
    fn undo(&self, token: UndoToken) -> CoreResult<()>;
    fn watch(&self, path: &Path, sink: WatchSink) -> CoreResult<()>;
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct RecordingBackend {
        options: Mutex<Vec<ApplyOptions>>,
    }

    impl Backend for RecordingBackend {
        fn list(&self, _: &Path, _: &ListOptions) -> CoreResult<Vec<Entry>> {
            Ok(Vec::new())
        }

        fn plan(&self, operation: &Operation) -> CoreResult<Plan> {
            Ok(Plan {
                operation: operation.clone(),
                steps: vec![operation.clone()],
                conflicts: Vec::new(),
            })
        }

        fn apply(&self, _: &Plan, _: ProgressSink) -> CoreResult<UndoToken> {
            Ok(INVALID_UNDO_TOKEN)
        }

        fn apply_with_options(
            &self,
            _: &Plan,
            _: ProgressSink,
            options: ApplyOptions,
        ) -> CoreResult<UndoToken> {
            self.options.lock().unwrap().push(options);
            Ok(INVALID_UNDO_TOKEN)
        }

        fn undo(&self, _: UndoToken) -> CoreResult<()> {
            Ok(())
        }

        fn watch(&self, _: &Path, _: WatchSink) -> CoreResult<()> {
            Ok(())
        }
    }

    #[test]
    fn sort_parsing_is_strict_and_round_trips() {
        for key in SortKey::ALL {
            assert_eq!(SortKey::parse(key.as_str()).unwrap(), key);
        }
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            assert_eq!(SortDirection::parse(direction.as_str()).unwrap(), direction);
        }
        assert!(matches!(
            SortKey::parse("unknown"),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            SortDirection::parse("sideways"),
            Err(CoreError::Invalid(_))
        ));
        assert_eq!(SortDirection::Ascending.toggle(), SortDirection::Descending);
        assert_eq!(SortDirection::Descending.toggle(), SortDirection::Ascending);
    }

    #[test]
    fn operation_validation_rejects_malformed_paths() {
        let empty = PathBuf::new();
        let root = PathBuf::from("/");
        let nul = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0, b'b']));

        assert!(matches!(
            Operation::CreateFolder { path: empty }.validate(),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            Operation::Rename {
                from: PathBuf::from("/from"),
                to: root,
            }
            .validate(),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            Operation::Copy {
                from: nul,
                to: PathBuf::from("/to"),
            }
            .validate(),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            Operation::Delete { paths: Vec::new() }.validate(),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            Operation::Trash {
                paths: vec![PathBuf::from("/same"), PathBuf::from("/same")],
            }
            .validate(),
            Err(CoreError::Invalid(_))
        ));
    }

    #[test]
    fn operation_validation_preserves_exact_non_utf8_paths() {
        let path = PathBuf::from(OsString::from_vec(vec![b'/', b'r', b'a', 0xff, b'w']));
        let operation = Operation::Move {
            from: path.clone(),
            to: PathBuf::from("/moved"),
        };
        operation.validate().unwrap();
        assert_eq!(operation.kind(), OperationKind::Move);
        assert!(operation.is_undoable());
    }

    #[test]
    fn core_error_exposes_the_exact_path_without_parsing_display_text() {
        let path = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff, b'b']));
        let error = CoreError::NotFound(path.clone());
        assert_eq!(error.path(), Some(path.as_path()));
        assert!(error.to_string().contains('\u{FFFD}'));
        assert_eq!(CoreError::Cancelled.path(), None);
    }

    #[test]
    fn apply_with_options_is_dispatched_through_the_trait_object() {
        let backend = Arc::new(RecordingBackend::default());
        let trait_object: Arc<dyn Backend> = backend.clone();
        let cancel = Arc::new(AtomicBool::new(true));
        let options = ApplyOptions {
            resolution: ConflictResolution::Overwrite,
            cancel: cancel.clone(),
            pause: Arc::new(AtomicBool::new(false)),
        };
        let plan = Plan {
            operation: Operation::CreateFolder {
                path: PathBuf::from("/new"),
            },
            steps: Vec::new(),
            conflicts: Vec::new(),
        };
        let sink: ProgressSink = Arc::new(|_| {});
        trait_object
            .apply_with_options(&plan, sink, options)
            .unwrap();
        let seen = backend.options.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].resolution, ConflictResolution::Overwrite);
        assert!(seen[0].cancel.load(std::sync::atomic::Ordering::SeqCst));
    }
}
