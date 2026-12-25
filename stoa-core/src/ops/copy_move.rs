use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use crate::api::{
    ApplyOptions, CancelHandle, ConflictReason, ConflictResolution, CoreError, CoreResult,
    Operation, OperationState, Plan, Progress, ProgressSink,
};
use crate::error::classify_io;

const BUFFER_SIZE: usize = 64 * 1024;
const PARTIAL_DIR_NAME: &str = ".stoa-partial";
const PAUSE_POLL_INTERVAL: Duration = Duration::from_millis(50);

static RSYNC_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

fn find_rsync() -> Option<&'static Path> {
    RSYNC_PATH
        .get_or_init(|| {
            let candidates = [
                Path::new("/usr/bin/rsync"),
                Path::new("/bin/rsync"),
                Path::new("/usr/local/bin/rsync"),
            ];
            for candidate in candidates {
                if candidate.is_file() {
                    return Some(candidate.to_path_buf());
                }
            }
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join("rsync"))
                    .find(|path| path.is_file())
            })
        })
        .as_deref()
}

fn trailing_slash(path: &Path) -> OsString {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    if !bytes.ends_with(b"/") {
        bytes.push(b'/');
    }
    OsString::from_vec(bytes)
}

/// Parses the byte counter from an `rsync --info=progress2` line under `LC_ALL=C`.
/// Supports both older plain integers (`1,234,567`) and rsync 3.5+ byte-suffixed
/// counters (`32,768B`, `20,971,520B`), falling back to the percentage token
/// scaled by `step_total` when present.
fn parse_rsync_progress_bytes(line: &str, step_total: u64) -> Option<u64> {
    let mut parts = line.split_whitespace();
    let first = parts.next()?;
    let trimmed = first.strip_suffix('B').unwrap_or(first);
    let mut value = 0u64;
    let mut saw_digit = false;
    let mut ok = true;
    for ch in trimmed.bytes() {
        match ch {
            b'0'..=b'9' => match value
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(ch - b'0')))
            {
                Some(next) => {
                    value = next;
                    saw_digit = true;
                }
                None => {
                    ok = false;
                    break;
                }
            },
            b',' => {}
            _ => {
                ok = false;
                break;
            }
        }
    }
    if ok && saw_digit {
        return Some(value);
    }
    if step_total > 0
        && let Some(pct_token) = parts.next()
        && let Some(pct_str) = pct_token.strip_suffix('%')
        && let Ok(pct) = pct_str.parse::<u64>()
    {
        return Some(step_total.saturating_mul(pct.min(100)) / 100);
    }
    None
}

struct ChildGuard {
    child: Child,
    stopped: bool,
    finished: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            stopped: false,
            finished: false,
        }
    }

    fn pid(&self) -> libc::pid_t {
        self.child.id() as libc::pid_t
    }

    fn pause(&mut self) {
        if !self.stopped && !self.finished {
            // SAFETY: pid belongs to our live child process.
            if unsafe { libc::kill(self.pid(), libc::SIGSTOP) } == 0 {
                self.stopped = true;
            }
        }
    }

    fn resume(&mut self) {
        if self.stopped && !self.finished {
            // SAFETY: pid belongs to our live child process.
            if unsafe { libc::kill(self.pid(), libc::SIGCONT) } == 0 {
                self.stopped = false;
            }
        }
    }

    fn terminate(&mut self) {
        if self.finished {
            return;
        }
        self.resume();
        // SAFETY: pid belongs to our live child process.
        unsafe {
            libc::kill(self.pid(), libc::SIGTERM);
        }
        for _ in 0..20 {
            if let Ok(Some(_)) = self.child.try_wait() {
                self.finished = true;
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.finished = true;
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.finished = true;
            self.stopped = false;
        }
        Ok(status)
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait()?;
        self.finished = true;
        self.stopped = false;
        Ok(status)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.terminate();
        }
    }
}

