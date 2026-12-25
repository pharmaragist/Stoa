//! Drag state, payloads and semantic events for file drag and drop.
//!
//! All paths stay exact (`PathBuf`) from the listing through to the emitted
//! operation request. No filesystem lookup happens here: whether a dragged
//! entry is a directory is supplied by the listing's `EntryKind`, and a drop
//! only produces a request that the host turns into a backend operation.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Context, EventEmitter, ExternalDragPayload, ExternalPaths, FileDragPaths, Modifiers};
use stoa_core::api::{Entry, Operation};

/// One exact path in a drag, with the directory flag the listing already knew.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DndItem {
    pub path: PathBuf,
    pub is_dir: bool,
}

impl DndItem {
    pub fn new(path: PathBuf, is_dir: bool) -> Self {
        Self { path, is_dir }
    }

    /// Uses the retained entry kind (including resolved symlink target); this
    /// never touches the filesystem.
    pub fn from_entry(entry: &Entry) -> Self {
        Self::new(entry.path.clone(), entry.is_dir())
    }
}

/// Value carried by an internal drag.
///
/// Backed by an `Arc` so attaching it to every visible row only clones a
/// pointer; the paths themselves are cloned once when the drag payload is
/// promoted to a platform drag or when a drop is submitted.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DndPayload {
    items: Arc<[DndItem]>,
}

impl DndPayload {
    /// Builds a payload, dropping repeated exact paths while keeping order.
    pub fn new(items: impl IntoIterator<Item = DndItem>) -> Self {
        let mut items = items.into_iter();
        let Some(first) = items.next() else {
            return Self::default();
        };
        // The common case is one prepared row; avoid a per-row `HashSet`.
        let Some(second) = items.next() else {
            return Self {
                items: Arc::from([first]),
            };
        };
        let mut unique = Vec::with_capacity(4);
        let mut seen = HashSet::new();
        for item in std::iter::once(first)
            .chain(std::iter::once(second))
            .chain(items)
        {
            if seen.insert(item.path.clone()) {
                unique.push(item);
            }
        }
        Self {
            items: Arc::from(unique),
        }
    }

    /// Builds a payload from entries without any fresh metadata call.
    pub fn from_entries<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Self {
        Self::new(entries.into_iter().map(DndItem::from_entry))
    }

    pub fn items(&self) -> &[DndItem] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Exact paths plus directory flags for the platform's native drag.
    pub fn file_drag_paths(&self) -> FileDragPaths {
        FileDragPaths::new(
            self.items
                .iter()
                .map(|item| (item.path.clone(), item.is_dir)),
        )
    }

    /// Payload returned to GPUI when an internal drag leaves the window.
    pub fn external_payload(&self) -> ExternalDragPayload {
        ExternalDragPayload::Files(self.file_drag_paths())
    }
}

/// Operation chosen at drop time from the pointer's modifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DndOperation {
    Copy,
    Move,
}

/// Wayland file-manager convention: Ctrl copies, an unmodified drag moves.
/// Other modifiers do not change the choice.
pub fn operation_for_modifiers(modifiers: Modifiers) -> DndOperation {
    if modifiers.control {
        DndOperation::Copy
    } else {
        DndOperation::Move
    }
}

/// The element a platform or internal drag is currently over.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DndHoverTarget {
    List,
    Directory(PathBuf),
}

/// Canonical request emitted by the drop target. The host turns each request
/// into `Operation::Copy` / `Operation::Move` and hands it to `OperationRunner`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DndEvent {
    Drop {
        paths: Vec<PathBuf>,
        operation: DndOperation,
        /// Exact directory to drop into, or `None` for the current folder.
        into: Option<PathBuf>,
    },
}

