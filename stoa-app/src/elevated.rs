//! Retry a denied filesystem operation through `pkexec`.
//!
//! The helper mode re-execs this same binary, so there is no second executable
//! to build or install. Only the operation kind and exact paths cross the
//! process boundary; paths stay as `OsString` bytes.

use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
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
    ensure_trash_home_env();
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

/// `pkexec` strips `HOME` and `XDG_DATA_HOME`, which makes `trash::delete`
/// fail unconditionally on Linux with "Neither the XDG_DATA_HOME nor the HOME
/// environment variable was found". Restore `HOME` from `PKEXEC_UID` when the
/// invoking user already has a trash folder (so root never creates root-owned
/// directories in their home), otherwise fall back to the effective uid's home.
fn ensure_trash_home_env() {
    if std::env::var_os("XDG_DATA_HOME").is_some_and(|v| !v.is_empty())
        || std::env::var_os("HOME").is_some_and(|v| !v.is_empty())
    {
        return;
    }
    let pkexec_home = std::env::var("PKEXEC_UID")
        .ok()
        .and_then(|raw| raw.parse::<libc::uid_t>().ok())
        .and_then(passwd_home);
    let chosen = pkexec_home
        .filter(|home| {
            let trash = home.join(".local/share/Trash");
            trash.join("files").is_dir() && trash.join("info").is_dir()
        })
        .or_else(|| passwd_home(unsafe { libc::geteuid() }));
    if let Some(home) = chosen {
        // SAFETY: `elevated::run` runs single-threaded at the start of `main`,
        // before logging, GPUI, or any worker thread is spawned.
        unsafe {
            std::env::set_var("HOME", home);
        }
    }
}

fn passwd_home(uid: libc::uid_t) -> Option<PathBuf> {
    let pw = unsafe { libc::getpwuid(uid) };
    if pw.is_null() {
        return None;
    }
    let dir = unsafe { (*pw).pw_dir };
    if dir.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(dir) }.to_bytes();
    if bytes.is_empty() {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(bytes)))
}

fn format_pkexec_failure(status: ExitStatus, stderr: &[u8]) -> String {
    match status.code() {
        Some(126) => return "Authentication cancelled".to_owned(),
        Some(127) => return "Not authorized to elevate".to_owned(),
        _ => {}
    }
    let text = String::from_utf8_lossy(stderr);
    let prefix = "stoa elevated operation failed: ";
    if let Some(line) = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
    {
        return line.strip_prefix(prefix).unwrap_or(line).to_owned();
    }
    format!("pkexec exited with {status}")
}

fn run_pkexec(command: &mut Command) -> Result<(), String> {
    match command.output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(format_pkexec_failure(output.status, &output.stderr)),
        Err(error) => Err(format!("could not start pkexec: {error}")),
    }
}

/// Apply a permission or ownership change as root after the user confirms
/// both assurance dialogs.
pub fn apply_permissions(change: &PermissionChange) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new("pkexec");
    command.arg(executable).arg(FLAG).arg("perm");
    command.args(permissions::encode_args(change));
    run_pkexec(&mut command)
}

/// Execute an operation with pkexec prompting for authority. Call only after
/// an unprivileged attempt was denied.
pub fn apply(operation: &Operation, resolution: ConflictResolution) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new("pkexec");
    command.arg(executable).arg(FLAG);
    command.args(encode(operation, resolution));
    run_pkexec(&mut command)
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

fn filter_existing_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            _ => true,
        })
        .cloned()
        .collect()
}

fn execute(operation: Operation, resolution: ConflictResolution) -> stoa_core::api::CoreResult<()> {
    // A multi-path Trash/Delete retried elevated after an unprivileged attempt
    // may include items that were already removed before the denied one.
    let operation = match operation {
        Operation::Trash { paths } => {
            let remaining = filter_existing_paths(&paths);
            if remaining.is_empty() {
                return Ok(());
            }
            Operation::Trash { paths: remaining }
        }
        Operation::Delete { paths } => {
            let remaining = filter_existing_paths(&paths);
            if remaining.is_empty() {
                return Ok(());
            }
            Operation::Delete { paths: remaining }
        }
        other => other,
    };

    if let Operation::Trash { paths } = operation {
        // Elevated ops produce no undo token, so skip `trash::os_limited::list()`
        // double-scans and false "did not report the destination" errors.
        return trash::delete_all(&paths)
            .map_err(|error| stoa_core::api::CoreError::Invalid(error.to_string()));
    }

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
    use std::os::unix::process::ExitStatusExt;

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

    #[test]
    fn pkexec_failure_formats_stderr_and_exit_codes() {
        assert_eq!(
            format_pkexec_failure(ExitStatus::from_raw(126 << 8), b""),
            "Authentication cancelled"
        );
        assert_eq!(
            format_pkexec_failure(ExitStatus::from_raw(127 << 8), b""),
            "Not authorized to elevate"
        );
        assert_eq!(
            format_pkexec_failure(
                ExitStatus::from_raw(1 << 8),
                b"warning\nstoa elevated operation failed: Read-only file system (os error 30)\n"
            ),
            "Read-only file system (os error 30)"
        );
        assert_eq!(
            format_pkexec_failure(ExitStatus::from_raw(1 << 8), b""),
            "pkexec exited with exit status: 1"
        );
    }

    #[test]
    fn filter_existing_paths_drops_missing_entries() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let existing = dir.path().join("exists");
        std::fs::write(&existing, b"ok").expect("write");
        let missing = dir.path().join("missing");
        assert_eq!(
            filter_existing_paths(&[missing, existing.clone()]),
            vec![existing]
        );
    }
}
