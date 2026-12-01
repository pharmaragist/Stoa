use std::fs::Metadata;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use crate::api::{Conflict, ConflictReason, CoreResult, Operation, Plan};
use crate::error::classify_io;

pub fn plan(operation: &Operation) -> CoreResult<Plan> {
    operation.validate()?;
    let mut conflicts = Vec::new();

    match operation {
        Operation::CreateFolder { path } => plan_create(path, &mut conflicts)?,
        Operation::Rename { from, to }
        | Operation::Copy { from, to }
        | Operation::Move { from, to }
        | Operation::RestoreFromTrash { from, to } => {
            plan_transfer(operation, from, to, &mut conflicts)?
        }
        Operation::Trash { paths } | Operation::Delete { paths } => {
            for path in paths {
                plan_removal(path, &mut conflicts)?;
            }
        }
    }

    Ok(Plan {
        operation: operation.clone(),
        steps: vec![operation.clone()],
        conflicts,
    })
}

fn plan_create(path: &Path, conflicts: &mut Vec<Conflict>) -> CoreResult<()> {
    if inspect(path, conflicts)?.is_some() {
        push_conflict(conflicts, path, ConflictReason::Exists);
        return Ok(());
    }
    check_parent(path, conflicts)?;
    Ok(())
}

fn plan_transfer(
    operation: &Operation,
    from: &Path,
    to: &Path,
    conflicts: &mut Vec<Conflict>,
) -> CoreResult<()> {
    let Some(source) = inspect(from, conflicts)? else {
        if !has_conflict(conflicts, from, ConflictReason::PermissionDenied) {
            push_conflict(conflicts, from, ConflictReason::MissingSource);
        }
        return Ok(());
    };

    if matches!(operation, Operation::Copy { .. }) && unreadable(&source) {
        push_conflict(conflicts, from, ConflictReason::PermissionDenied);
    }
    if matches!(operation, Operation::Move { .. } | Operation::Rename { .. }) {
        check_parent(from, conflicts)?;
    }

    let destination = inspect(to, conflicts)?;
    if same_file(from, to) {
        push_conflict(conflicts, to, ConflictReason::SameFile);
        return Ok(());
    }
    if destination.is_some() {
        push_conflict(conflicts, to, ConflictReason::Exists);
    }
    if (source.is_dir() || matches!(operation, Operation::RestoreFromTrash { .. }))
        && destination_inside_source(from, to)
    {
        push_conflict(conflicts, to, ConflictReason::DestinationInsideSource);
    }

    let destination_parent = check_parent(to, conflicts)?;
    if matches!(operation, Operation::Move { .. } | Operation::Rename { .. })
        && let Some(parent) = destination_parent
        && source.dev() != parent.dev()
    {
        push_conflict(conflicts, to, ConflictReason::CrossDevice);
    }
    Ok(())
}

fn plan_removal(path: &Path, conflicts: &mut Vec<Conflict>) -> CoreResult<()> {
    if inspect(path, conflicts)?.is_none() {
        if !has_conflict(conflicts, path, ConflictReason::PermissionDenied) {
            push_conflict(conflicts, path, ConflictReason::MissingSource);
        }
        return Ok(());
    }
    check_parent(path, conflicts)?;
    Ok(())
}

fn has_conflict(conflicts: &[Conflict], path: &Path, reason: ConflictReason) -> bool {
    conflicts
        .iter()
        .any(|conflict| conflict.path == path && conflict.reason == reason)
}

fn push_conflict(conflicts: &mut Vec<Conflict>, path: &Path, reason: ConflictReason) {
    let value = Conflict {
        path: path.to_path_buf(),
        reason,
    };
    if !conflicts.contains(&value) {
        conflicts.push(value);
    }
}

fn inspect(path: &Path, conflicts: &mut Vec<Conflict>) -> CoreResult<Option<Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            push_conflict(conflicts, path, ConflictReason::PermissionDenied);
            Ok(None)
        }
        Err(error) => Err(classify_io(path, error)),
    }
}

fn check_parent(path: &Path, conflicts: &mut Vec<Conflict>) -> CoreResult<Option<Metadata>> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    match std::fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => {
            if metadata.permissions().mode() & 0o222 == 0 {
                push_conflict(conflicts, parent, ConflictReason::PermissionDenied);
            }
            Ok(Some(metadata))
        }
        Ok(_) => {
            push_conflict(conflicts, parent, ConflictReason::MissingSource);
            Ok(None)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            push_conflict(conflicts, parent, ConflictReason::MissingSource);
            Ok(None)
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            push_conflict(conflicts, parent, ConflictReason::PermissionDenied);
            Ok(None)
        }
        Err(error) => Err(classify_io(parent, error)),
    }
}

