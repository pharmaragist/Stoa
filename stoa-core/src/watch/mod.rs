use std::collections::{HashMap, hash_map::Entry};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{Event, EventKind, ModifyKind, RenameMode};
use notify::{Config, ErrorKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::api::{Change, ChangeKind, CoreError, CoreResult, WatchSink};

/// Quiet period before a notify burst is flushed. This is a one-shot deadline
/// armed by an event, not a poll interval.
const DEBOUNCE: Duration = Duration::from_millis(50);
/// Longest time a continuously busy directory can stay unflushed.
const MAX_BURST: Duration = Duration::from_millis(250);

enum Signal {
    Event(notify::Result<Event>),
    /// Explicit timer signal sent once per armed deadline by the debounce thread.
    Timer,
    Stop,
}

#[derive(Default)]
struct DeadlineState {
    at: Option<Instant>,
    stop: bool,
}

type Deadline = Arc<(Mutex<DeadlineState>, Condvar)>;

pub struct WatchGuard {
    control: Option<Sender<Signal>>,
    thread: Option<JoinHandle<()>>,
    deadline: Deadline,
    timer_thread: Option<JoinHandle<()>>,
}

fn watch_error(path: &Path, error: notify::Error) -> CoreError {
    match error.kind {
        ErrorKind::Io(io_error) => crate::error::classify_io(path, io_error),
        ErrorKind::PathNotFound => CoreError::NotFound(path.to_path_buf()),
        other => CoreError::Invalid(format!("watch failed: {other:?}")),
    }
}

fn rank(kind: ChangeKind) -> u8 {
    match kind {
        ChangeKind::Modified => 0,
        ChangeKind::Created => 1,
        ChangeKind::Renamed => 2,
        ChangeKind::Removed => 3,
    }
}

fn track(pending: &mut HashMap<PathBuf, ChangeKind>, path: PathBuf, kind: ChangeKind) {
    match pending.entry(path) {
        Entry::Occupied(mut entry) => {
            if rank(*entry.get()) < rank(kind) {
                *entry.get_mut() = kind;
            }
        }
        Entry::Vacant(entry) => {
            entry.insert(kind);
        }
    }
}

fn record(pending: &mut HashMap<PathBuf, ChangeKind>, event: Event) -> bool {
    let paths = event.paths;
    let relevant = !matches!(&event.kind, EventKind::Access(_) | EventKind::Other);
    match event.kind {
        EventKind::Create(_) => {
            for path in paths {
                track(pending, path, ChangeKind::Created);
            }
        }
        EventKind::Remove(_) => {
            for path in paths {
                track(pending, path, ChangeKind::Removed);
            }
        }
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => {
                if let Some(path) = paths.into_iter().next() {
                    track(pending, path, ChangeKind::Removed);
                }
            }
            RenameMode::Both => {
                let mut paths = paths.into_iter();
                if let Some(from) = paths.next() {
                    track(pending, from, ChangeKind::Removed);
                }
                if let Some(to) = paths.next() {
                    track(pending, to, ChangeKind::Renamed);
                }
            }
            _ => {
                for path in paths {
                    track(pending, path, ChangeKind::Renamed);
                }
            }
        },
        EventKind::Modify(_) | EventKind::Any => {
            for path in paths {
                track(pending, path, ChangeKind::Modified);
            }
        }
        EventKind::Access(_) | EventKind::Other => {}
    }
    relevant
}

fn flush(pending: &mut HashMap<PathBuf, ChangeKind>, sink: &WatchSink) {
    if pending.is_empty() {
        return;
    }
    let mut changes: Vec<Change> = pending
        .drain()
        .map(|(path, kind)| Change { path, kind })
        .collect();
    // Drained keys are unique, so stability carries no meaning here.
    changes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    for change in changes {
        sink(change);
    }
}

/// Effective deadline for the current burst: quiet period, capped by MAX_BURST.
fn expiry(first_at: Option<Instant>, last_at: Option<Instant>) -> Option<Instant> {
    match (first_at, last_at) {
        (Some(first), Some(last)) => Some((last + DEBOUNCE).min(first + MAX_BURST)),
        _ => None,
    }
}

fn arm(deadline: &Deadline, at: Instant) {
    let (lock, wake) = &**deadline;
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.at = Some(at);
    drop(state);
    wake.notify_all();
}

fn stop_timer(deadline: &Deadline) {
    let (lock, wake) = &**deadline;
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.stop = true;
    drop(state);
    wake.notify_all();
}

