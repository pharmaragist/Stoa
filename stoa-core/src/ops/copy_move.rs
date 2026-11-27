use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::api::{
    ApplyOptions, CancelHandle, ConflictReason, ConflictResolution, CoreError, CoreResult,
    Operation, OperationState, Plan, Progress, ProgressSink,
};
use crate::error::classify_io;

const BUFFER_SIZE: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Copy,
    Move,
}

#[derive(Clone)]
enum Step {
    Transfer { from: PathBuf, to: PathBuf },
    CreateDirectory { path: PathBuf },
}

struct Reporter {
    sink: ProgressSink,
    done: u64,
    total: u64,
    path: Option<PathBuf>,
}

impl Reporter {
    fn new(sink: ProgressSink) -> Self {
        Self {
            sink,
            done: 0,
            total: 0,
            path: None,
        }
    }

    fn set_path(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
    }

    fn emit(&mut self, state: OperationState) {
        (self.sink)(Progress {
            state,
            done: self.done,
            total: self.total,
            path: self.path.clone(),
        });
    }

    fn running(&mut self, path: &Path) {
        self.set_path(path);
        self.emit(OperationState::Running);
    }

    fn add(&mut self, bytes: u64, path: &Path) {
        self.done = self.done.saturating_add(bytes).min(self.total);
        self.running(path);
    }

    fn done(&mut self) {
        self.emit(OperationState::Done);
    }

    fn cancelled(&mut self) {
        self.emit(OperationState::Cancelled);
    }
}

fn check_cancel(cancel: &CancelHandle) -> CoreResult<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(CoreError::Cancelled)
    } else {
        Ok(())
    }
}

fn is_cancelled(error: &CoreError) -> bool {
    matches!(error, CoreError::Cancelled)
}

fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
            Component::RootDir => result.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(part) => result.push(part),
        }
    }
    result
}

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn path_exists(path: &Path) -> CoreResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(classify_io(path, error)),
    }
}

fn same_file(left: &Path, right: &Path) -> CoreResult<bool> {
    let left_metadata = fs::symlink_metadata(left).map_err(|error| classify_io(left, error))?;
    let right_metadata = fs::symlink_metadata(right).map_err(|error| classify_io(right, error))?;
    Ok(left_metadata.dev() == right_metadata.dev() && left_metadata.ino() == right_metadata.ino())
}

fn renamed_path(path: &Path) -> CoreResult<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| CoreError::Invalid(format!("invalid destination: {}", path.display())))?;
    let bytes = name.as_bytes();
    let (stem, extension) = match bytes.iter().rposition(|byte| *byte == b'.') {
        Some(index) if index > 0 => (&bytes[..index], &bytes[index..]),
        _ => (bytes, &bytes[bytes.len()..]),
    };
    for number in 1..u32::MAX {
        let suffix = format!(" ({number})").into_bytes();
        let mut candidate = Vec::with_capacity(stem.len() + suffix.len() + extension.len());
        candidate.extend_from_slice(stem);
        candidate.extend_from_slice(&suffix);
        candidate.extend_from_slice(extension);
        let candidate = parent_of(path).join(OsString::from_vec(candidate));
        if !path_exists(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(CoreError::Invalid("renamed destination exhausted".into()))
}

fn validate_transfer(from: &Path, to: &Path) -> CoreResult<()> {
    if to.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "invalid destination: {}",
            to.display()
        )));
    }
    let source = normalize(from);
    let destination = normalize(to);
    if destination.starts_with(&source) && destination != source {
        return Err(CoreError::Conflict {
            path: to.to_path_buf(),
            reason: ConflictReason::DestinationInsideSource,
        });
    }
    Ok(())
}

fn resolve_transfer(
    from: &Path,
    to: &Path,
    resolution: ConflictResolution,
    cancel: &CancelHandle,
) -> CoreResult<Option<(PathBuf, PathBuf)>> {
    check_cancel(cancel)?;
    validate_transfer(from, to)?;
    if !path_exists(from)? {
        return Err(CoreError::NotFound(from.to_path_buf()));
    }
    if !path_exists(to)? {
        return Ok(Some((from.to_path_buf(), to.to_path_buf())));
    }
    match resolution {
        ConflictResolution::Skip => Ok(None),
        ConflictResolution::Overwrite => {
            if same_file(from, to)? {
                return Err(CoreError::Conflict {
                    path: to.to_path_buf(),
                    reason: ConflictReason::SameFile,
                });
            }
            remove_created(to)?;
            Ok(Some((from.to_path_buf(), to.to_path_buf())))
        }
        ConflictResolution::Rename => {
            let renamed = renamed_path(to)?;
            Ok(Some((from.to_path_buf(), renamed)))
        }
    }
}