fn copy_with_rsync(
    rsync: &Path,
    from: &Path,
    to: &Path,
    step_base_done: u64,
    step_total: u64,
    overwrite: bool,
    reporter: &mut Reporter,
    cancel: &CancelHandle,
    pause: &CancelHandle,
) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(from).map_err(|error| classify_io(from, error))?;
    if metadata.file_type().is_symlink() {
        let mut created = Vec::new();
        let mut backups = Vec::new();
        let mut counter = 0u64;
        let outcome = copy_entry(
            from,
            to,
            overwrite,
            reporter,
            cancel,
            pause,
            &mut created,
            &mut backups,
            &mut counter,
        );
        if outcome.is_err() {
            for path in created.iter().rev() {
                let _ = remove_created(path);
            }
            for (backup, dest) in backups.iter().rev() {
                let _ = fs::rename(backup, dest);
            }
        } else {
            for (backup, _) in &backups {
                let _ = remove_created(backup);
            }
        }
        return outcome;
    }

    let is_dir = metadata.is_dir();
    if is_dir {
        fs::create_dir_all(to).map_err(|error| classify_io(to, error))?;
    } else if let Some(parent) = to.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| classify_io(parent, error))?;
    }

    let mut command = Command::new(rsync);
    command
        .env("LC_ALL", "C")
        .arg("-rlt")
        .arg("--protect-args")
        .arg("--partial")
        .arg(format!("--partial-dir={PARTIAL_DIR_NAME}"))
        .arg("--outbuf=N")
        .arg("--info=progress2")
        .arg("--no-inc-recursive")
        .arg("--");
    if is_dir {
        command.arg(trailing_slash(from)).arg(trailing_slash(to));
    } else {
        command.arg(from).arg(to);
    }

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| classify_io(rsync, error))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut guard = ChildGuard::new(child);

    let mut line_buf = Vec::with_capacity(256);
    let mut read_buf = [0u8; 4096];
    let mut stdout_open = stdout.is_some();
    let mut was_paused = false;

    reporter.running(to);

    loop {
        if cancel.load(Ordering::SeqCst) {
            guard.terminate();
            if is_dir {
                let _ = fs::remove_dir_all(to.join(PARTIAL_DIR_NAME));
            } else {
                let _ = fs::remove_dir_all(parent_of(to).join(PARTIAL_DIR_NAME));
            }
            return Err(CoreError::Cancelled);
        }

        let want_pause = pause.load(Ordering::SeqCst);
        if want_pause && !was_paused {
            guard.pause();
            was_paused = true;
            reporter.paused(to);
        } else if !want_pause && was_paused {
            guard.resume();
            was_paused = false;
            reporter.running(to);
        }

        if was_paused {
            thread::sleep(PAUSE_POLL_INTERVAL);
            continue;
        }

        if stdout_open && let Some(out) = stdout.as_mut() {
            let fd = out.as_raw_fd();
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: valid stack pollfd referencing our owned pipe fd.
            let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
            if ready > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0 {
                match out.read(&mut read_buf) {
                    Ok(0) => stdout_open = false,
                    Ok(n) => {
                        for &byte in &read_buf[..n] {
                            if byte == b'\r' || byte == b'\n' {
                                if !line_buf.is_empty() {
                                    if let Ok(line) = std::str::from_utf8(&line_buf)
                                        && let Some(bytes) =
                                            parse_rsync_progress_bytes(line, step_total)
                                    {
                                        let clamped = bytes.min(step_total);
                                        reporter.set_done(
                                            step_base_done.saturating_add(clamped),
                                            to,
                                        );
                                    }
                                    line_buf.clear();
                                }
                            } else if line_buf.len() < 1024 {
                                line_buf.push(byte);
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => stdout_open = false,
                }
            }
        } else {
            thread::sleep(PAUSE_POLL_INTERVAL);
        }

        if let Some(status) = guard.try_wait().map_err(|error| classify_io(rsync, error))? {
            if status.success() {
                reporter.set_done(step_base_done.saturating_add(step_total), to);
                // Clean empty partial dir left behind if any.
                let partial_dir = if is_dir {
                    to.join(PARTIAL_DIR_NAME)
                } else {
                    parent_of(to).join(PARTIAL_DIR_NAME)
                };
                let _ = fs::remove_dir(&partial_dir);
                return Ok(());
            }
            let mut err_text = String::new();
            if let Some(mut err_pipe) = stderr.take() {
                let _ = err_pipe.read_to_string(&mut err_text);
            }
            let detail = err_text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("rsync failed")
                .trim();
            if detail.to_ascii_lowercase().contains("permission denied") {
                return Err(CoreError::PermissionDenied(to.to_path_buf()));
            }
            return Err(CoreError::Invalid(format!(
                "rsync failed ({}): {detail}",
                status
            )));
        }

        if !stdout_open {
            let status = guard.wait().map_err(|error| classify_io(rsync, error))?;
            if status.success() {
                reporter.set_done(step_base_done.saturating_add(step_total), to);
                return Ok(());
            }
            let mut err_text = String::new();
            if let Some(mut err_pipe) = stderr.take() {
                let _ = err_pipe.read_to_string(&mut err_text);
            }
            let detail = err_text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("rsync failed")
                .trim();
            return Err(CoreError::Invalid(format!(
                "rsync failed ({}): {detail}",
                status
            )));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Copy,
    Move,
}

#[derive(Clone)]
enum Step {
    Transfer {
        from: PathBuf,
        to: PathBuf,
        overwrite: bool,
    },
    CreateDirectory {
        path: PathBuf,
        overwrite: bool,
    },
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

    fn paused(&mut self, path: &Path) {
        self.set_path(path);
        self.emit(OperationState::Paused);
    }

    fn set_done(&mut self, done: u64, path: &Path) {
        self.done = done.min(self.total);
        self.running(path);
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

fn wait_if_paused(
    pause: &CancelHandle,
    cancel: &CancelHandle,
    reporter: &mut Reporter,
    path: &Path,
) -> CoreResult<()> {
    let mut emitted = false;
    while pause.load(Ordering::SeqCst) {
        check_cancel(cancel)?;
        if !emitted {
            reporter.paused(path);
            emitted = true;
        }
        thread::sleep(PAUSE_POLL_INTERVAL);
    }
    if emitted {
        reporter.running(path);
    }
    Ok(())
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
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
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
    if from.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "invalid source: {}",
            from.display()
        )));
    }
    if to.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "invalid destination: {}",
            to.display()
        )));
    }
    let source = normalize(from);
    let destination = normalize(to);
    if !source.as_os_str().is_empty() && destination.starts_with(&source) && destination != source {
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
) -> CoreResult<Option<Step>> {
    check_cancel(cancel)?;
    validate_transfer(from, to)?;
    if !path_exists(from)? {
        return Err(CoreError::NotFound(from.to_path_buf()));
    }
    if !path_exists(to)? {
        return Ok(Some(Step::Transfer {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            overwrite: false,
        }));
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
            Ok(Some(Step::Transfer {
                from: from.to_path_buf(),
                to: to.to_path_buf(),
                overwrite: true,
            }))
        }
        ConflictResolution::Rename => {
            let renamed = renamed_path(to)?;
            Ok(Some(Step::Transfer {
                from: from.to_path_buf(),
                to: renamed,
                overwrite: false,
            }))
        }
    }
}

