use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{Event, EventKind, ModifyKind, RenameMode};
use notify::{Config, ErrorKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::api::{Change, ChangeKind, CoreError, CoreResult, WatchSink};

const DEBOUNCE: Duration = Duration::from_millis(50);
const MAX_BURST: Duration = Duration::from_millis(250);

enum Signal {
    Event(notify::Result<Event>),
    Stop,
}

pub struct WatchGuard {
    control: Option<Sender<Signal>>,
    thread: Option<JoinHandle<()>>,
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
    let should_track = match pending.get(&path) {
        Some(current) => rank(*current) < rank(kind),
        None => true,
    };
    if should_track {
        pending.insert(path, kind);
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
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    for change in changes {
        sink(change);
    }
}

fn run(_watcher: RecommendedWatcher, receiver: Receiver<Signal>, sink: WatchSink) {
    let mut pending: HashMap<PathBuf, ChangeKind> = HashMap::new();
    let mut first_at: Option<Instant> = None;
    let mut last_at: Option<Instant> = None;

    loop {
        let now = Instant::now();
        if let (Some(first), Some(last)) = (first_at, last_at)
            && (now >= last + DEBOUNCE || now >= first + MAX_BURST)
        {
            flush(&mut pending, &sink);
            first_at = None;
            last_at = None;
        }

        let wait = match (first_at, last_at) {
            (Some(first), Some(last)) => (last + DEBOUNCE)
                .min(first + MAX_BURST)
                .saturating_duration_since(now),
            _ => DEBOUNCE,
        };

        match receiver.recv_timeout(wait) {
            Ok(Signal::Stop) => break,
            Ok(Signal::Event(Ok(event))) => {
                let received_at = Instant::now();
                if record(&mut pending, event) {
                    first_at.get_or_insert(received_at);
                    last_at = Some(received_at);
                }
            }
            Ok(Signal::Event(Err(_))) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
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

    let thread = thread::Builder::new()
        .name("stoa-watch".to_owned())
        .spawn(move || run(watcher, receiver, sink))
        .map_err(|error| CoreError::Invalid(format!("watch thread failed: {error}")))?;

    Ok(WatchGuard {
        control: Some(control),
        thread: Some(thread),
    })
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            let _ = control.send(Signal::Stop);
        }
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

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
        loop {
            let change = receiver
                .recv_timeout(Duration::from_secs(3))
                .expect("change was not delivered");
            if change.path == path {
                return change;
            }
        }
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
        while let Ok(change) = receiver.recv_timeout(Duration::from_millis(250)) {
            assert_ne!(change.path, after);
        }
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

        let mut seen = Vec::new();
        while let Ok(change) = receiver.recv_timeout(Duration::from_millis(400)) {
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
        while kinds.len() < 2 {
            let change = receiver
                .recv_timeout(Duration::from_secs(3))
                .expect("rename paths were not delivered");
            kinds.insert(change.path, change.kind);
        }
        assert_eq!(kinds[&from], ChangeKind::Removed);
        assert!(matches!(
            kinds[&to],
            ChangeKind::Renamed | ChangeKind::Created
        ));
        drop(guard);
    }
}
