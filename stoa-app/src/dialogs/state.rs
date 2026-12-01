use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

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
}

impl ConflictChoiceState {
    pub fn new(conflicts: Vec<Conflict>) -> Self {
        Self {
            conflicts,
            ..Self::default()
        }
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
        Some(decisions)
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.cursor = self.conflicts.len();
        self.error = None;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineRenameState {
    pub original: PathBuf,
    pub original_name: OsString,
    pub value: String,
    pub error: Option<String>,
    pub confirmed: bool,
    pub cancelled: bool,
    pub create: bool,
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
        }
    }
}

impl InlineRenameState {
    pub fn new(original: PathBuf) -> Self {
        let original_name = original.file_name().unwrap_or_default().to_os_string();
        let value = original_name.to_string_lossy().into_owned();
        Self {
            original,
            original_name,
            value,
            ..Self::default()
        }
    }

    pub fn new_create(parent: PathBuf) -> Self {
        let original_name = OsString::from("New folder");
        let value = original_name.to_string_lossy().into_owned();
        Self {
            original: parent.join(&original_name),
            original_name,
            value,
            create: true,
            ..Self::default()
        }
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

    pub fn commit(&mut self) -> Result<RenameCommit, String> {
        if self.cancelled || self.confirmed {
            return Err("Rename is already resolved".to_owned());
        }
        let name = match self.edited_name() {
            Some(name) => name.to_owned(),
            None => {
                self.error = Some("Enter a valid name".to_owned());
                return Err(self.error.clone().unwrap_or_default());
            }
        };
        if !self.create && self.original.file_name().is_none() {
            self.error = Some("Enter a valid name".to_owned());
            return Err(self.error.clone().unwrap_or_default());
        }
        let to = self.original.with_file_name(OsString::from(name));
        self.error = None;
        self.confirmed = true;
        if self.create {
            return Ok(RenameCommit::Create(to));
        }
        if self.is_changed() && to != self.original {
            Ok(RenameCommit::Replacement {
                from: self.original.clone(),
                to,
            })
        } else {
            Ok(RenameCommit::Unchanged(self.original.clone()))
        }
    }

    pub fn confirm(&mut self) -> Result<RenameCommit, String> {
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
                self.done = progress.done.min(self.total);
                self.path = progress.path;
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
        assert!(state.commit().is_err());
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
        assert!(whitespace.commit().is_err());

        let mut separated = InlineRenameState::new_create(PathBuf::from("/parent"));
        separated.set_value("a/b");
        assert!(separated.commit().is_err());
    }

    #[test]
    fn create_mode_cancel_resolves_without_an_operation() {
        let mut state = InlineRenameState::new_create(PathBuf::from("/parent"));
        state.set_value("Reports");
        state.cancel();
        assert!(state.commit().is_err());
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
            assert!(state.commit().is_err(), "{invalid:?} should be rejected");
            assert_eq!(state.error.as_deref(), Some("Enter a valid name"));
            assert!(!state.confirmed);

            state.set_value("good.txt");
            assert!(state.commit().is_ok());
        }
    }

    #[test]
    fn inline_rename_refuses_paths_without_a_file_name() {
        let mut root = InlineRenameState::new(PathBuf::from("/"));
        root.set_value("new");
        assert!(root.commit().is_err());

        let mut empty = InlineRenameState::default();
        empty.set_value("new");
        assert!(empty.commit().is_err());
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
        assert!(state.commit().is_ok());
        state.cancel();
        assert!(state.commit().is_err());
        assert!(state.target().is_none());
        state.fail("late failure");
        assert!(state.commit().is_err());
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