fn resolve_directory(
    path: &Path,
    resolution: ConflictResolution,
    cancel: &CancelHandle,
) -> CoreResult<Option<Step>> {
    check_cancel(cancel)?;
    if path.file_name().is_none() {
        return Err(CoreError::Invalid(format!(
            "invalid destination: {}",
            path.display()
        )));
    }
    if !path_exists(path)? {
        return Ok(Some(Step::CreateDirectory {
            path: path.to_path_buf(),
            overwrite: false,
        }));
    }
    match resolution {
        ConflictResolution::Skip => Ok(None),
        ConflictResolution::Overwrite => Ok(Some(Step::CreateDirectory {
            path: path.to_path_buf(),
            overwrite: true,
        })),
        ConflictResolution::Rename => Ok(Some(Step::CreateDirectory {
            path: renamed_path(path)?,
            overwrite: false,
        })),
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
                overwrite: false,
            }),
            (Mode::Copy, Operation::CreateFolder { path })
            | (Mode::Move, Operation::CreateFolder { path }) => {
                steps.push(Step::CreateDirectory {
                    path: path.clone(),
                    overwrite: false,
                });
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
        Step::CreateDirectory { path, .. } => path,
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
    pause: &CancelHandle,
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
        wait_if_paused(pause, cancel, reporter, to)?;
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
    target
        .sync_all()
        .map_err(|error| classify_io(temp, error))?;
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

/// Commit a fully prepared temporary entry. The old destination is moved to a
/// sibling backup before the replacement is renamed in, so a failed rename can
/// put the old entry back. Backups are returned through `backups` and are
/// removed after the whole operation succeeds (or restored on failure).
fn commit_temp(
    temp: &Path,
    to: &Path,
    overwrite: bool,
    cancel: &CancelHandle,
    created: &mut Vec<PathBuf>,
    backups: &mut Vec<(PathBuf, PathBuf)>,
    counter: &mut u64,
) -> CoreResult<()> {
    check_cancel(cancel)?;
    if path_exists(to)? {
        if !overwrite {
            return Err(CoreError::AlreadyExists(to.to_path_buf()));
        }
        check_cancel(cancel)?;
        let backup = temp_path(parent_of(to), counter)?;
        fs::rename(to, &backup).map_err(|error| classify_io(to, error))?;
        match fs::rename(temp, to) {
            Ok(()) => {
                backups.push((backup, to.to_path_buf()));
                created.push(to.to_path_buf());
                return Ok(());
            }
            Err(error) => {
                let _ = fs::rename(&backup, to);
                return Err(classify_io(to, error));
            }
        }
    }
    check_cancel(cancel)?;
    if overwrite {
        fs::rename(temp, to).map_err(|error| classify_io(to, error))?;
    } else {
        rename_no_clobber(temp, to).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                CoreError::AlreadyExists(to.to_path_buf())
            } else {
                classify_io(to, error)
            }
        })?;
    }
    created.push(to.to_path_buf());
    Ok(())
}

