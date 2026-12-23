//! Retry a denied filesystem operation through `pkexec`.
//!
//! The helper mode re-execs this same binary, so there is no second executable
//! to build or install. Only the operation kind and exact paths cross the
//! process boundary; paths stay as `OsString` bytes.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use stoa_core::api::{ApplyOptions, Backend, ConflictReason, ConflictResolution, Operation, ProgressSink};
use crate::permissions::{self, PermissionChange};
use stoa_core::local::LocalBackend;

pub const FLAG: &str = "--privileged";

/// True when this process is the privileged helper, not the GUI application.
pub fn is_helper() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new(FLAG))
}

/// Run the privileged helper and return a process exit code.
pub fn run(args: &[OsString]) -> i32 {
    let result = if args.first().is_some_and(|arg| arg == OsStr::new("perm")) {
        permissions::decode_args(&args[1..])
            .and_then(|change| permissions::apply_local(&change).map_err(|error| error.to_string()))
    } else {
        helper_operation(args).and_then(|(operation, resolution)| {
            execute(operation, resolution).map_err(|error| error.to_string())
        })
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("stoa elevated operation failed: {error}");
            1
        }
    }
}

/// Apply a permission or ownership change as root after the user confirms
/// both assurance dialogs.
pub fn apply_permissions(change: &PermissionChange) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new("pkexec");
    command.arg(executable).arg(FLAG).arg("perm");
    command.args(permissions::encode_args(change));
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("pkexec exited with {status}")),
        Err(error) => Err(format!("could not start pkexec: {error}")),
    }
}

/// Execute an operation as the invoking user with pkexec prompting for
/// authority. Call only after an unprivileged attempt was denied.
pub fn apply(operation: &Operation, resolution: ConflictResolution) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new("pkexec");
    command.arg(executable).arg(FLAG);
    command.args(encode(operation, resolution));
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("pkexec exited with {status}")),
        Err(error) => Err(format!("could not start pkexec: {error}")),
    }
}

fn helper_operation(args: &[OsString]) -> Result<(Operation, ConflictResolution), String> {
    let mut args = args.iter();
    let resolution = match args.next().map(|value| value.as_os_str()) {
        Some(value) if value == OsStr::new("s") => ConflictResolution::Skip,
        Some(value) if value == OsStr::new("o") => ConflictResolution::Overwrite,
        Some(value) if value == OsStr::new("n") => ConflictResolution::Rename,
        _ => return Err("invalid conflict resolution".to_owned()),
    };
    let kind = args.next().map(|value| value.as_os_str().to_owned());
    let paths: Vec<PathBuf> = args.map(|value| PathBuf::from(value.as_os_str())).collect();
    let operation = match kind.as_deref() {
        Some(value) if value == OsStr::new("f") => match paths.as_slice() {
            [path] => Operation::CreateFolder { path: path.clone() },
            _ => return Err("create folder needs one path".to_owned()),
        },
        Some(value) if value == OsStr::new("r") => pair(&paths, |from, to| Operation::Rename { from, to })?,
        Some(value) if value == OsStr::new("c") => pair(&paths, |from, to| Operation::Copy { from, to })?,
        Some(value) if value == OsStr::new("m") => pair(&paths, |from, to| Operation::Move { from, to })?,
        Some(value) if value == OsStr::new("s") => pair(&paths, |from, to| Operation::RestoreFromTrash { from, to })?,
        Some(value) if value == OsStr::new("t") => Operation::Trash { paths },
        Some(value) if value == OsStr::new("d") => Operation::Delete { paths },
        _ => return Err("invalid operation kind".to_owned()),
    };
    operation.validate().map_err(|error| error.to_string())?;
    Ok((operation, resolution))
}

fn pair<F>(paths: &[PathBuf], build: F) -> Result<Operation, String>
where
    F: FnOnce(PathBuf, PathBuf) -> Operation,
{
    match paths {
        [from, to] => Ok(build(from.clone(), to.clone())),
        _ => Err("operation needs two paths".to_owned()),
    }
}

fn encode(operation: &Operation, resolution: ConflictResolution) -> Vec<OsString> {
    let mut args = vec![
        OsString::from(match resolution {
            ConflictResolution::Skip => "s",
            ConflictResolution::Overwrite => "o",
            ConflictResolution::Rename => "n",
        }),
        OsString::from(match operation {
            Operation::CreateFolder { .. } => "f",
            Operation::Rename { .. } => "r",
            Operation::Copy { .. } => "c",
            Operation::Move { .. } => "m",
            Operation::Trash { .. } => "t",
            Operation::Delete { .. } => "d",
            Operation::RestoreFromTrash { .. } => "s",
        }),
    ];
    match operation {
        Operation::CreateFolder { path } => args.push(path.as_os_str().to_os_string()),
        Operation::Rename { from, to }
        | Operation::Copy { from, to }
        | Operation::Move { from, to }
        | Operation::RestoreFromTrash { from, to } => {
            args.push(from.as_os_str().to_os_string());
            args.push(to.as_os_str().to_os_string());
        }
        Operation::Trash { paths } | Operation::Delete { paths } => {
            args.extend(paths.iter().map(|path| path.as_os_str().to_os_string()));
        }
    }
    args
}

fn execute(operation: Operation, resolution: ConflictResolution) -> stoa_core::api::CoreResult<()> {
    let mut plan = stoa_core::plan::plan(&operation)?;
    // Root can write where the mode bits say otherwise; those conflicts were
    // the reason for elevating in the first place.
    plan.conflicts
        .retain(|conflict| conflict.reason != ConflictReason::PermissionDenied);
    let mut options = ApplyOptions::default();
    options.resolution = resolution;
    let progress: ProgressSink = Arc::new(|_| {});
    LocalBackend::new().apply_with_options(&plan, progress, options)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn operation_args_round_trip_exact_paths() {
        let odd = PathBuf::from(OsString::from_vec(b"a\xffb".to_vec()));
        let operation = Operation::Rename {
            from: odd.clone(),
            to: PathBuf::from("/target"),
        };
        let args = encode(&operation, ConflictResolution::Overwrite);
        let (decoded, resolution) = helper_operation(&args).expect("decode");
        assert_eq!(decoded, operation);
        assert_eq!(resolution, ConflictResolution::Overwrite);
    }

    #[test]
    fn multi_path_operations_round_trip() {
        let operation = Operation::Delete {
            paths: vec![PathBuf::from("/a"), PathBuf::from("/b")],
        };
        let args = encode(&operation, ConflictResolution::Skip);
        let (decoded, _) = helper_operation(&args).expect("decode");
        assert_eq!(decoded, operation);
    }
}