fn resolve_directory(
    path: &Path,
    resolution: ConflictResolution,
    cancel: &CancelHandle,
) -> CoreResult<Option<PathBuf>> {
    check_cancel(cancel)?;
    if path.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "invalid destination: {}",
            path.display()
        )));
    }
    if !path_exists(path)? {
        return Ok(Some(path.to_path_buf()));
    }
    match resolution {
        ConflictResolution::Skip => Ok(None),
        ConflictResolution::Overwrite => {
            remove_created(path)?;
            Ok(Some(path.to_path_buf()))
        }
        ConflictResolution::Rename => Ok(Some(renamed_path(path)?)),
    }
}

fn collect_steps(plan: &Plan, mode: Mode) -> CoreResult<Vec<Step>> {
    for conflict in &plan.conflicts {
        match conflict.reason {
            ConflictReason::Exists => {}
            ConflictReason::CrossDevice => {
                return Err(CoreError::CrossDevice(conflict.path.clone()));
            }
            ConflictReason::MissingSource => {
                return Err(CoreError::NotFound(conflict.path.clone()));
            }
            ConflictReason::PermissionDenied => {
                return Err(CoreError::PermissionDenied(conflict.path.clone()));
            }
            ConflictReason::SameFile | ConflictReason::DestinationInsideSource => {
                return Err(CoreError::Conflict {
                    path: conflict.path.clone(),
                    reason: conflict.reason,
                });
            }
        }
    }
    let mut steps = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        match (mode, step) {
            (Mode::Copy, Operation::Copy { from, to })
            | (Mode::Move, Operation::Move { from, to }) => steps.push(Step::Transfer {
                from: from.clone(),
                to: to.clone(),
            }),
            (Mode::Copy, Operation::CreateFolder { path }) => {
                steps.push(Step::CreateDirectory { path: path.clone() });
            }
            _ => {
                return Err(CoreError::Invalid(format!(
                    "unexpected step kind: {:?}",
                    step.kind()
                )));
            }
        }
    }
    Ok(steps)
}

fn step_path(step: &Step) -> &Path {
    match step {
        Step::Transfer { to, .. } => to,
        Step::CreateDirectory { path } => path,
    }
}

fn measure(path: &Path, cancel: &CancelHandle) -> CoreResult<u64> {
    check_cancel(cancel)?;
    let metadata = fs::symlink_metadata(path).map_err(|error| classify_io(path, error))?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if metadata.is_dir() {
        let mut total = 0u64;
        for entry in fs::read_dir(path).map_err(|error| classify_io(path, error))? {
            check_cancel(cancel)?;
            let entry = entry.map_err(|error| classify_io(path, error))?;
            total = total.saturating_add(measure(&entry.path(), cancel)?);
        }
        return Ok(total);
    }
    Ok(0)
}

fn measure_step(step: &Step, cancel: &CancelHandle) -> CoreResult<u64> {
    match step {
        Step::Transfer { from, .. } => measure(from, cancel),
        Step::CreateDirectory { .. } => Ok(0),
    }
}

fn temp_path(parent: &Path, counter: &mut u64) -> CoreResult<PathBuf> {
    loop {
        if *counter == u64::MAX {
            return Err(CoreError::Invalid("temporary name exhausted".into()));
        }
        let name = format!(".stoa-copy-{}-{}", std::process::id(), *counter);
        *counter = counter.saturating_add(1);
        let path = parent.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Err(error) => return Err(classify_io(&path, error)),
        }
    }
}

fn remove_created(path: &Path) -> CoreResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(classify_io(path, error)),
    };
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        for entry in fs::read_dir(path).map_err(|error| classify_io(path, error))? {
            let entry = entry.map_err(|error| classify_io(path, error))?;
            remove_created(&entry.path())?;
        }
        fs::remove_dir(path).map_err(|error| classify_io(path, error))?;
    } else {
        fs::remove_file(path).map_err(|error| classify_io(path, error))?;
    }
    Ok(())
}