/// Move a source entry into place. A requested overwrite moves the old
/// destination to a sibling backup first, so a failed rename can put it back.
fn rename_into_place(
    from: &Path,
    to: &Path,
    overwrite: bool,
    backups: &mut Vec<(PathBuf, PathBuf)>,
    counter: &mut u64,
) -> CoreResult<()> {
    if path_exists(to)? {
        if !overwrite {
            return Err(CoreError::AlreadyExists(to.to_path_buf()));
        }
        if same_file(from, to)? {
            return Err(CoreError::Conflict {
                path: to.to_path_buf(),
                reason: ConflictReason::SameFile,
            });
        }
        let backup = temp_path(parent_of(to), counter)?;
        fs::rename(to, &backup).map_err(|error| classify_io(to, error))?;
        match fs::rename(from, to) {
            Ok(()) => {
                backups.push((backup, to.to_path_buf()));
                return Ok(());
            }
            Err(error) => {
                let _ = fs::rename(&backup, to);
                return Err(map_rename_error(from, to, error));
            }
        }
    }
    if overwrite {
        fs::rename(from, to).map_err(|error| map_rename_error(from, to, error))
    } else {
        rename_no_clobber(from, to).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                CoreError::AlreadyExists(to.to_path_buf())
            } else {
                map_rename_error(from, to, error)
            }
        })
    }
}