impl DndEvent {
    /// Builds backend operations without performing any IO.
    ///
    /// Drops onto the source path, paths without a file name and repeated
    /// destinations are no-ops and are omitted.
    pub fn operations(&self, fallback_dir: &Path) -> Vec<Operation> {
        let (paths, operation, into) = match self {
            Self::Drop {
                paths,
                operation,
                into,
            } => (paths, *operation, into),
        };
        let destination = into.as_deref().unwrap_or(fallback_dir);
        let mut seen = HashSet::new();
        let mut operations = Vec::new();
        for from in paths {
            let Some(name) = from.file_name() else {
                continue;
            };
            let to = destination.join(name);
            if to.as_path() == from.as_path() || !seen.insert(to.clone()) {
                continue;
            }
            operations.push(match operation {
                DndOperation::Copy => Operation::Copy {
                    from: from.clone(),
                    to,
                },
                DndOperation::Move => Operation::Move {
                    from: from.clone(),
                    to,
                },
            });
        }
        operations
    }
}

/// Single owner of the transient drag state. It never performs file IO.
#[derive(Default)]
pub struct DndController {
    hover: Option<DndHoverTarget>,
    pending_external: Vec<PathBuf>,
    internal_drag: bool,
}

impl DndController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hover(&self) -> Option<&DndHoverTarget> {
        self.hover.as_ref()
    }

    pub fn pending_external(&self) -> &[PathBuf] {
        &self.pending_external
    }

    pub fn is_drag_active(&self) -> bool {
        self.internal_drag || !self.pending_external.is_empty()
    }

    /// Called when an internal drag starts, so hover feedback can be limited
    /// to an actual drag gesture.
    pub fn begin_internal_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = !self.internal_drag;
        self.internal_drag = true;
        if changed {
            cx.notify();
        }
        changed
    }

    pub fn set_hover(&mut self, hover: Option<DndHoverTarget>, cx: &mut Context<Self>) -> bool {
        let changed = self.hover != hover;
        if changed {
            self.hover = hover;
            cx.notify();
        }
        changed
    }

    /// Exact paths offered by a platform drag, captured on drag move.
    pub fn set_external_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> bool {
        let changed = self.pending_external.as_slice() != paths;
        if changed {
            self.pending_external = paths.to_vec();
            cx.notify();
        }
        changed
    }

    /// Clears transient state without emitting a drop request.
    pub fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.clear_transient();
        if changed {
            cx.notify();
        }
        changed
    }

    pub fn drop_internal(
        &mut self,
        payload: &DndPayload,
        operation: DndOperation,
        into: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        let paths = payload
            .items()
            .iter()
            .map(|item| item.path.clone())
            .collect();
        self.submit(paths, operation, into, cx)
    }

    pub fn drop_external(
        &mut self,
        paths: &ExternalPaths,
        operation: DndOperation,
        into: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.submit(paths.paths().to_vec(), operation, into, cx)
    }

    fn submit(
        &mut self,
        paths: Vec<PathBuf>,
        operation: DndOperation,
        into: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        let cleared = self.clear_transient();
        let (changed, event) = self.submit_inner(paths, operation, into);
        if let Some(event) = event {
            cx.emit(event);
        }
        let changed = cleared || changed;
        if changed {
            cx.notify();
        }
        changed
    }

    fn submit_inner(
        &mut self,
        paths: Vec<PathBuf>,
        operation: DndOperation,
        into: Option<PathBuf>,
    ) -> (bool, Option<DndEvent>) {
        let mut seen = HashSet::new();
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| seen.insert(path.clone()))
            .collect();
        if paths.is_empty() {
            return (false, None);
        }
        (
            true,
            Some(DndEvent::Drop {
                paths,
                operation,
                into,
            }),
        )
    }

    fn clear_transient(&mut self) -> bool {
        let changed =
            self.hover.take().is_some() || !self.pending_external.is_empty() || self.internal_drag;
        self.pending_external.clear();
        self.internal_drag = false;
        changed
    }
}