fn hash_file(path: &Path, cancel: &CancelHandle) -> CoreResult<blake3::Hash> {
    let mut file = File::open(path).map_err(|error| classify_io(path, error))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; BUFFER_SIZE];
    loop {
        check_cancel(cancel)?;
        let read = file
            .read(&mut buffer)
            .map_err(|error| classify_io(path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize())
}

fn copy_file(
    from: &Path,
    to: &Path,
    temp: &Path,
    reporter: &mut Reporter,
    cancel: &CancelHandle,
) -> CoreResult<()> {
    let mut source = File::open(from).map_err(|error| classify_io(from, error))?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .map_err(|error| classify_io(temp, error))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; BUFFER_SIZE];
    loop {
        check_cancel(cancel)?;
        let read = source
            .read(&mut buffer)
            .map_err(|error| classify_io(from, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        target
            .write_all(&buffer[..read])
            .map_err(|error| classify_io(temp, error))?;
        reporter.add(read as u64, to);
    }
    target.flush().map_err(|error| classify_io(temp, error))?;
    drop(target);
    let expected = hasher.finalize();
    let actual = hash_file(temp, cancel)?;
    if expected.as_bytes() != actual.as_bytes() {
        return Err(CoreError::Invalid(format!(
            "copy verification failed: {}",
            from.display()
        )));
    }
    Ok(())
}

fn rename_temp(temp: &Path, to: &Path, created: &mut Vec<PathBuf>) -> CoreResult<()> {
    if path_exists(to)? {
        return Err(CoreError::AlreadyExists(to.to_path_buf()));
    }
    fs::rename(temp, to).map_err(|error| classify_io(to, error))?;
    created.push(to.to_path_buf());
    Ok(())
}

fn copy_entry(
    from: &Path,
    to: &Path,
    reporter: &mut Reporter,
    cancel: &CancelHandle,
    created: &mut Vec<PathBuf>,
    counter: &mut u64,
) -> CoreResult<()> {
    check_cancel(cancel)?;
    let metadata = fs::symlink_metadata(from).map_err(|error| classify_io(from, error))?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(from).map_err(|error| classify_io(from, error))?;
        let temp = temp_path(parent_of(to), counter)?;
        created.push(temp.clone());
        symlink(&target, &temp).map_err(|error| classify_io(&temp, error))?;
        let verified = fs::read_link(&temp).map_err(|error| classify_io(&temp, error))?;
        if verified != target {
            return Err(CoreError::Invalid(format!(
                "copy verification failed: {}",
                from.display()
            )));
        }
        rename_temp(&temp, to, created)?;
        reporter.add(0, to);
        return Ok(());
    }
    if metadata.is_file() {
        let temp = temp_path(parent_of(to), counter)?;
        created.push(temp.clone());
        reporter.running(to);
        copy_file(from, to, &temp, reporter, cancel)?;
        rename_temp(&temp, to, created)?;
        return Ok(());
    }
    if metadata.is_dir() {
        let temp = temp_path(parent_of(to), counter)?;
        created.push(temp.clone());
        fs::create_dir(&temp).map_err(|error| classify_io(&temp, error))?;
        reporter.running(to);
        for entry in fs::read_dir(from).map_err(|error| classify_io(from, error))? {
            check_cancel(cancel)?;
            let entry = entry.map_err(|error| classify_io(from, error))?;
            let child_destination = temp.join(entry.file_name());
            copy_entry(
                &entry.path(),
                &child_destination,
                reporter,
                cancel,
                created,
                counter,
            )?;
        }
        rename_temp(&temp, to, created)?;
        reporter.add(0, to);
        return Ok(());
    }
    Err(CoreError::Invalid(format!(
        "unsupported source type: {}",
        from.display()
    )))
}

fn is_cross_device(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::CrossesDevices || error.raw_os_error() == Some(18)
}

fn map_rename_error(from: &Path, to: &Path, error: std::io::Error) -> CoreError {
    if is_cross_device(&error) {
        CoreError::CrossDevice(to.to_path_buf())
    } else {
        classify_io(from, error)
    }
}

fn execute_copy(
    steps: &[Step],
    reporter: &mut Reporter,
    cancel: &CancelHandle,
) -> CoreResult<Vec<Operation>> {
    let mut created = Vec::new();
    let mut counter = 0u64;
    let mut inverses = Vec::with_capacity(steps.len());
    let outcome = (|| -> CoreResult<()> {
        for step in steps {
            check_cancel(cancel)?;
            match step {
                Step::Transfer { from, to } => {
                    copy_entry(from, to, reporter, cancel, &mut created, &mut counter)?;
                    inverses.push(Operation::Delete {
                        paths: vec![to.clone()],
                    });
                }
                Step::CreateDirectory { path } => {
                    fs::create_dir(path.as_path()).map_err(|error| classify_io(path, error))?;
                    created.push(path.clone());
                    inverses.push(Operation::Delete {
                        paths: vec![path.clone()],
                    });
                    reporter.add(0, path);
                }
            }
        }
        Ok(())
    })();
    if outcome.is_err() {
        for path in created.iter().rev() {
            let _ = remove_created(path);
        }
    }
    outcome?;
    Ok(inverses)
}

fn execute_move(
    steps: &[Step],
    sizes: &[u64],
    reporter: &mut Reporter,
    cancel: &CancelHandle,
) -> CoreResult<Vec<Operation>> {
    let mut applied = Vec::with_capacity(steps.len());
    let mut created_directories = Vec::new();
    let mut inverses = Vec::with_capacity(steps.len());
    let outcome = (|| -> CoreResult<()> {
        for (step, size) in steps.iter().zip(sizes.iter()) {
            check_cancel(cancel)?;
            match step {
                Step::Transfer { from, to } => {
                    reporter.running(to);
                    match fs::rename(from, to) {
                        Ok(()) => {
                            applied.push((from.clone(), to.clone()));
                            reporter.add(*size, to);
                            inverses.push(Operation::Move {
                                from: to.clone(),
                                to: from.clone(),
                            });
                        }
                        Err(error) => return Err(map_rename_error(from, to, error)),
                    }
                }
                Step::CreateDirectory { path } => {
                    fs::create_dir(path.as_path()).map_err(|error| classify_io(path, error))?;
                    created_directories.push(path.clone());
                    inverses.push(Operation::Delete {
                        paths: vec![path.clone()],
                    });
                    reporter.add(0, path);
                }
            }
        }
        Ok(())
    })();
    if outcome.is_err() {
        for (from, to) in applied.iter().rev() {
            let _ = fs::rename(to, from);
        }
        for path in created_directories.iter().rev() {
            let _ = remove_created(path);
        }
    }
    outcome?;
    Ok(inverses)
}

fn execute(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
    mode: Mode,
) -> CoreResult<Vec<Operation>> {
    let steps = collect_steps(plan, mode)?;
    let mut reporter = Reporter::new(progress);
    if let Some(step) = steps.first() {
        reporter.set_path(step_path(step));
    }
    if check_cancel(&options.cancel).is_err() {
        reporter.cancelled();
        return Err(CoreError::Cancelled);
    }
    let mut resolved = Vec::with_capacity(steps.len());
    let mut skipped = Vec::new();
    for step in steps {
        match step {
            Step::Transfer { from, to } => {
                match resolve_transfer(&from, &to, options.resolution, &options.cancel) {
                    Ok(Some((from, to))) => resolved.push(Step::Transfer { from, to }),
                    Ok(None) => skipped.push(to),
                    Err(error) => {
                        if is_cancelled(&error) {
                            reporter.cancelled();
                        }
                        return Err(error);
                    }
                }
            }
            Step::CreateDirectory { path } => {
                match resolve_directory(&path, options.resolution, &options.cancel) {
                    Ok(Some(path)) => resolved.push(Step::CreateDirectory { path }),
                    Ok(None) => skipped.push(path),
                    Err(error) => {
                        if is_cancelled(&error) {
                            reporter.cancelled();
                        }
                        return Err(error);
                    }
                }
            }
        }
    }
    for path in &skipped {
        reporter.running(path);
    }
    let mut sizes = Vec::with_capacity(resolved.len());
    for step in &resolved {
        match measure_step(step, &options.cancel) {
            Ok(size) => sizes.push(size),
            Err(error) => {
                if is_cancelled(&error) {
                    reporter.cancelled();
                }
                return Err(error);
            }
        }
    }
    reporter.total = sizes.iter().copied().fold(0u64, u64::saturating_add);
    if let Some(step) = resolved.first() {
        reporter.running(step_path(step));
    }
    let outcome = match mode {
        Mode::Copy => execute_copy(&resolved, &mut reporter, &options.cancel),
        Mode::Move => execute_move(&resolved, &sizes, &mut reporter, &options.cancel),
    };
    match outcome {
        Ok(inverses) => {
            reporter.done();
            Ok(inverses)
        }
        Err(error) => {
            if is_cancelled(&error) {
                reporter.cancelled();
            }
            Err(error)
        }
    }
}

pub fn copy(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    execute(plan, progress, options, Mode::Copy)
}

pub fn move_(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    execute(plan, progress, options, Mode::Move)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;

    use super::{CancelHandle, copy, map_rename_error, move_, remove_created};
    use crate::api::{
        ApplyOptions, Conflict, ConflictReason, ConflictResolution, CoreError, Operation,
        OperationState, Plan, Progress, ProgressSink,
    };

    fn plan_for(operation: Operation) -> Plan {
        Plan {
            operation: operation.clone(),
            steps: vec![operation],
            conflicts: Vec::new(),
        }
    }

    fn handle() -> CancelHandle {
        Arc::new(AtomicBool::new(false))
    }

    fn options(resolution: ConflictResolution) -> ApplyOptions {
        ApplyOptions {
            resolution,
            cancel: handle(),
        }
    }

    fn noop() -> ProgressSink {
        Arc::new(|_| {})
    }

    fn recording_sink(events: Arc<Mutex<Vec<Progress>>>, cancel: CancelHandle) -> ProgressSink {
        Arc::new(move |progress: Progress| {
            if progress.state == OperationState::Running && progress.done > 0 {
                cancel.store(true, Ordering::SeqCst);
            }
            events.lock().unwrap().push(progress);
        })
    }

    #[test]
    fn copy_file_reports_progress_and_returns_delete_inverse() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"hello").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        let sink = Arc::new(move |progress: Progress| {
            recorder.lock().unwrap().push(progress);
        }) as ProgressSink;

        let inverses = copy(
            &plan_for(Operation::Copy {
                from: from.clone(),
                to: to.clone(),
            }),
            sink,
            &options(ConflictResolution::Skip),
        )
        .unwrap();

        assert_eq!(fs::read(&to).unwrap(), b"hello");
        assert_eq!(
            inverses,
            vec![Operation::Delete {
                paths: vec![to.clone()]
            }]
        );
        let events = events.lock().unwrap();
        assert!(events.iter().any(|event| {
            event.state == OperationState::Running && event.path.as_deref() == Some(to.as_path())
        }));
        let done = events.last().unwrap();
        assert_eq!(done.state, OperationState::Done);
        assert_eq!(done.done, 5);
        assert_eq!(done.total, 5);
        assert_eq!(done.path.as_deref(), Some(to.as_path()));
    }

    #[test]
    fn copy_skips_existing_destination_by_default() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        let inverses = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &ApplyOptions::default(),
        )
        .unwrap();

        assert!(inverses.is_empty());
        assert_eq!(fs::read(to).unwrap(), b"old");
    }

    #[test]
    fn copy_overwrites_existing_destination_when_requested() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Overwrite),
        )
        .unwrap();

        assert_eq!(fs::read(to).unwrap(), b"new");
    }

    #[test]
    fn copy_renames_existing_destination_when_requested() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.txt");
        let to = directory.path().join("destination.txt");
        let renamed = directory.path().join("destination (1).txt");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        let inverses = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Rename),
        )
        .unwrap();

        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert_eq!(fs::read(&renamed).unwrap(), b"new");
        assert_eq!(
            inverses,
            vec![Operation::Delete {
                paths: vec![renamed]
            }]
        );
    }

    #[test]
    fn copy_directory_preserves_symlinks_and_non_utf8_names() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source");
        let nested = from.join("nested");
        let to = directory.path().join("destination");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&nested).unwrap();
        let odd_name = OsString::from_vec(vec![b'o', b'd', b'd', 0xff]);
        fs::write(nested.join(&odd_name), b"payload").unwrap();
        symlink("nested", from.join("directory-link")).unwrap();
        symlink(&odd_name, nested.join("file-link")).unwrap();

        copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Skip),
        )
        .unwrap();

        assert_eq!(
            fs::read(to.join("nested").join(&odd_name)).unwrap(),
            b"payload"
        );
        assert_eq!(
            fs::read_link(to.join("directory-link")).unwrap(),
            PathBuf::from("nested")
        );
        assert_eq!(
            fs::read_link(to.join("nested").join("file-link")).unwrap(),
            odd_name
        );
        assert!(
            fs::symlink_metadata(to.join("directory-link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn copy_cancel_removes_partial_output_and_emits_cancelled() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, vec![7u8; 512 * 1024]).unwrap();
        let cancel = handle();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = recording_sink(events.clone(), cancel.clone());
        let mut configuration = options(ConflictResolution::Skip);
        configuration.cancel = cancel;

        let error = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            sink,
            &configuration,
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::Cancelled));
        assert!(!to.exists());
        let leftovers: Vec<_> = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".stoa-copy-")
            })
            .collect();
        assert!(leftovers.is_empty());
        let events = events.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.state == OperationState::Cancelled)
        );
        assert_eq!(events.last().unwrap().state, OperationState::Cancelled);
    }

    #[test]
    fn copy_honors_every_step_in_order() {
        let directory = tempdir().unwrap();
        let first_from = directory.path().join("first.bin");
        let second_from = directory.path().join("second.bin");
        let first_to = directory.path().join("first-copy.bin");
        let second_to = directory.path().join("second-copy.bin");
        fs::write(&first_from, b"first").unwrap();
        fs::write(&second_from, b"second").unwrap();
        let mut plan = plan_for(Operation::Copy {
            from: first_from,
            to: first_to.clone(),
        });
        plan.steps.push(Operation::Copy {
            from: second_from,
            to: second_to.clone(),
        });

        let inverses = copy(&plan, noop(), &options(ConflictResolution::Skip)).unwrap();

        assert_eq!(fs::read(&first_to).unwrap(), b"first");
        assert_eq!(fs::read(&second_to).unwrap(), b"second");
        assert_eq!(
            inverses,
            vec![
                Operation::Delete {
                    paths: vec![first_to]
                },
                Operation::Delete {
                    paths: vec![second_to]
                }
            ]
        );
    }

    #[test]
    fn move_renames_source_and_returns_inverse_move() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"abcdef").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        let sink = Arc::new(move |progress: Progress| {
            recorder.lock().unwrap().push(progress);
        }) as ProgressSink;

        let inverses = move_(
            &plan_for(Operation::Move {
                from: from.clone(),
                to: to.clone(),
            }),
            sink,
            &options(ConflictResolution::Skip),
        )
        .unwrap();

        assert!(!from.exists());
        assert_eq!(fs::read(&to).unwrap(), b"abcdef");
        assert_eq!(
            inverses,
            vec![Operation::Move {
                from: to.clone(),
                to: from
            }]
        );
        let events = events.lock().unwrap();
        let done = events.last().unwrap();
        assert_eq!(done.state, OperationState::Done);
        assert_eq!(done.done, 6);
        assert_eq!(done.total, 6);
        assert_eq!(done.path.as_deref(), Some(to.as_path()));
    }

    #[test]
    fn move_skips_existing_destination_by_default() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        let inverses = move_(
            &plan_for(Operation::Move {
                from: from.clone(),
                to: to.clone(),
            }),
            noop(),
            &ApplyOptions::default(),
        )
        .unwrap();

        assert!(inverses.is_empty());
        assert!(from.exists());
        assert_eq!(fs::read(to).unwrap(), b"old");
    }

    #[test]
    fn move_overwrites_existing_destination_when_requested() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        move_(
            &plan_for(Operation::Move {
                from: from.clone(),
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Overwrite),
        )
        .unwrap();

        assert!(!from.exists());
        assert_eq!(fs::read(to).unwrap(), b"new");
    }

    #[test]
    fn move_maps_cross_device_rename_error() {
        let destination = PathBuf::from("/other/destination.bin");
        let error = map_rename_error(
            Path::new("/other/source.bin"),
            &destination,
            std::io::Error::from(std::io::ErrorKind::CrossesDevices),
        );
        assert!(matches!(error, CoreError::CrossDevice(path) if path == destination));
    }

    #[test]
    fn rollback_removes_symlink_without_following_it() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("target.txt");
        let link = directory.path().join("link.txt");
        fs::write(&target, b"keep").unwrap();
        symlink(&target, &link).unwrap();

        remove_created(&link).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(fs::symlink_metadata(&link).is_err());
    }

    #[test]
    fn operation_rejects_unresolvable_plan_conflict() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("source.bin/nested.bin");
        fs::write(&from, b"data").unwrap();
        let plan = Plan {
            operation: Operation::Copy {
                from: from.clone(),
                to: to.clone(),
            },
            steps: vec![Operation::Copy {
                from,
                to: to.clone(),
            }],
            conflicts: vec![Conflict {
                path: to.clone(),
                reason: ConflictReason::DestinationInsideSource,
            }],
        };

        let error = copy(&plan, noop(), &options(ConflictResolution::Skip)).unwrap_err();

        assert!(
            matches!(error, CoreError::Conflict { path, reason } if path == to && reason == ConflictReason::DestinationInsideSource)
        );
    }
}