fn create_directory_step(
    path: &Path,
    overwrite: bool,
    cancel: &CancelHandle,
    created: &mut Vec<PathBuf>,
    backups: &mut Vec<(PathBuf, PathBuf)>,
    counter: &mut u64,
) -> CoreResult<()> {
    check_cancel(cancel)?;
    if path_exists(path)? {
        if !overwrite {
            return Err(CoreError::AlreadyExists(path.to_path_buf()));
        }
        let temp = temp_path(parent_of(path), counter)?;
        created.push(temp.clone());
        fs::create_dir(&temp).map_err(|error| classify_io(&temp, error))?;
        commit_temp(&temp, path, overwrite, cancel, created, backups, counter)?;
    } else {
        fs::create_dir(path).map_err(|error| classify_io(path, error))?;
        created.push(path.to_path_buf());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn copy_entry(
    from: &Path,
    to: &Path,
    overwrite: bool,
    reporter: &mut Reporter,
    cancel: &CancelHandle,
    pause: &CancelHandle,
    created: &mut Vec<PathBuf>,
    backups: &mut Vec<(PathBuf, PathBuf)>,
    counter: &mut u64,
) -> CoreResult<()> {
    check_cancel(cancel)?;
    wait_if_paused(pause, cancel, reporter, to)?;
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
        commit_temp(&temp, to, overwrite, cancel, created, backups, counter)?;
        reporter.add(0, to);
        return Ok(());
    }
    if metadata.is_file() {
        let temp = temp_path(parent_of(to), counter)?;
        created.push(temp.clone());
        reporter.running(to);
        copy_file(from, to, &temp, reporter, cancel, pause)?;
        commit_temp(&temp, to, overwrite, cancel, created, backups, counter)?;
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
                false,
                reporter,
                cancel,
                pause,
                created,
                backups,
                counter,
            )?;
        }
        commit_temp(&temp, to, overwrite, cancel, created, backups, counter)?;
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

/// Atomically rename without replacing an existing destination.
///
/// A plain `rename` after checking `to` is a TOCTOU race: another process can
/// create the destination between the check and the commit. Linux's
/// `RENAME_NOREPLACE` closes that window, so a no-overwrite operation can never
/// silently clobber a file that appeared after planning.
#[cfg(target_os = "linux")]
fn rename_no_clobber(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;

    fn c_path(path: &Path) -> std::io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))
    }

    let from = c_path(from)?;
    let to = c_path(to)?;
    // SAFETY: both pointers are NUL-terminated C strings that stay alive for
    // the duration of the syscall; flags are the kernel's RENAME_NOREPLACE.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn execute_copy(
    steps: &[Step],
    sizes: &[u64],
    reporter: &mut Reporter,
    cancel: &CancelHandle,
    pause: &CancelHandle,
) -> CoreResult<Vec<Operation>> {
    let mut created = Vec::new();
    let mut backups = Vec::new();
    let mut counter = 0u64;
    let mut inverses = Vec::with_capacity(steps.len());
    let mut any_overwrite = false;
    let mut base_done = 0u64;
    let rsync = find_rsync();
    let outcome = (|| -> CoreResult<()> {
        for (step, &step_size) in steps.iter().zip(sizes.iter()) {
            check_cancel(cancel)?;
            wait_if_paused(pause, cancel, reporter, step_path(step))?;
            match step {
                Step::Transfer {
                    from,
                    to,
                    overwrite,
                } => {
                    any_overwrite |= *overwrite;
                    if let Some(rsync_bin) = rsync {
                        copy_with_rsync(
                            rsync_bin,
                            from,
                            to,
                            base_done,
                            step_size,
                            *overwrite,
                            reporter,
                            cancel,
                            pause,
                        )?;
                    } else {
                        copy_entry(
                            from,
                            to,
                            *overwrite,
                            reporter,
                            cancel,
                            pause,
                            &mut created,
                            &mut backups,
                            &mut counter,
                        )?;
                    }
                    base_done = base_done.saturating_add(step_size);
                    inverses.push(Operation::Delete {
                        paths: vec![to.clone()],
                    });
                }
                Step::CreateDirectory { path, overwrite } => {
                    any_overwrite |= *overwrite;
                    create_directory_step(
                        path,
                        *overwrite,
                        cancel,
                        &mut created,
                        &mut backups,
                        &mut counter,
                    )?;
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
        for (backup, to) in backups.iter().rev() {
            let _ = fs::rename(backup, to);
        }
    } else {
        for (backup, _) in &backups {
            let _ = remove_created(backup);
        }
    }
    outcome?;
    if any_overwrite {
        inverses.clear();
    }
    Ok(inverses)
}

fn execute_move(
    steps: &[Step],
    sizes: &[u64],
    reporter: &mut Reporter,
    cancel: &CancelHandle,
    pause: &CancelHandle,
) -> CoreResult<Vec<Operation>> {
    let mut applied = Vec::with_capacity(steps.len());
    let mut created_directories = Vec::new();
    let mut backups = Vec::new();
    let mut counter = 0u64;
    let mut inverses = Vec::with_capacity(steps.len());
    let mut any_overwrite = false;
    let outcome = (|| -> CoreResult<()> {
        for (step, size) in steps.iter().zip(sizes.iter()) {
            check_cancel(cancel)?;
            wait_if_paused(pause, cancel, reporter, step_path(step))?;
            match step {
                Step::Transfer {
                    from,
                    to,
                    overwrite,
                } => {
                    any_overwrite |= *overwrite;
                    reporter.running(to);
                    rename_into_place(from, to, *overwrite, &mut backups, &mut counter)?;
                    check_cancel(cancel)?;
                    applied.push((from.clone(), to.clone()));
                    reporter.add(*size, to);
                    inverses.push(Operation::Move {
                        from: to.clone(),
                        to: from.clone(),
                    });
                }
                Step::CreateDirectory { path, overwrite } => {
                    any_overwrite |= *overwrite;
                    create_directory_step(
                        path,
                        *overwrite,
                        cancel,
                        &mut created_directories,
                        &mut backups,
                        &mut counter,
                    )?;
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
        for (backup, to) in backups.iter().rev() {
            let _ = fs::rename(backup, to);
        }
    } else {
        for (backup, _) in &backups {
            let _ = remove_created(backup);
        }
    }
    outcome?;
    if any_overwrite {
        inverses.clear();
    }
    Ok(inverses)
}

fn existing_ancestor(path: &Path) -> Option<&Path> {
    let mut current = Some(path);
    while let Some(dir) = current {
        if !dir.as_os_str().is_empty() && dir.exists() {
            return Some(dir);
        }
        current = dir.parent();
    }
    None
}

fn available_space_for(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;

    let anchor = existing_ancestor(path)?;
    let dev = fs::symlink_metadata(anchor).ok()?.dev();
    let c_path = CString::new(anchor.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is NUL-terminated and valid for the syscall duration;
    // `stat` is a plain C struct initialized to zeroes before `statvfs`.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let block_size = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let available = (stat.f_bavail as u64).saturating_mul(block_size);
    Some((dev, available))
}

fn format_bytes_short(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Computes bytes already occupying the destination mount for a resumed or
/// overwriting transfer so the free-space check does not double-count them.
fn existing_reusable_bytes(from: &Path, to: &Path, overwrite: bool, cancel: &CancelHandle) -> u64 {
    let mut reusable = 0u64;
    if overwrite && path_exists(to).unwrap_or(false) {
        reusable = reusable.saturating_add(measure(to, cancel).unwrap_or(0));
    }
    if let Some(name) = to.file_name() {
        let partial = parent_of(to).join(PARTIAL_DIR_NAME).join(name);
        if path_exists(&partial).unwrap_or(false) {
            reusable = reusable.saturating_add(measure(&partial, cancel).unwrap_or(0));
        }
    }
    // For directories where `to` was not already counted above, include any
    // existing partial directory inside `to`.
    if !overwrite
        && from.is_dir()
        && let partial_dir = to.join(PARTIAL_DIR_NAME)
        && path_exists(&partial_dir).unwrap_or(false)
    {
        reusable = reusable.saturating_add(measure(&partial_dir, cancel).unwrap_or(0));
    }
    reusable
}

fn check_free_space(steps: &[Step], sizes: &[u64], cancel: &CancelHandle) -> CoreResult<()> {
    let mut by_device: Vec<(u64, u64, u64, PathBuf)> = Vec::new();
    for (step, &size) in steps.iter().zip(sizes.iter()) {
        check_cancel(cancel)?;
        let Step::Transfer {
            from,
            to,
            overwrite,
        } = step
        else {
            continue;
        };
        if size == 0 {
            continue;
        }
        let reusable = existing_reusable_bytes(from, to, *overwrite, cancel);
        let needed = size.saturating_sub(reusable);
        if needed == 0 {
            continue;
        }
        let Some((dev, available)) = available_space_for(to) else {
            continue;
        };
        if let Some(entry) = by_device.iter_mut().find(|entry| entry.0 == dev) {
            entry.1 = entry.1.saturating_add(needed);
            entry.2 = available;
        } else {
            by_device.push((dev, needed, available, parent_of(to).to_path_buf()));
        }
    }
    for (_, needed, available, dest) in by_device {
        if needed > available {
            return Err(CoreError::Invalid(format!(
                "Not enough free space on {}: need {}, available {}",
                dest.display(),
                format_bytes_short(needed),
                format_bytes_short(available),
            )));
        }
    }
    Ok(())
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
        let outcome = match &step {
            Step::Transfer { from, to, .. } => {
                resolve_transfer(from, to, options.resolution, &options.cancel)
            }
            Step::CreateDirectory { path, .. } => {
                resolve_directory(path, options.resolution, &options.cancel)
            }
        };
        match outcome {
            Ok(Some(step)) => resolved.push(step),
            Ok(None) => skipped.push(step_path(&step).to_path_buf()),
            Err(error) => {
                if is_cancelled(&error) {
                    reporter.cancelled();
                }
                return Err(error);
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
    if mode == Mode::Copy
        && let Err(error) = check_free_space(&resolved, &sizes, &options.cancel)
    {
        if is_cancelled(&error) {
            reporter.cancelled();
        }
        return Err(error);
    }
    if let Some(step) = resolved.first() {
        reporter.running(step_path(step));
    }
    let outcome = match mode {
        Mode::Copy => execute_copy(
            &resolved,
            &sizes,
            &mut reporter,
            &options.cancel,
            &options.pause,
        ),
        Mode::Move => execute_move(
            &resolved,
            &sizes,
            &mut reporter,
            &options.cancel,
            &options.pause,
        ),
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
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;

    use super::{
        CancelHandle, Reporter, Step, commit_temp, copy, execute_copy, map_rename_error, move_,
        remove_created,
    };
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
            pause: handle(),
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

        let inverses = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Overwrite),
        )
        .unwrap();

        assert_eq!(fs::read(to).unwrap(), b"new");
        assert!(inverses.is_empty());
        assert_no_temps(directory.path());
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

        let inverses = move_(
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
        assert!(inverses.is_empty());
        assert_no_temps(directory.path());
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

    fn assert_no_temps(directory: &Path) {
        let leftovers: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".stoa-copy-")
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover temps: {leftovers:?}");
    }

    #[test]
    fn malformed_source_and_destination_paths_are_rejected() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("source.bin"), b"data").unwrap();

        for (from, to) in [
            (PathBuf::new(), directory.path().join("dest.bin")),
            (directory.path().join("source.bin"), PathBuf::new()),
            (directory.path().join("source.bin"), PathBuf::from("/")),
            (
                directory.path().join(".."),
                directory.path().join("dest.bin"),
            ),
        ] {
            let error = copy(
                &plan_for(Operation::Copy {
                    from: from.clone(),
                    to: to.clone(),
                }),
                noop(),
                &options(ConflictResolution::Skip),
            )
            .unwrap_err();
            assert!(
                matches!(error, CoreError::Invalid(_)),
                "expected Invalid for {from:?} -> {to:?}, got {error:?}"
            );
        }
        assert_no_temps(directory.path());
    }

    #[test]
    fn missing_source_at_apply_time_is_typed_and_creates_nothing() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("missing.bin");
        let to = directory.path().join("dest.bin");

        let error = copy(
            &plan_for(Operation::Copy {
                from: from.clone(),
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Skip),
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::NotFound(path) if path == from));
        assert!(!to.exists());
        assert_no_temps(directory.path());
    }

    #[test]
    fn move_reports_missing_source_at_apply_time() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("missing.bin");
        let to = directory.path().join("dest.bin");

        let error = move_(
            &plan_for(Operation::Move {
                from: from.clone(),
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Skip),
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::NotFound(path) if path == from));
        assert!(!to.exists());
    }

    #[test]
    fn overwrite_destination_survives_cancellation_mid_copy() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("dest.bin");
        fs::write(&from, vec![9u8; 512 * 1024]).unwrap();
        fs::write(&to, b"old").unwrap();
        let cancel = handle();
        let sink = recording_sink(Arc::new(Mutex::new(Vec::new())), cancel.clone());
        let mut configuration = options(ConflictResolution::Overwrite);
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
        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert_no_temps(directory.path());
    }

    #[test]
    fn overwrite_replaces_nonempty_directory_only_at_commit() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source");
        let to = directory.path().join("dest");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("new.txt"), b"new").unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(to.join("old.txt"), b"old").unwrap();

        let inverses = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Overwrite),
        )
        .unwrap();

        assert_eq!(fs::read(to.join("new.txt")).unwrap(), b"new");
        assert!(!to.join("old.txt").exists());
        assert!(inverses.is_empty());
        assert_no_temps(directory.path());
    }

    #[test]
    fn failed_overwrite_commit_restores_old_destination() {
        let directory = tempdir().unwrap();
        let to = directory.path().join("dest.bin");
        fs::write(&to, b"old").unwrap();
        let missing_temp = directory.path().join("missing.tmp");
        let mut created = Vec::new();
        let mut backups = Vec::new();
        let mut counter = 0;

        let error = commit_temp(
            &missing_temp,
            &to,
            true,
            &handle(),
            &mut created,
            &mut backups,
            &mut counter,
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::NotFound(_)));
        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert!(backups.is_empty());
        assert_no_temps(directory.path());
    }

    #[test]
    fn failed_later_step_restores_overwritten_destination() {
        let directory = tempdir().unwrap();
        let first_from = directory.path().join("first.new");
        let first_to = directory.path().join("first.txt");
        fs::write(&first_from, b"new").unwrap();
        fs::write(&first_to, b"old").unwrap();
        let steps = vec![
            Step::Transfer {
                from: first_from,
                to: first_to.clone(),
                overwrite: true,
            },
            Step::Transfer {
                from: directory.path().join("missing.bin"),
                to: directory.path().join("second.txt"),
                overwrite: false,
            },
        ];
        let mut reporter = Reporter::new(noop());

        let error = execute_copy(&steps, &mut reporter, &handle()).unwrap_err();

        assert!(matches!(error, CoreError::NotFound(_)));
        assert_eq!(fs::read(&first_to).unwrap(), b"old");
        assert_no_temps(directory.path());
    }

    #[test]
    fn unsupported_source_type_cleans_up_partial_directory_copy() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source");
        let to = directory.path().join("dest");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("first.txt"), b"first").unwrap();
        let socket = from.join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();

        let error = copy(
            &plan_for(Operation::Copy {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Skip),
        )
        .unwrap_err();

        assert!(matches!(error, CoreError::Invalid(_)));
        assert!(!to.exists());
        assert_no_temps(directory.path());
    }

    #[test]
    fn move_overwrite_rejects_same_file() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("dest.bin");
        fs::write(&from, b"data").unwrap();
        fs::hard_link(&from, &to).unwrap();

        let error = move_(
            &plan_for(Operation::Move {
                from,
                to: to.clone(),
            }),
            noop(),
            &options(ConflictResolution::Overwrite),
        )
        .unwrap_err();

        assert!(
            matches!(error, CoreError::Conflict { path, reason } if path == to && reason == ConflictReason::SameFile)
        );
        assert_eq!(fs::read(&to).unwrap(), b"data");
    }

    #[test]
    fn cross_device_plan_conflict_is_rejected_before_any_copy() {
        let directory = tempdir().unwrap();
        let from = directory.path().join("source.bin");
        let to = directory.path().join("dest.bin");
        fs::write(&from, b"data").unwrap();
        let mut plan = plan_for(Operation::Move {
            from,
            to: to.clone(),
        });
        plan.conflicts.push(Conflict {
            path: to.clone(),
            reason: ConflictReason::CrossDevice,
        });

        let error = move_(&plan, noop(), &options(ConflictResolution::Skip)).unwrap_err();

        assert!(matches!(error, CoreError::CrossDevice(path) if path == to));
        assert!(!to.exists());
    }

    #[test]
    fn parses_rsync_35_and_legacy_progress2_lines() {
        assert_eq!(
            super::parse_rsync_progress_bytes(
                "         32,768B   0%       0B/s    0:00:00",
                1_000_000,
            ),
            Some(32_768)
        );
        assert_eq!(
            super::parse_rsync_progress_bytes(
                "     20,971,520B 100%    722MB/s    0:00:00 (xfr#1, to-chk=0/1)",
                20_971_520,
            ),
            Some(20_971_520)
        );
        assert_eq!(
            super::parse_rsync_progress_bytes(
                "  1,234,567  42%   56.78MB/s    0:00:12 (xfr#1, to-chk=3/10)",
                3_000_000,
            ),
            Some(1_234_567)
        );
        assert_eq!(
            super::parse_rsync_progress_bytes(
                "      1.23G  42%   56.78MB/s    0:00:12",
                1_000,
            ),
            Some(420)
        );
    }

    #[test]
    fn free_space_check_accounts_for_existing_and_partial_bytes() {
        let dir = tempdir().unwrap();
        let from = dir.path().join("big.bin");
        let to = dir.path().join("copy.bin");
        let partial_dir = dir.path().join(super::PARTIAL_DIR_NAME);
        fs::create_dir_all(&partial_dir).unwrap();
        fs::write(&from, vec![1u8; 1024]).unwrap();
        fs::write(partial_dir.join("copy.bin"), vec![1u8; 600]).unwrap();
        let cancel = handle();

        assert_eq!(
            super::existing_reusable_bytes(&from, &to, false, &cancel),
            600
        );
        fs::write(&to, vec![1u8; 400]).unwrap();
        assert_eq!(
            super::existing_reusable_bytes(&from, &to, true, &cancel),
            1000
        );
        assert!(super::available_space_for(&to).is_some());
    }
}