impl EventEmitter<DndEvent> for DndController {}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    /// Non-UTF-8 test path; file names stay exact through the whole drag path.
    fn exact_path(name: &[u8]) -> PathBuf {
        PathBuf::from(OsString::from_vec(name.to_vec()))
    }

    #[test]
    fn payload_preserves_exact_paths_and_directory_flags() {
        let dir = exact_path(b"dir-\xff");
        let file = exact_path(b"file-\xfe.txt");
        let payload = DndPayload::new([
            DndItem::new(dir.clone(), true),
            DndItem::new(file.clone(), false),
        ]);
        assert_eq!(
            payload.file_drag_paths().entries(),
            &[(dir.clone(), true), (file.clone(), false)][..]
        );
        assert_eq!(
            payload.external_payload(),
            ExternalDragPayload::Files(payload.file_drag_paths())
        );
    }

    #[test]
    fn payload_uses_known_entry_kind_and_dedups_exact_paths() {
        let path = exact_path(b"same-\xff");
        let entries = [
            Entry {
                id: 1,
                name: OsString::from_vec(path.as_os_str().as_encoded_bytes().to_vec()),
                path: path.clone(),
                kind: EntryKind::Directory,
                link_target: None,
                size: 0,
                modified: 0,
                created: 0,
                accessed: 0,
            },
            Entry {
                id: 2,
                name: OsString::from_vec(path.as_os_str().as_encoded_bytes().to_vec()),
                path: path.clone(),
                kind: EntryKind::File,
                link_target: None,
                size: 1,
                modified: 0,
                created: 0,
                accessed: 0,
            },
        ];
        let payload = DndPayload::from_entries(&entries);
        assert_eq!(payload.items().len(), 1);
        assert_eq!(payload.items()[0].path, path);
        assert!(payload.items()[0].is_dir);
    }

    #[test]
    fn drop_operation_uses_control_only() {
        assert_eq!(
            operation_for_modifiers(Modifiers::default()),
            DndOperation::Move
        );
        assert_eq!(
            operation_for_modifiers(Modifiers {
                control: true,
                ..Default::default()
            }),
            DndOperation::Copy
        );
        assert_eq!(
            operation_for_modifiers(Modifiers {
                shift: true,
                ..Default::default()
            }),
            DndOperation::Move
        );
    }

    #[test]
    fn operations_skip_noops_and_repeated_destinations() {
        let destination = PathBuf::from("/tmp/dest");
        let source = PathBuf::from("/tmp/src-a");
        let event = DndEvent::Drop {
            paths: vec![
                destination.join("src-a"), // already at the destination
                PathBuf::from("/"),        // no file name
                source.clone(),
                source.clone(),
            ],
            operation: DndOperation::Copy,
            into: Some(destination.clone()),
        };
        assert_eq!(
            event.operations(Path::new("/tmp/ignored")),
            vec![Operation::Copy {
                from: source,
                to: destination.join("src-a"),
            }]
        );
    }

    #[test]
    fn operations_use_fallback_directory_for_list_drops() {
        let from = exact_path(b"name-\xff");
        let event = DndEvent::Drop {
            paths: vec![from.clone()],
            operation: DndOperation::Move,
            into: None,
        };
        assert_eq!(
            event.operations(Path::new("/tmp/current")),
            vec![Operation::Move {
                from,
                to: PathBuf::from("/tmp/current").join(exact_path(b"name-\xff")),
            }]
        );
    }

    #[test]
    fn empty_drop_and_cancel_are_noops() {
        let mut controller = DndController::new();
        assert!(!controller.clear_transient());
        let (changed, event) = controller.submit_inner(Vec::new(), DndOperation::Move, None);
        assert!(!changed);
        assert!(event.is_none());
        assert!(controller.hover().is_none());
        assert!(controller.pending_external().is_empty());

        controller.hover = Some(DndHoverTarget::List);
        controller.internal_drag = true;
        assert!(controller.clear_transient());
        assert!(!controller.is_drag_active());
        assert!(!controller.clear_transient());

        let path = exact_path(b"file\xff");
        let (changed, event) =
            controller.submit_inner(vec![path.clone()], DndOperation::Move, None);
        assert!(changed);
        assert_eq!(
            event,
            Some(DndEvent::Drop {
                paths: vec![path],
                operation: DndOperation::Move,
                into: None,
            })
        );
    }
}