/// One-shot debounce thread. It waits on a condvar for a new deadline and
/// sends a single `Signal::Timer` when that deadline elapses; it never polls
/// the watch channel.
fn timer_loop(deadline: Deadline, signal: Sender<Signal>) {
    let (lock, wake) = &*deadline;
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        if state.stop {
            return;
        }
        let Some(at) = state.at else {
            state = wake
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            continue;
        };
        let now = Instant::now();
        if now >= at {
            // Fire once per armed deadline. If a newer event moved the burst
            // deadline out, the watch thread arms the timer again.
            state.at = None;
            drop(state);
            if signal.send(Signal::Timer).is_err() {
                return;
            }
            state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        } else {
            let (next, _) = wake
                .wait_timeout(state, at - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }
}

fn run(
    _watcher: RecommendedWatcher,
    receiver: Receiver<Signal>,
    deadline: Deadline,
    sink: WatchSink,
) {
    let mut pending: HashMap<PathBuf, ChangeKind> = HashMap::new();
    let mut first_at: Option<Instant> = None;
    let mut last_at: Option<Instant> = None;

    loop {
        // Block on real signals only: notify events, the one-shot timer, or stop.
        let signal = match receiver.recv() {
            Ok(signal) => signal,
            Err(mpsc::RecvError) => {
                flush(&mut pending, &sink);
                break;
            }
        };
        match signal {
            Signal::Stop => {
                flush(&mut pending, &sink);
                break;
            }
            Signal::Event(Ok(event)) => {
                let received_at = Instant::now();
                if record(&mut pending, event) {
                    first_at.get_or_insert(received_at);
                    last_at = Some(received_at);
                    if let Some(at) = expiry(first_at, last_at) {
                        arm(&deadline, at);
                    }
                }
            }
            Signal::Event(Err(_)) => {}
            Signal::Timer => {
                let Some(at) = expiry(first_at, last_at) else {
                    continue;
                };
                if Instant::now() >= at {
                    flush(&mut pending, &sink);
                    first_at = None;
                    last_at = None;
                } else {
                    arm(&deadline, at);
                }
            }
        }
    }
}

pub fn watch(path: &Path, sink: WatchSink) -> CoreResult<WatchGuard> {
    let (control, receiver) = mpsc::channel::<Signal>();
    let handler = {
        let control = control.clone();
        move |result: notify::Result<Event>| {
            let _ = control.send(Signal::Event(result));
        }
    };
    let mut watcher =
        RecommendedWatcher::new(handler, Config::default().with_follow_symlinks(false))
            .map_err(|error| watch_error(path, error))?;
    watcher
        .watch(path, RecursiveMode::NonRecursive)
        .map_err(|error| watch_error(path, error))?;

    let deadline: Deadline = Arc::new((Mutex::new(DeadlineState::default()), Condvar::new()));
    let timer_deadline = Arc::clone(&deadline);
    let timer_signal = control.clone();
    let timer_thread = thread::Builder::new()
        .name("stoa-watch-timer".to_owned())
        .spawn(move || timer_loop(timer_deadline, timer_signal))
        .map_err(|error| CoreError::Invalid(format!("watch timer thread failed: {error}")))?;

    let run_deadline = Arc::clone(&deadline);
    let thread = match thread::Builder::new()
        .name("stoa-watch".to_owned())
        .spawn(move || run(watcher, receiver, run_deadline, sink))
    {
        Ok(thread) => thread,
        Err(error) => {
            stop_timer(&deadline);
            let _ = timer_thread.join();
            return Err(CoreError::Invalid(format!("watch thread failed: {error}")));
        }
    };

    Ok(WatchGuard {
        control: Some(control),
        thread: Some(thread),
        deadline,
        timer_thread: Some(timer_thread),
    })
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            let _ = control.send(Signal::Stop);
        }
        stop_timer(&self.deadline);
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
        if let Some(timer) = self.timer_thread.take()
            && timer.thread().id() != thread::current().id()
        {
            let _ = timer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::*;

    fn assert_send<T: Send>() {}

    fn changes() -> (Arc<dyn Fn(Change) + Send + Sync>, mpsc::Receiver<Change>) {
        let (sender, receiver) = mpsc::channel();
        let sink: Arc<dyn Fn(Change) + Send + Sync> = Arc::new(move |change| {
            let _ = sender.send(change);
        });
        (sink, receiver)
    }

    fn wait_for(receiver: &mpsc::Receiver<Change>, path: &Path) -> Change {
        // Blocking waits on pushed changes: no timed poll loop in the test.
        for _ in 0..64 {
            let change = receiver.recv().expect("change was not delivered");
            if change.path == path {
                return change;
            }
        }
        panic!("change for {} was not delivered", path.display());
    }

    #[test]
    fn guard_is_send_and_missing_path_is_typed() {
        assert_send::<WatchGuard>();
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("absent");
        let (sink, _receiver) = changes();
        assert!(matches!(
            watch(&missing, sink),
            Err(CoreError::NotFound(path)) if path == missing
        ));
    }

    #[test]
    fn reports_created_modified_removed_and_stops_with_guard() {
        let root = tempfile::tempdir().unwrap();
        let seed = root.path().join("seed.txt");
        fs::write(&seed, b"seed").unwrap();
        let (sink, receiver) = changes();
        let guard = watch(root.path(), sink).unwrap();

        let newest = root.path().join("new.txt");
        fs::write(&newest, b"new").unwrap();
        assert_eq!(wait_for(&receiver, &newest).kind, ChangeKind::Created);

        fs::write(&seed, b"changed").unwrap();
        assert_eq!(wait_for(&receiver, &seed).kind, ChangeKind::Modified);

        fs::remove_file(&seed).unwrap();
        assert_eq!(wait_for(&receiver, &seed).kind, ChangeKind::Removed);

        drop(guard);
        let after = root.path().join("after.txt");
        fs::write(&after, b"later").unwrap();
        // Stop flushed and joined synchronously; no timed quiescence wait.
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn coalesces_burst_and_deduplicates_paths() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("burst.txt");
        fs::write(&file, b"initial").unwrap();
        let (sink, receiver) = changes();
        let guard = watch(root.path(), sink).unwrap();

        for index in 0..40 {
            fs::write(&file, index.to_string()).unwrap();
        }

        // The flush pushes the whole burst synchronously, so the first change
        // is a reliable barrier; drain the rest without a timed wait.
        let mut seen = vec![wait_for(&receiver, &file)];
        while let Ok(change) = receiver.try_recv() {
            seen.push(change);
        }
        let for_file: Vec<_> = seen.iter().filter(|change| change.path == file).collect();
        assert_eq!(for_file.len(), 1);
        assert_eq!(for_file[0].kind, ChangeKind::Modified);
        let mut paths: Vec<_> = seen.iter().map(|change| &change.path).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), seen.len());
        drop(guard);
    }

    #[test]
    fn maps_rename_to_both_paths() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("before.txt");
        let to = root.path().join("after.txt");
        fs::write(&from, b"content").unwrap();
        let (sink, receiver) = changes();
        let guard = watch(root.path(), sink).unwrap();

        fs::rename(&from, &to).unwrap();
        let mut kinds = HashMap::new();
        for _ in 0..64 {
            let change = receiver.recv().expect("rename paths were not delivered");
            kinds.insert(change.path, change.kind);
            if kinds.len() == 2 {
                break;
            }
        }
        assert_eq!(kinds[&from], ChangeKind::Removed);
        assert!(matches!(
            kinds[&to],
            ChangeKind::Renamed | ChangeKind::Created
        ));
        drop(guard);
    }

    #[test]
    fn track_keeps_only_the_highest_ranked_change_per_path() {
        let mut pending = HashMap::new();
        let path = PathBuf::from("/tmp/item");

        track(&mut pending, path.clone(), ChangeKind::Created);
        track(&mut pending, path.clone(), ChangeKind::Modified);
        assert_eq!(pending[&path], ChangeKind::Created);

        track(&mut pending, path.clone(), ChangeKind::Removed);
        track(&mut pending, path.clone(), ChangeKind::Renamed);
        assert_eq!(pending[&path], ChangeKind::Removed);
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn flush_drains_sorted_changes_into_the_sink() {
        let mut pending = HashMap::new();
        track(&mut pending, PathBuf::from("/tmp/b"), ChangeKind::Created);
        track(&mut pending, PathBuf::from("/tmp/a"), ChangeKind::Removed);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let sink: WatchSink = Arc::new(move |change| {
            recorder.lock().unwrap().push(change);
        });
        flush(&mut pending, &sink);

        assert!(pending.is_empty());
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                Change {
                    path: PathBuf::from("/tmp/a"),
                    kind: ChangeKind::Removed,
                },
                Change {
                    path: PathBuf::from("/tmp/b"),
                    kind: ChangeKind::Created,
                },
            ]
        );
    }
}