fn unreadable(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    let mode = metadata.permissions().mode();
    if metadata.is_dir() {
        mode & 0o444 == 0 || mode & 0o111 == 0
    } else {
        mode & 0o444 == 0
    }
}

fn same_file(from: &Path, to: &Path) -> bool {
    if let (Ok(left), Ok(right)) = (std::fs::canonicalize(from), std::fs::canonicalize(to))
        && left == right
    {
        return true;
    }
    match (
        std::fs::symlink_metadata(from),
        std::fs::symlink_metadata(to),
    ) {
        (Ok(left), Ok(right)) => left.dev() == right.dev() && left.ino() == right.ino(),
        _ => false,
    }
}

fn destination_inside_source(from: &Path, to: &Path) -> bool {
    let source = normalized(from);
    let destination = normalized(to);
    destination != source && destination.starts_with(&source)
}

fn normalized(path: &Path) -> PathBuf {
    // The loop's first probe canonicalizes the full path; a separate probe
    // here would repeat the syscall on the fallback path.
    let mut tail = Vec::new();
    let mut current = path;
    loop {
        if let Ok(base) = std::fs::canonicalize(current) {
            let mut result = base;
            for part in tail.iter().rev() {
                result.push(part);
            }
            return result;
        }
        match current.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                current = current.parent().unwrap_or_else(|| Path::new(""));
            }
            None => break,
        }
    }
    lexical_absolute(path)
}

