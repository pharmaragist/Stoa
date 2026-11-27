use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::api::{
    ConflictReason, CoreError, CoreResult, Operation, OperationState, Plan, Progress, ProgressSink,
};
use crate::error::classify_io;

use super::CancelFlag;

const BUFFER_SIZE: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Copy,
    Move,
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

fn check_cancel(cancel: &CancelFlag) -> CoreResult<()> {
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

fn validate_step(from: &Path, to: &Path) -> CoreResult<()> {
    if !path_exists(from)? {
        return Err(CoreError::NotFound(from.to_path_buf()));
    }
    if path_exists(to)? {
        return Err(CoreError::AlreadyExists(to.to_path_buf()));
    }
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

fn collect_steps(plan: &Plan, mode: Mode) -> CoreResult<Vec<(PathBuf, PathBuf)>> {
    if let Some(conflict) = plan.conflicts.first() {
        return match conflict.reason {
            ConflictReason::CrossDevice => Err(CoreError::CrossDevice(conflict.path.clone())),
            _ => Err(CoreError::Conflict {
                path: conflict.path.clone(),
                reason: conflict.reason,
            }),
        };
    }
    let operation_matches = match mode {
        Mode::Copy => matches!(plan.operation, Operation::Copy { .. }),
        Mode::Move => matches!(plan.operation, Operation::Move { .. }),
    };
    if !operation_matches {
        return Err(CoreError::Invalid("operation kind mismatch".into()));
    }
    let mut steps = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        match (mode, step) {
            (Mode::Copy, Operation::Copy { from, to })
            | (Mode::Move, Operation::Move { from, to }) => {
                steps.push((from.clone(), to.clone()));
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

fn measure(path: &Path, cancel: &CancelFlag) -> CoreResult<u64> {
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

fn hash_file(path: &Path, cancel: &CancelFlag) -> CoreResult<blake3::Hash> {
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
    cancel: &CancelFlag,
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
    cancel: &CancelFlag,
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
    steps: &[(PathBuf, PathBuf)],
    reporter: &mut Reporter,
    cancel: &CancelFlag,
) -> CoreResult<Vec<Operation>> {
    let mut created = Vec::new();
    let mut counter = 0u64;
    let mut inverses = Vec::with_capacity(steps.len());
    let outcome = (|| -> CoreResult<()> {
        for (from, to) in steps {
            check_cancel(cancel)?;
            copy_entry(from, to, reporter, cancel, &mut created, &mut counter)?;
            inverses.push(Operation::Delete {
                paths: vec![to.clone()],
            });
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
    steps: &[(PathBuf, PathBuf)],
    sizes: &[u64],
    reporter: &mut Reporter,
    cancel: &CancelFlag,
) -> CoreResult<Vec<Operation>> {
    let mut applied = Vec::with_capacity(steps.len());
    let mut inverses = Vec::with_capacity(steps.len());
    let outcome = (|| -> CoreResult<()> {
        for ((from, to), size) in steps.iter().zip(sizes.iter()) {
            check_cancel(cancel)?;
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
        Ok(())
    })();
    if outcome.is_err() {
        for (from, to) in applied.iter().rev() {
            let _ = fs::rename(to, from);
        }
    }
    outcome?;
    Ok(inverses)
}

fn execute(
    plan: &Plan,
    progress: ProgressSink,
    cancel: CancelFlag,
    mode: Mode,
) -> CoreResult<Vec<Operation>> {
    let steps = collect_steps(plan, mode)?;
    let mut reporter = Reporter::new(progress);
    if let Some((_, to)) = steps.first() {
        reporter.set_path(to);
    }
    if check_cancel(&cancel).is_err() {
        reporter.cancelled();
        return Err(CoreError::Cancelled);
    }
    for (from, to) in &steps {
        validate_step(from, to)?;
    }
    let mut sizes = Vec::with_capacity(steps.len());
    for (from, _) in &steps {
        match measure(from, &cancel) {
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
    if let Some((_, to)) = steps.first() {
        reporter.running(to);
    }
    let outcome = match mode {
        Mode::Copy => execute_copy(&steps, &mut reporter, &cancel),
        Mode::Move => execute_move(&steps, &sizes, &mut reporter, &cancel),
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

pub fn copy(plan: &Plan, progress: ProgressSink, cancel: CancelFlag) -> CoreResult<Vec<Operation>> {
    execute(plan, progress, cancel, Mode::Copy)
}

pub fn move_(
    plan: &Plan,
    progress: ProgressSink,
    cancel: CancelFlag,
) -> CoreResult<Vec<Operation>> {
    execute(plan, progress, cancel, Mode::Move)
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

    use super::{CancelFlag, copy, map_rename_error, move_, remove_created};
    use crate::api::{CoreError, Operation, OperationState, Plan, Progress, ProgressSink};

    fn plan_for(operation: Operation) -> Plan {
        Plan {
            operation: operation.clone(),
            steps: vec![operation],
            conflicts: Vec::new(),
        }
    }

    fn flag() -> CancelFlag {
        Arc::new(AtomicBool::new(false))
    }

    fn noop() -> ProgressSink {
        Arc::new(|_| {})
    }

    fn recording_sink(events: Arc<Mutex<Vec<Progress>>>, cancel: CancelFlag) -> ProgressSink {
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
            flag(),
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
    fn copy_refuses_existing_destination() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        let error = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            flag(),
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::AlreadyExists(path) if path == to));
        assert_eq!(fs::read(to).unwrap(), b"old");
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
            flag(),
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
        let cancel = flag();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = recording_sink(events.clone(), cancel.clone());

        let error = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            sink,
            cancel,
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
            flag(),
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
    fn move_refuses_existing_destination() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();

        let error = move_(
            &plan_for(Operation::Move {
                from: from.clone(),
                to: to.clone(),
            }),
            noop(),
            flag(),
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::AlreadyExists(path) if path == to));
        assert!(from.exists());
        assert_eq!(fs::read(to).unwrap(), b"old");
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
    fn copy_reports_conflict_from_plan() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("destination.bin");
        fs::write(&from, b"data").unwrap();
        let plan = Plan {
            operation: Operation::Copy {
                from,
                to: to.clone(),
            },
            steps: Vec::new(),
            conflicts: vec![crate::api::Conflict {
                path: to.clone(),
                reason: crate::api::ConflictReason::Exists,
            }],
        };

        let error = copy(&plan, noop(), flag()).unwrap_err();

        assert!(
            matches!(error, CoreError::Conflict { path, reason } if path == to && reason == crate::api::ConflictReason::Exists)
        );
    }
}
