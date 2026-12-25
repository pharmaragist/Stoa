use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::SharedString;
use stoa_core::api::{
    Conflict, ConflictReason, ConflictResolution, CoreError, Operation, OperationState, Progress,
};

fn is_valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('\0')
        && !name.chars().any(std::path::is_separator)
}

fn numbered_name(base: &str, index: usize) -> OsString {
    match base.rfind('.') {
        Some(position) if position > 0 => OsString::from(format!(
            "{} ({}){}",
            &base[..position],
            index,
            &base[position..]
        )),
        _ => OsString::from(format!("{} ({})", base, index)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictAction {
    #[default]
    Skip,
    Overwrite,
    Rename,
}

impl ConflictAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skip => "Skip",
            Self::Overwrite => "Overwrite",
            Self::Rename => "Rename",
        }
    }

    pub fn resolution(self) -> ConflictResolution {
        match self {
            Self::Skip => ConflictResolution::Skip,
            Self::Overwrite => ConflictResolution::Overwrite,
            Self::Rename => ConflictResolution::Rename,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictDecision {
    pub path: PathBuf,
    pub action: ConflictAction,
    pub rename_to: Option<OsString>,
    pub apply_to_all: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConflictChoiceState {
    pub conflicts: Vec<Conflict>,
    pub cursor: usize,
    pub action: ConflictAction,
    pub rename_to: String,
    pub apply_to_all: bool,
    pub error: Option<String>,
    pub cancelled: bool,
    pub current_path: Option<SharedString>,
    pub position_label: Option<SharedString>,
}

impl ConflictChoiceState {
    pub fn new(conflicts: Vec<Conflict>) -> Self {
        let mut state = Self {
            conflicts,
            ..Self::default()
        };
        state.refresh_display();
        state
    }

    fn refresh_display(&mut self) {
        self.current_path = self
            .current()
            .map(|conflict| SharedString::from(conflict.path.to_string_lossy().into_owned()));
        self.position_label = (self.has_next() && self.conflicts.len() > 1).then(|| {
            SharedString::from(format!(
                "Conflict {} of {}",
                self.cursor + 1,
                self.conflicts.len()
            ))
        });
    }

    pub fn current(&self) -> Option<&Conflict> {
        self.conflicts.get(self.cursor)
    }

    pub fn has_next(&self) -> bool {
        self.cursor < self.conflicts.len()
    }

    pub fn set_action(&mut self, action: ConflictAction) {
        self.action = action;
        self.error = None;
    }

    pub fn set_rename_to(&mut self, name: impl Into<String>) {
        self.rename_to = name.into();
        self.error = None;
    }

    pub fn set_apply_to_all(&mut self, apply_to_all: bool) {
        self.apply_to_all = apply_to_all;
    }

    pub fn confirm(&mut self) -> Option<Vec<ConflictDecision>> {
        if self.cancelled || !self.has_next() {
            return None;
        }
        let typed = self.rename_to.trim();
        if self.action == ConflictAction::Rename && !typed.is_empty() && !is_valid_name(typed) {
            self.error = Some("Enter a valid name".to_owned());
            return None;
        }
        if self.action == ConflictAction::Rename && typed.is_empty() && !self.apply_to_all {
            self.error = Some("Enter a new name".to_owned());
            return None;
        }
        let count = if self.apply_to_all {
            self.conflicts.len() - self.cursor
        } else {
            1
        };
        let end = self.cursor + count;
        let renames = (self.action == ConflictAction::Rename)
            .then(|| self.rename_targets(&self.conflicts[self.cursor..end]));
        let decisions = self.conflicts[self.cursor..end]
            .iter()
            .enumerate()
            .map(|(index, conflict)| {
                let (action, rename_to) = match renames.as_ref() {
                    Some(names) => match names[index].clone() {
                        Some(name) => (self.action, Some(name)),
                        None => (ConflictAction::Skip, None),
                    },
                    None => (self.action, None),
                };
                ConflictDecision {
                    path: conflict.path.clone(),
                    action,
                    rename_to,
                    apply_to_all: self.apply_to_all,
                }
            })
            .collect();
        self.cursor = end;
        self.error = None;
        self.refresh_display();
        Some(decisions)
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.cursor = self.conflicts.len();
        self.error = None;
        self.refresh_display();
    }

    fn rename_targets(&self, conflicts: &[Conflict]) -> Vec<Option<OsString>> {
        let typed = self.rename_to.trim();
        if self.apply_to_all && typed.is_empty() {
            return conflicts
                .iter()
                .map(|conflict| Self::copy_name(&conflict.path))
                .collect();
        }
        if !self.apply_to_all {
            return conflicts
                .first()
                .map(|conflict| conflict.path.file_name().map(|_| OsString::from(typed)))
                .into_iter()
                .collect();
        }
        let mut taken: HashSet<PathBuf> = self
            .conflicts
            .iter()
            .map(|conflict| conflict.path.clone())
            .collect();
        conflicts
            .iter()
            .map(|conflict| {
                conflict.path.file_name()?;
                let parent = conflict.path.parent().unwrap_or_else(|| Path::new(""));
                let mut name = OsString::from(typed);
                let mut candidate = parent.join(&name);
                let mut suffix = 2;
                while !taken.insert(candidate.clone()) {
                    name = numbered_name(typed, suffix);
                    candidate = parent.join(&name);
                    suffix += 1;
                }
                Some(name)
            })
            .collect()
    }

    fn copy_name(path: &Path) -> Option<OsString> {
        let mut name = path.file_name()?.to_os_string();
        name.push(" (copy)");
        Some(name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteRequest {
    Trash(Operation),
    Confirm(Operation),
}

pub fn delete_request(paths: Vec<PathBuf>, permanent: bool) -> DeleteRequest {
    if permanent {
        DeleteRequest::Confirm(Operation::Delete { paths })
    } else {
        DeleteRequest::Trash(Operation::Trash { paths })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeleteConfirmation {
    pub paths: Vec<PathBuf>,
    pub permanent: bool,
    pub confirmed: bool,
    pub cancelled: bool,
}

impl DeleteConfirmation {
    pub fn new(paths: Vec<PathBuf>, permanent: bool) -> Self {
        Self {
            paths,
            permanent,
            ..Self::default()
        }
    }

    pub fn confirm(&mut self) -> Option<Operation> {
        if self.cancelled || self.confirmed || !self.permanent || self.paths.is_empty() {
            return None;
        }
        self.confirmed = true;
        Some(Operation::Delete {
            paths: self.paths.clone(),
        })
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameCommit {
    Unchanged(PathBuf),
    Replacement { from: PathBuf, to: PathBuf },
    Create(PathBuf),
}

impl RenameCommit {
    pub fn target(&self) -> &Path {
        match self {
            Self::Unchanged(path) | Self::Create(path) => path,
            Self::Replacement { to, .. } => to,
        }
    }

    pub fn source(&self) -> &Path {
        match self {
            Self::Unchanged(path) | Self::Create(path) => path,
            Self::Replacement { from, .. } => from,
        }
    }

    pub fn is_replacement(&self) -> bool {
        matches!(self, Self::Replacement { .. })
    }

    pub fn operation(&self) -> Option<Operation> {
        match self {
            Self::Unchanged(_) => None,
            Self::Create(path) => Some(Operation::CreateFolder { path: path.clone() }),
            Self::Replacement { from, to } => Some(Operation::Rename {
                from: from.clone(),
                to: to.clone(),
            }),
        }
    }
}

impl AsRef<Path> for RenameCommit {
    fn as_ref(&self) -> &Path {
        self.target()
    }
}

impl PartialEq<PathBuf> for RenameCommit {
    fn eq(&self, other: &PathBuf) -> bool {
        self.target() == other.as_path()
    }
}

/// Split a display name into its editable base and its extension suffix
/// (including the leading dot). Hidden files and trailing dots have no
/// extension, matching the usual file-manager convention.
pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(position) if position > 0 && position + 1 < name.len() => {
            (&name[..position], &name[position..])
        }
        _ => (name, ""),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineRenameState {
    pub original: PathBuf,
    pub original_name: OsString,
    pub value: String,
    pub error: Option<String>,
    pub confirmed: bool,
    pub cancelled: bool,
    pub create: bool,
    /// When true the initial input selection excludes the extension suffix,
    /// so typing a new base name keeps the extension unless the user
    /// explicitly edits it.
    pub preserve_extension: bool,
}

impl Default for InlineRenameState {
    fn default() -> Self {
        Self {
            original: PathBuf::new(),
            original_name: OsString::new(),
            value: String::new(),
            error: None,
            confirmed: false,
            cancelled: false,
            create: false,
            preserve_extension: false,
        }
    }
}

impl InlineRenameState {
    pub fn new(original: PathBuf) -> Self {
        Self::new_for_entry(original, false)
    }

    pub fn new_for_entry(original: PathBuf, is_dir: bool) -> Self {
        let original_name = original.file_name().unwrap_or_default().to_os_string();
        let value = original_name.to_string_lossy().into_owned();
        Self {
            original,
            original_name,
            value,
            preserve_extension: !is_dir,
            ..Self::default()
        }
    }

    pub fn new_create(parent: PathBuf) -> Self {
        Self::new_create_named(parent, OsString::from("New folder"))
    }

    pub fn new_create_named(parent: PathBuf, original_name: OsString) -> Self {
        let value = original_name.to_string_lossy().into_owned();
        Self {
            original: parent.join(&original_name),
            original_name,
            value,
            create: true,
            ..Self::default()
        }
    }

    /// Byte range selected when the rename dialog opens. `None` keeps the
    /// input's default caret/selection behavior (folders and new-folder names
    /// are edited as a whole).
    pub fn initial_selection(&self) -> Option<std::ops::Range<usize>> {
        if self.create || !self.preserve_extension {
            return None;
        }
        let (stem, extension) = split_extension(&self.value);
        (!extension.is_empty()).then(|| 0..stem.len())
    }

    pub fn original_name(&self) -> &OsStr {
        self.original_name.as_os_str()
    }

    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.error = None;
    }

    pub fn is_changed(&self) -> bool {
        self.value.as_str() != &*self.original_name.to_string_lossy()
    }

    fn edited_name(&self) -> Option<&str> {
        let name = self.value.trim();
        is_valid_name(name).then_some(name)
    }

    pub fn target(&self) -> Option<PathBuf> {
        if self.cancelled {
            return None;
        }
        let name = self.edited_name()?;
        if self.create {
            return Some(self.original.with_file_name(OsString::from(name)));
        }
        self.original.file_name()?;
        if !self.is_changed() {
            return Some(self.original.clone());
        }
        Some(self.original.with_file_name(OsString::from(name)))
    }

    pub fn commit(&mut self) -> Option<RenameCommit> {
        if self.cancelled || self.confirmed {
            return None;
        }
        let Some(name) = self.edited_name().map(str::to_owned) else {
            self.error = Some("Enter a valid name".to_owned());
            return None;
        };
        if !self.create && self.original.file_name().is_none() {
            self.error = Some("Enter a valid name".to_owned());
            return None;
        }
        let to = self.original.with_file_name(OsString::from(name));
        self.error = None;
        self.confirmed = true;
        if self.create {
            return Some(RenameCommit::Create(to));
        }
        if self.is_changed() && to != self.original {
            Some(RenameCommit::Replacement {
                from: self.original.clone(),
                to,
            })
        } else {
            Some(RenameCommit::Unchanged(self.original.clone()))
        }
    }

    pub fn confirm(&mut self) -> Option<RenameCommit> {
        self.commit()
    }

    pub fn fail(&mut self, reason: impl Into<String>) {
        self.error = Some(reason.into());
        self.confirmed = false;
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.confirmed = false;
        self.error = None;
    }
}

/// Upper bound on preview rows kept by the batch dialog so a 100k-entry
/// selection cannot build an unbounded element tree.
pub const BATCH_RENAME_PREVIEW_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
struct BatchRenameItem {
    original: PathBuf,
    original_name: OsString,
    stem: OsString,
    /// Extension suffix including the leading dot, or empty when the name has
    /// no extension or is a folder.
    extension: OsString,
}

impl BatchRenameItem {
    fn new(original: PathBuf, is_dir: bool) -> Option<Self> {
        let original_name = original.file_name()?.to_os_string();
        if is_dir {
            return Some(Self {
                original,
                stem: original_name.clone(),
                original_name,
                extension: OsString::new(),
            });
        }
        let path = Path::new(&original_name);
        let split = match (path.file_stem(), path.extension()) {
            (Some(stem), Some(extension)) if !extension.is_empty() => {
                let mut suffix = OsString::from(".");
                suffix.push(extension);
                Some((stem.to_os_string(), suffix))
            }
            _ => None,
        };
        Some(match split {
            Some((stem, extension)) => Self {
                original,
                original_name,
                stem,
                extension,
            },
            None => Self {
                stem: original_name.clone(),
                original_name,
                original,
                extension: OsString::new(),
            },
        })
    }

    fn target_name(&self, pattern: &str, index: usize) -> Option<(OsString, bool)> {
        if pattern == "{name}" {
            return Some((self.original_name.clone(), true));
        }
        let stem = self.stem.to_string_lossy();
        let base = render_pattern(pattern, &stem, index + 1);
        if !is_valid_name(&base) {
            return None;
        }
        let mut name = OsString::from(base);
        name.push(&self.extension);
        let changed = name != self.original_name;
        Some((name, !changed))
    }
}

fn render_pattern(pattern: &str, name: &str, index: usize) -> String {
    let mut output = String::with_capacity(pattern.len() + name.len());
    let mut rest = pattern;
    while let Some(position) = rest.find('{') {
        output.push_str(&rest[..position]);
        let after = &rest[position..];
        if let Some(stripped) = after.strip_prefix("{name}") {
            output.push_str(name);
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix("{n}") {
            output.push_str(&index.to_string());
            rest = stripped;
        } else {
            output.push('{');
            rest = &after[1..];
        }
    }
    output.push_str(rest);
    output
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchRenamePreviewRow {
    pub from: SharedString,
    pub to: SharedString,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchRenameCommit {
    Unchanged,
    Replacements(Vec<(PathBuf, PathBuf)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchRenameState {
    items: Vec<BatchRenameItem>,
    pub pattern: String,
    /// Precomputed preview rows for the current pattern. Render only clones
    /// this shared snapshot and never formats names itself.
    pub preview: Rc<Vec<BatchRenamePreviewRow>>,
    pub more_label: Option<SharedString>,
    pub error: Option<String>,
    pub confirmed: bool,
    pub cancelled: bool,
}

impl BatchRenameState {
    pub fn new(items: Vec<(PathBuf, bool)>) -> Self {
        let items: Vec<BatchRenameItem> = items
            .into_iter()
            .filter_map(|(path, is_dir)| BatchRenameItem::new(path, is_dir))
            .collect();
        let mut state = Self {
            items,
            pattern: "{name}".to_owned(),
            preview: Rc::new(Vec::new()),
            more_label: None,
            error: None,
            confirmed: false,
            cancelled: false,
        };
        state.refresh_preview();
        state
    }

    pub fn set_pattern(&mut self, pattern: impl Into<String>) {
        let pattern = pattern.into();
        if self.pattern == pattern {
            return;
        }
        self.pattern = pattern;
        self.error = None;
        self.confirmed = false;
        self.refresh_preview();
    }

    fn refresh_preview(&mut self) {
        let trimmed = self.pattern.trim();
        let mut rows = Vec::new();
        let mut error = None;
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let sources: HashSet<PathBuf> = self
            .items
            .iter()
            .map(|item| item.original.clone())
            .collect();
        let total = self.items.len();
        for (index, item) in self.items.iter().enumerate() {
            let Some((name, _unchanged)) = item.target_name(trimmed, index) else {
                error = Some("Enter a valid name pattern".to_owned());
                break;
            };
            let target = item.original.with_file_name(&name);
            if !seen.insert(target.clone()) {
                error = Some("Names must be unique — add {n} to the pattern".to_owned());
                break;
            }
            if target != item.original && sources.contains(&target) {
                error = Some("A new name conflicts with another selected item".to_owned());
                break;
            }
            let changed = target != item.original;
            if rows.len() < BATCH_RENAME_PREVIEW_LIMIT {
                rows.push(BatchRenamePreviewRow {
                    from: SharedString::from(item.original_name.to_string_lossy().into_owned()),
                    to: SharedString::from(name.to_string_lossy().into_owned()),
                    changed,
                });
            }
            targets.push((item.original.clone(), target, changed));
        }
        if error.is_none() {
            let hidden = total.saturating_sub(rows.len());
            self.more_label = (hidden > 0)
                .then(|| SharedString::from(format!("and {hidden} more selected item(s)")));
            self.preview = Rc::new(rows);
            self.error = None;
        } else {
            self.preview = Rc::new(Vec::new());
            self.more_label = None;
            self.error = error;
        }
    }

    fn replacements(&self) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        let trimmed = self.pattern.trim();
        let mut operations = Vec::new();
        let mut seen = HashSet::new();
        let sources: HashSet<PathBuf> = self
            .items
            .iter()
            .map(|item| item.original.clone())
            .collect();
        for (index, item) in self.items.iter().enumerate() {
            let Some((name, _)) = item.target_name(trimmed, index) else {
                return Err("Enter a valid name pattern".to_owned());
            };
            let target = item.original.with_file_name(&name);
            if !seen.insert(target.clone()) {
                return Err("Names must be unique — add {n} to the pattern".to_owned());
            }
            if target != item.original && sources.contains(&target) {
                return Err("A new name conflicts with another selected item".to_owned());
            }
            if target != item.original {
                operations.push((item.original.clone(), target));
            }
        }
        Ok(operations)
    }

    pub fn commit(&mut self) -> Option<BatchRenameCommit> {
        if self.cancelled || self.confirmed {
            return None;
        }
        match self.replacements() {
            Ok(operations) if operations.is_empty() => {
                self.error = None;
                self.confirmed = true;
                Some(BatchRenameCommit::Unchanged)
            }
            Ok(operations) => {
                self.error = None;
                self.confirmed = true;
                Some(BatchRenameCommit::Replacements(operations))
            }
            Err(message) => {
                self.error = Some(message.clone());
                None
            }
        }
    }

    pub fn fail(&mut self, reason: impl Into<String>) {
        self.error = Some(reason.into());
        self.confirmed = false;
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.confirmed = false;
        self.error = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationFailure {
    pub operation: String,
    pub path: Option<PathBuf>,
    pub reason: String,
}

impl OperationFailure {
    pub fn new(
        operation: impl Into<String>,
        path: Option<PathBuf>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            operation: operation.into(),
            path,
            reason: reason.into(),
        }
    }

    pub fn from_core(operation: &Operation, error: &CoreError) -> Self {
        Self::new(
            operation_label(operation),
            operation_path(operation),
            error.to_string(),
        )
    }

    pub fn from_conflict(operation: &Operation, reason: &ConflictReason, path: &Path) -> Self {
        Self::new(
            operation_label(operation),
            Some(path.to_path_buf()),
            format!("conflict: {reason:?}"),
        )
    }
}

impl fmt::Display for OperationFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(
                formatter,
                "{} failed at {}: {}",
                self.operation,
                path.to_string_lossy(),
                self.reason
            ),
            None => write!(formatter, "{} failed: {}", self.operation, self.reason),
        }
    }
}

pub fn operation_label(operation: &Operation) -> String {
    match operation {
        Operation::CreateFolder { .. } => "Create folder".to_owned(),
        Operation::Rename { .. } => "Rename".to_owned(),
        Operation::Copy { .. } => "Copy".to_owned(),
        Operation::Move { .. } => "Move".to_owned(),
        Operation::Trash { .. } => "Move to trash".to_owned(),
        Operation::Delete { .. } => "Delete permanently".to_owned(),
        Operation::RestoreFromTrash { .. } => "Restore from trash".to_owned(),
    }
}

pub fn operation_path(operation: &Operation) -> Option<PathBuf> {
    match operation {
        Operation::CreateFolder { path }
        | Operation::Rename { to: path, .. }
        | Operation::Copy { to: path, .. }
        | Operation::Move { to: path, .. }
        | Operation::RestoreFromTrash { to: path, .. } => Some(path.clone()),
        Operation::Trash { paths } | Operation::Delete { paths } => paths.first().cloned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressState {
    pub state: OperationState,
    pub done: u64,
    pub total: u64,
    pub path: Option<PathBuf>,
    pub failure: Option<OperationFailure>,
}

impl Default for ProgressState {
    fn default() -> Self {
        Self {
            state: OperationState::Queued,
            done: 0,
            total: 0,
            path: None,
            failure: None,
        }
    }
}

impl ProgressState {
    pub fn new(total: u64) -> Self {
        Self {
            state: OperationState::Queued,
            total: total.max(1),
            ..Self::default()
        }
    }

    pub fn update(&mut self, progress: Progress) -> bool {
        if self.is_terminal() {
            return false;
        }
        let previous = self.clone();
        match progress.state {
            OperationState::Queued => {}
            OperationState::Running => {
                self.state = OperationState::Running;
                if progress.total > 0 {
                    self.total = progress.total;
                }
                self.done = progress.done.min(self.total);
                self.path = progress.path;
            }
            OperationState::Paused => {
                self.state = OperationState::Paused;
                if progress.total > 0 {
                    self.total = progress.total;
                }
                self.done = progress.done.min(self.total);
                if progress.path.is_some() {
                    self.path = progress.path;
                }
            }
            OperationState::Cancelled => {
                self.state = OperationState::Cancelled;
                self.done = progress.done.min(self.total);
            }
            OperationState::Failed => {
                self.state = OperationState::Failed;
                self.failure.get_or_insert_with(|| {
                    OperationFailure::new("Operation", progress.path, "failed")
                });
            }
            OperationState::Done => {
                self.state = OperationState::Done;
                self.done = self.total;
                self.path = progress.path;
            }
        }
        *self != previous
    }

    pub fn set_paused(&mut self, paused: bool) -> bool {
        if self.is_terminal() {
            return false;
        }
        let target = if paused {
            OperationState::Paused
        } else {
            OperationState::Running
        };
        if self.state == target {
            return false;
        }
        self.state = target;
        true
    }

    pub fn is_paused(&self) -> bool {
        self.state == OperationState::Paused
    }

    pub fn cancel(&mut self) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.state = OperationState::Cancelled;
        true
    }

    pub fn fail(&mut self, failure: OperationFailure) {
        if self.is_terminal() {
            return;
        }
        self.state = OperationState::Failed;
        self.failure = Some(failure);
    }

    pub fn finish(&mut self) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.state = OperationState::Done;
        self.done = self.total;
        true
    }

    pub fn percent(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.done as f32 / self.total as f32) * 100.0
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self.state,
            OperationState::Done | OperationState::Cancelled | OperationState::Failed
        )
    }

    pub fn state_label(&self) -> &'static str {
        match self.state {
            OperationState::Queued => "Queued",
            OperationState::Running => "Running",
            OperationState::Paused => "Paused",
            OperationState::Cancelled => "Cancelled",
            OperationState::Failed => "Failed",
            OperationState::Done => "Done",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    #[test]
    fn extension_split_preserves_stem_for_common_names() {
        assert_eq!(split_extension("report.pdf"), ("report", ".pdf"));
        assert_eq!(split_extension("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_extension(".gitignore"), (".gitignore", ""));
        assert_eq!(split_extension("Makefile"), ("Makefile", ""));
        assert_eq!(split_extension("trailing."), ("trailing.", ""));
    }

    #[test]
    fn rename_state_selects_stem_and_preserves_extension_on_commit() {
        let mut state = InlineRenameState::new_for_entry(PathBuf::from("/tmp/photo.jpg"), false);
        assert_eq!(state.initial_selection(), Some(0..5));
        state.set_value("holiday.jpg");
        let commit = state.commit().expect("rename");
        assert_eq!(commit.target(), Path::new("/tmp/holiday.jpg"));
        assert_eq!(
            commit.operation(),
            Some(Operation::Rename {
                from: PathBuf::from("/tmp/photo.jpg"),
                to: PathBuf::from("/tmp/holiday.jpg"),
            })
        );
    }

    #[test]
    fn rename_state_for_directory_keeps_full_name_selection() {
        let state = InlineRenameState::new_for_entry(PathBuf::from("/tmp/Projects"), true);
        assert_eq!(state.initial_selection(), None);
    }

    #[test]
    fn batch_rename_preserves_extensions_and_numbers_results() {
        let mut state = BatchRenameState::new(vec![
            (PathBuf::from("/tmp/a.png"), false),
            (PathBuf::from("/tmp/b.png"), false),
            (PathBuf::from("/tmp/dir"), true),
        ]);
        state.set_pattern("{name}-{n}");
        let commit = state.commit().expect("commit");
        assert_eq!(
            commit,
            BatchRenameCommit::Replacements(vec![
                (PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/a-1.png")),
                (PathBuf::from("/tmp/b.png"), PathBuf::from("/tmp/b-2.png")),
                (PathBuf::from("/tmp/dir"), PathBuf::from("/tmp/dir-3")),
            ])
        );
    }

    #[test]
    fn batch_rename_rejects_duplicate_targets() {
        let mut state = BatchRenameState::new(vec![
            (PathBuf::from("/tmp/a.txt"), false),
            (PathBuf::from("/tmp/b.txt"), false),
        ]);
        state.set_pattern("same");
        assert!(state.commit().is_none());
        assert_eq!(
            state.error.as_deref(),
            Some("Names must be unique — add {n} to the pattern")
        );
    }

    #[test]
    fn batch_rename_rejects_targets_of_other_selected_items() {
        let mut state = BatchRenameState::new(vec![
            (PathBuf::from("/tmp/a.txt"), false),
            (PathBuf::from("/tmp/b.txt"), false),
        ]);
        state.set_pattern("b");
        assert!(state.commit().is_none());
        assert_eq!(
            state.error.as_deref(),
            Some("A new name conflicts with another selected item")
        );
    }

    #[test]
    fn batch_rename_keeps_dotfiles_whole() {
        let mut state = BatchRenameState::new(vec![(PathBuf::from("/tmp/.env"), false)]);
        state.set_pattern("{name}.local");
        let commit = state.commit().expect("commit");
        assert_eq!(
            commit,
            BatchRenameCommit::Replacements(vec![(
                PathBuf::from("/tmp/.env"),
                PathBuf::from("/tmp/.env.local")
            )])
        );
    }

    fn non_utf8_path() -> PathBuf {
        PathBuf::from(OsString::from_vec(b"a\xffb".to_vec()))
    }

    fn conflict(path: &str) -> Conflict {
        Conflict {
            path: PathBuf::from(path),
            reason: ConflictReason::Exists,
        }
    }

    #[test]
    fn unchanged_inline_rename_keeps_exact_name() {
        let original = non_utf8_path();
        let mut state = InlineRenameState::new(original.clone());
        assert_eq!(state.value, "a\u{FFFD}b");
        let commit = state.commit().expect("unchanged commit");
        assert!(!commit.is_replacement());
        assert_eq!(commit.target(), original.as_path());
        assert_eq!(commit.operation(), None);
    }

    #[test]
    fn typed_inline_rename_is_an_explicit_replacement() {
        let original = non_utf8_path();
        let mut state = InlineRenameState::new(original.clone());
        state.set_value("typed");
        let commit = state.commit().expect("typed commit");
        assert!(commit.is_replacement());
        assert_eq!(commit.target(), Path::new("typed"));
        assert_eq!(
            commit.operation(),
            Some(Operation::Rename {
                from: original,
                to: PathBuf::from("typed"),
            })
        );
    }

    #[test]
    fn cancelled_inline_rename_keeps_exact_name() {
        let original = non_utf8_path();
        let mut state = InlineRenameState::new(original.clone());
        state.set_value("typed");
        state.cancel();
        let expected_name = OsString::from_vec(b"a\xffb".to_vec());
        assert_eq!(state.original_name(), expected_name.as_os_str());
        assert_eq!(state.original, original);
        assert!(state.commit().is_none());
    }

    #[test]
    fn conflict_copy_rename_keeps_exact_name() {
        let path = non_utf8_path();
        let mut state = ConflictChoiceState::new(vec![Conflict {
            path,
            reason: ConflictReason::Exists,
        }]);
        state.set_action(ConflictAction::Rename);
        state.set_apply_to_all(true);
        let decisions = state.confirm().expect("rename decisions");
        let mut expected = OsString::from_vec(b"a\xffb".to_vec());
        expected.push(" (copy)");
        assert_eq!(
            decisions[0].rename_to.as_deref(),
            Some(expected.as_os_str())
        );
    }

    #[test]
    fn create_mode_starts_with_placeholder_and_commits_one_create() {
        let parent = PathBuf::from("/parent");
        let mut state = InlineRenameState::new_create(parent);
        assert_eq!(state.value, "New folder");
        assert!(!state.is_changed());
        let commit = state.commit().expect("unchanged create commit");
        assert_eq!(commit.target(), Path::new("/parent/New folder"));
        assert_eq!(
            commit.operation(),
            Some(Operation::CreateFolder {
                path: PathBuf::from("/parent/New folder"),
            })
        );
    }

    #[test]
    fn create_mode_uses_typed_name_and_rejects_invalid_names() {
        let mut state = InlineRenameState::new_create(PathBuf::from("/parent"));
        state.set_value("Reports");
        let commit = state.commit().expect("typed create commit");
        assert_eq!(
            commit.operation(),
            Some(Operation::CreateFolder {
                path: PathBuf::from("/parent/Reports"),
            })
        );
        assert!(!commit.is_replacement());

        let mut whitespace = InlineRenameState::new_create(PathBuf::from("/parent"));
        whitespace.set_value("   ");
        assert!(whitespace.commit().is_none());

        let mut separated = InlineRenameState::new_create(PathBuf::from("/parent"));
        separated.set_value("a/b");
        assert!(separated.commit().is_none());
    }

    #[test]
    fn template_create_prefills_the_template_name() {
        let mut state = InlineRenameState::new_create_named(
            PathBuf::from("/parent"),
            OsString::from("Letter.odt"),
        );
        assert_eq!(state.value, "Letter.odt");
        assert_eq!(state.original, PathBuf::from("/parent/Letter.odt"));
        assert!(state.create);
        let commit = state.commit().expect("template create commit");
        assert_eq!(commit.target(), Path::new("/parent/Letter.odt"));
    }

    #[test]
    fn create_mode_cancel_resolves_without_an_operation() {
        let mut state = InlineRenameState::new_create(PathBuf::from("/parent"));
        state.set_value("Reports");
        state.cancel();
        assert!(state.commit().is_none());
    }

    #[test]
    fn failed_validation_can_be_retried() {
        let mut state = InlineRenameState::new_create(PathBuf::from("/parent"));
        let first = state.commit().expect("first commit");
        assert!(first.operation().is_some());
        state.fail("conflict");
        state.set_value("Reports");
        let retry = state.commit().expect("retry commit");
        assert_eq!(retry.target(), Path::new("/parent/Reports"));
    }

    #[test]
    fn inline_rename_rejects_special_and_separator_names() {
        let original = PathBuf::from("/parent/file.txt");
        for invalid in ["", "   ", ".", "..", "a/b", "a\0b"] {
            let mut state = InlineRenameState::new(original.clone());
            state.set_value(invalid);
            assert!(state.commit().is_none(), "{invalid:?} should be rejected");
            assert_eq!(state.error.as_deref(), Some("Enter a valid name"));
            assert!(!state.confirmed);

            state.set_value("good.txt");
            assert!(state.commit().is_some());
        }
    }

    #[test]
    fn inline_rename_refuses_paths_without_a_file_name() {
        let mut root = InlineRenameState::new(PathBuf::from("/"));
        root.set_value("new");
        assert!(root.commit().is_none());

        let mut empty = InlineRenameState::default();
        empty.set_value("new");
        assert!(empty.commit().is_none());
    }

    #[test]
    fn whitespace_padded_original_name_is_not_a_duplicate_replacement() {
        let original = PathBuf::from("/parent/file.txt");
        let mut state = InlineRenameState::new(original.clone());
        state.set_value("  file.txt  ");
        let commit = state.commit().expect("commit");
        assert!(matches!(&commit, RenameCommit::Unchanged(_)));
        assert_eq!(commit.target(), original.as_path());
    }

    #[test]
    fn cancel_after_commit_keeps_rename_resolved() {
        let mut state = InlineRenameState::new(PathBuf::from("/parent/file.txt"));
        state.set_value("next.txt");
        assert!(state.commit().is_some());
        state.cancel();
        assert!(state.commit().is_none());
        assert!(state.target().is_none());
        state.fail("late failure");
        assert!(state.commit().is_none());
    }

    #[test]
    fn conflict_state_rejects_invalid_typed_rename_names() {
        for invalid in ["..", "a/b", "a\0b"] {
            let mut state = ConflictChoiceState::new(vec![conflict("/dest/file.txt")]);
            state.set_action(ConflictAction::Rename);
            state.set_rename_to(invalid);
            assert!(state.confirm().is_none(), "{invalid:?} should be rejected");
            assert_eq!(state.error.as_deref(), Some("Enter a valid name"));
        }
    }

    #[test]
    fn conflict_state_apply_to_all_typed_rename_avoids_duplicate_paths() {
        let mut state = ConflictChoiceState::new(vec![
            conflict("/dest/a.txt"),
            conflict("/dest/b.txt"),
            conflict("/other/a.txt"),
        ]);
        state.set_action(ConflictAction::Rename);
        state.set_apply_to_all(true);
        state.set_rename_to("same.txt");
        let decisions = state.confirm().expect("rename decisions");
        let names: Vec<_> = decisions
            .iter()
            .map(|decision| decision.rename_to.clone().expect("name"))
            .collect();
        assert_eq!(
            names,
            vec![
                OsString::from("same.txt"),
                OsString::from("same (2).txt"),
                OsString::from("same.txt"),
            ]
        );
    }

    #[test]
    fn conflict_rename_skips_root_and_empty_paths_but_keeps_non_utf8_bytes() {
        let mut state = ConflictChoiceState::new(vec![
            conflict("/"),
            conflict(""),
            Conflict {
                path: non_utf8_path(),
                reason: ConflictReason::Exists,
            },
        ]);
        state.set_action(ConflictAction::Rename);
        state.set_apply_to_all(true);
        let decisions = state.confirm().expect("rename decisions");
        assert_eq!(decisions.len(), 3);
        for decision in &decisions[..2] {
            assert_eq!(decision.action, ConflictAction::Skip);
            assert_eq!(decision.rename_to, None);
        }
        let mut expected = OsString::from_vec(b"a\xffb".to_vec());
        expected.push(" (copy)");
        assert_eq!(decisions[2].action, ConflictAction::Rename);
        assert_eq!(
            decisions[2].rename_to.as_deref(),
            Some(expected.as_os_str())
        );
    }

    #[test]
    fn conflict_rename_with_typed_name_skips_paths_without_a_file_name() {
        let mut state = ConflictChoiceState::new(vec![conflict("/"), conflict("")]);
        state.set_action(ConflictAction::Rename);
        state.set_apply_to_all(true);
        state.set_rename_to("safe.txt");
        let decisions = state.confirm().expect("rename decisions");
        assert_eq!(decisions.len(), 2);
        assert!(decisions.iter().all(|decision| {
            decision.action == ConflictAction::Skip && decision.rename_to.is_none()
        }));

        let mut single = ConflictChoiceState::new(vec![conflict("/")]);
        single.set_action(ConflictAction::Rename);
        single.set_rename_to("safe.txt");
        let decisions = single.confirm().expect("rename decisions");
        assert_eq!(decisions[0].action, ConflictAction::Skip);
        assert_eq!(decisions[0].rename_to, None);
    }
}