fn lexical_absolute(path: &Path) -> PathBuf {
    let mut result = if path.is_absolute() {
        PathBuf::from("/")
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    };
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            Component::RootDir => result.push(Path::new("/")),
            Component::Normal(part) => result.push(part),
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::{plan, push_conflict};
    use crate::api::{ConflictReason, Operation};

    fn has_conflict(plan: &crate::api::Plan, reason: ConflictReason) -> bool {
        plan.conflicts.iter().any(|item| item.reason == reason)
    }

    #[test]
    fn duplicate_conflicts_for_one_path_are_collapsed() {
        let mut conflicts = Vec::new();
        let path = PathBuf::from("/item");
        push_conflict(&mut conflicts, &path, ConflictReason::Exists);
        push_conflict(&mut conflicts, &path, ConflictReason::Exists);
        push_conflict(&mut conflicts, &path, ConflictReason::MissingSource);

        assert_eq!(conflicts.len(), 2);
        assert_eq!(
            conflicts
                .iter()
                .filter(|item| item.reason == ConflictReason::Exists)
                .count(),
            1
        );
    }

    #[test]
    fn keeps_the_operation_as_the_only_step() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("source");
        fs::write(&from, b"data").unwrap();
        let operation = Operation::Copy {
            from,
            to: dir.path().join("copy"),
        };
        let planned = plan(&operation).unwrap();
        assert_eq!(planned.steps, vec![operation]);
        assert!(planned.conflicts.is_empty());
    }

    #[test]
    fn detects_existing_destination() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("source");
        let to = dir.path().join("target");
        fs::write(&from, b"source").unwrap();
        fs::write(&to, b"target").unwrap();
        let planned = plan(&Operation::Copy {
            from: from.clone(),
            to: to.clone(),
        })
        .unwrap();
        assert!(
            planned
                .conflicts
                .iter()
                .any(|item| { item.path == to && item.reason == ConflictReason::Exists })
        );
        assert_eq!(fs::read(&from).unwrap(), b"source");
        assert_eq!(fs::read(&to).unwrap(), b"target");
    }

    #[test]
    fn detects_same_file_by_path_and_inode() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, b"data").unwrap();
        let identical = plan(&Operation::Copy {
            from: file.clone(),
            to: file.clone(),
        })
        .unwrap();
        assert!(
            identical
                .conflicts
                .iter()
                .any(|item| { item.path == file && item.reason == ConflictReason::SameFile })
        );
        assert!(!has_conflict(&identical, ConflictReason::Exists));

        let link = dir.path().join("link");
        fs::hard_link(&file, &link).unwrap();
        let hardlinked = plan(&Operation::Move {
            from: file,
            to: link.clone(),
        })
        .unwrap();
        assert!(
            hardlinked
                .conflicts
                .iter()
                .any(|item| { item.path == link && item.reason == ConflictReason::SameFile })
        );
    }

    #[test]
    fn detects_destination_inside_source() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("source");
        fs::create_dir_all(source.join("nested")).unwrap();
        let inside = source.join("nested/copy");
        let planned = plan(&Operation::Move {
            from: source.clone(),
            to: inside.clone(),
        })
        .unwrap();
        assert!(planned.conflicts.iter().any(|item| {
            item.path == inside && item.reason == ConflictReason::DestinationInsideSource
        }));

        let sibling = dir.path().join("source-copy");
        let outside = plan(&Operation::Move {
            from: source,
            to: sibling,
        })
        .unwrap();
        assert!(!has_conflict(
            &outside,
            ConflictReason::DestinationInsideSource
        ));
    }

    #[test]
    fn does_not_treat_a_path_prefix_as_a_directory() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        let sibling = dir.path().join("source-copy");
        let planned = plan(&Operation::Move {
            from: source,
            to: sibling,
        })
        .unwrap();
        assert!(!has_conflict(
            &planned,
            ConflictReason::DestinationInsideSource
        ));
    }

    #[test]
    fn detects_missing_source() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("missing");
        let copied = plan(&Operation::Copy {
            from: missing.clone(),
            to: dir.path().join("copy"),
        })
        .unwrap();
        assert!(
            copied.conflicts.iter().any(|item| {
                item.path == missing && item.reason == ConflictReason::MissingSource
            })
        );

        let deleted = plan(&Operation::Delete {
            paths: vec![missing.clone()],
        })
        .unwrap();
        assert!(
            deleted.conflicts.iter().any(|item| {
                item.path == missing && item.reason == ConflictReason::MissingSource
            })
        );
    }

    #[test]
    fn detects_restore_from_trash_conflicts() {
        let dir = TempDir::new().unwrap();
        let trash = dir.path().join("trash");
        fs::create_dir(&trash).unwrap();

        let missing = trash.join("missing");
        let missing_operation = Operation::RestoreFromTrash {
            from: missing.clone(),
            to: dir.path().join("restored-missing"),
        };
        let missing_plan = plan(&missing_operation).unwrap();
        assert_eq!(missing_plan.steps, vec![missing_operation]);
        assert!(
            missing_plan.conflicts.iter().any(|item| {
                item.path == missing && item.reason == ConflictReason::MissingSource
            })
        );

        let file = trash.join("file");
        fs::write(&file, b"data").unwrap();
        let identical = plan(&Operation::RestoreFromTrash {
            from: file.clone(),
            to: file.clone(),
        })
        .unwrap();
        assert!(
            identical
                .conflicts
                .iter()
                .any(|item| { item.path == file && item.reason == ConflictReason::SameFile })
        );
        assert!(!has_conflict(&identical, ConflictReason::Exists));

        let taken = dir.path().join("taken");
        fs::write(&taken, b"taken").unwrap();
        let exists = plan(&Operation::RestoreFromTrash {
            from: file,
            to: taken.clone(),
        })
        .unwrap();
        assert!(
            exists
                .conflicts
                .iter()
                .any(|item| { item.path == taken && item.reason == ConflictReason::Exists })
        );

        let folder = trash.join("folder");
        fs::create_dir_all(folder.join("nested")).unwrap();
        let inside = folder.join("nested/restored");
        let inside_plan = plan(&Operation::RestoreFromTrash {
            from: folder,
            to: inside.clone(),
        })
        .unwrap();
        assert!(inside_plan.conflicts.iter().any(|item| {
            item.path == inside && item.reason == ConflictReason::DestinationInsideSource
        }));
    }

    #[test]
    fn detects_missing_parent_for_create_folder() {
        let dir = TempDir::new().unwrap();
        let parent = dir.path().join("absent");
        let planned = plan(&Operation::CreateFolder {
            path: parent.join("child"),
        })
        .unwrap();
        assert!(
            planned.conflicts.iter().any(|item| {
                item.path == parent && item.reason == ConflictReason::MissingSource
            })
        );
    }

    #[test]
    fn detects_unwritable_destination_parent() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("source");
        fs::write(&from, b"data").unwrap();
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let planned = plan(&Operation::Copy {
            from,
            to: locked.join("copy"),
        })
        .unwrap();
        assert!(planned.conflicts.iter().any(|item| {
            item.path == locked && item.reason == ConflictReason::PermissionDenied
        }));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn detects_unreadable_source() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("source");
        fs::write(&from, b"data").unwrap();
        fs::set_permissions(&from, fs::Permissions::from_mode(0o000)).unwrap();
        let planned = plan(&Operation::Copy {
            from: from.clone(),
            to: dir.path().join("copy"),
        })
        .unwrap();
        assert!(
            planned.conflicts.iter().any(|item| {
                item.path == from && item.reason == ConflictReason::PermissionDenied
            })
        );
        fs::set_permissions(&from, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn detects_cross_device_move() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("source");
        fs::write(&from, b"data").unwrap();
        let Ok(other) = TempDir::new_in("/dev/shm") else {
            return;
        };
        if fs::metadata(dir.path()).unwrap().dev() == fs::metadata(other.path()).unwrap().dev() {
            return;
        }
        let to = other.path().join("copy");
        let planned = plan(&Operation::Move {
            from,
            to: to.clone(),
        })
        .unwrap();
        assert!(
            planned
                .conflicts
                .iter()
                .any(|item| { item.path == to && item.reason == ConflictReason::CrossDevice })
        );
    }
}
