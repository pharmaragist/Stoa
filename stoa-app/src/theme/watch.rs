use gpui::App;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;

use super::{ThemeError, ThemeState};

enum Signal {
    Reload,
    Error(String),
    Stale,
}

/// Results sent from the background watcher task to the foreground task.
enum Output {
    Reload,
    Error(String),
    Stale,
}

struct WatchHandle {
    tx: mpsc::UnboundedSender<Signal>,
}

static ACTIVE_WATCH: Mutex<Option<WatchHandle>> = Mutex::new(None);
static WATCH_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Snapshot {
    Missing,
    Content(String),
    Unreadable(String),
}

/// Create and register a watcher. Called on the background executor; the
/// callback drops signals from a watcher that has since been superseded.
fn register(
    path: &Path,
    generation: u64,
    sender: mpsc::UnboundedSender<Signal>,
) -> Result<RecommendedWatcher, ThemeError> {
    let (parent, target) = watch_target(path)?;
    if !parent.is_dir() {
        return Err(watch_error(path, "parent directory does not exist"));
    }
    let callback_target = target;
    let mut watcher = RecommendedWatcher::new(
        move |result: notify::Result<Event>| {
            if !is_current(generation) {
                return;
            }
            let signal = match result {
                Ok(event) if relevant(&event, Some(&callback_target)) => Signal::Reload,
                Ok(_) => return,
                Err(error) => Signal::Error(error.to_string()),
            };
            if sender.send(signal).is_err() {
                tracing::debug!("token watcher channel closed");
            }
        },
        Config::default().with_follow_symlinks(false),
    )
    .map_err(|error| watch_error(path, error.to_string()))?;
    watcher
        .watch(&parent, RecursiveMode::NonRecursive)
        .map_err(|error| watch_error(path, error.to_string()))?;
    Ok(watcher)
}

/// Watcher setup is dispatched to the background executor. Setup errors are
/// reported through a generation- and path-guarded completion, so there is no
/// synchronous failure to return.
pub fn watch(path: PathBuf, cx: &mut App) -> Result<(), ThemeError> {
    let generation = WATCH_GENERATION
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1);
    let (tx, mut rx) = mpsc::unbounded_channel::<Signal>();
    let register_path = path.clone();
    let guard_path = path.clone();
    let register_tx = tx.clone();

    cx.spawn(async move |cx| {
        let registration = cx
            .background_executor()
            .spawn(async move { register(&register_path, generation, register_tx) })
            .await;
        let watcher = match registration {
            Ok(watcher) => watcher,
            Err(error) => {
                cx.update(|cx| {
                    if is_current(generation) && watching_path(cx, &guard_path) {
                        super::record_error(cx, error);
                    }
                });
                return;
            }
        };
        if !is_current(generation) {
            return;
        }
        let previous = {
            let mut guard = ACTIVE_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.replace(WatchHandle { tx: tx.clone() })
        };
        if let Some(previous) = previous {
            let _ = previous.tx.send(Signal::Stale);
        }

        let (output_tx, mut output_rx) = mpsc::unbounded_channel::<Output>();
        let watch_path = path.clone();
        let fingerprint_path = path.clone();
        // The background task owns the watcher and is the only place that
        // reads token-file snapshots. It is parked on the notify channel.
        let background = cx.background_executor().spawn(async move {
            let _watcher = watcher;
            let initial = snapshot(&watch_path);
            let (mut pending_reload, pending_error, _) = match rx.try_recv() {
                Ok(signal) => collect_signals(signal, &mut rx),
                Err(_) => (false, None, false),
            };
            let registered = snapshot(&watch_path);
            if registered != initial {
                pending_reload = true;
            }
            let mut fingerprint = if pending_reload { initial } else { registered };
            if pending_reload {
                let _ = output_tx.send(Output::Reload);
            }
            if let Some(message) = pending_error {
                let _ = output_tx.send(Output::Error(message));
            }

            while let Some(signal) = rx.recv().await {
                let (reload, error, stale) = collect_signals(signal, &mut rx);
                if stale || !is_current(generation) {
                    let _ = output_tx.send(Output::Stale);
                    break;
                }
                if reload {
                    let next = snapshot(&fingerprint_path);
                    if next != fingerprint {
                        fingerprint = next;
                        let _ = output_tx.send(Output::Reload);
                    }
                }
                if let Some(message) = error {
                    let _ = output_tx.send(Output::Error(message));
                }
            }
        });

        // Keep the watcher task alive while its outputs are applied on the
        // foreground. Each change checks the watch generation and token path.
        let _background = background;
        let ui_path = path;
        let mut last_error = None;
        while let Some(output) = output_rx.recv().await {
            match output {
                Output::Stale => break,
                Output::Reload => {
                    let result = cx.update(|cx| {
                        if !is_current(generation) || !watching_path(cx, &ui_path) {
                            return Ok(());
                        }
                        super::reload(cx)
                    });
                    if let Err(error) = result {
                        tracing::warn!("{error}");
                    }
                    last_error = None;
                }
                Output::Error(message) => {
                    // Compare the raw watcher text so repeated errors avoid both
                    // an allocation and a needless window refresh.
                    if last_error.as_deref() != Some(message.as_str()) {
                        last_error = Some(message.clone());
                        cx.update(|cx| {
                            if !is_current(generation) || !watching_path(cx, &ui_path) {
                                return;
                            }
                            let formatted = format!("token watcher error: {message}");
                            let recorded = cx
                                .try_global::<ThemeState>()
                                .and_then(|state| state.last_error())
                                == Some(formatted.as_str());
                            if !recorded {
                                super::record_error(cx, formatted);
                            }
                        });
                    }
                }
            }
        }
    })
    .detach();
    Ok(())
}

fn is_current(generation: u64) -> bool {
    WATCH_GENERATION.load(Ordering::Acquire) == generation
}

fn watch_target(path: &Path) -> Result<(PathBuf, PathBuf), ThemeError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| watch_error(path, "missing file name"))?;
    let parent = match path.parent() {
        None => Path::new("."),
        Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
        Some(parent) => parent,
    };
    Ok((parent.to_path_buf(), PathBuf::from(file_name)))
}

fn watch_error(path: &Path, message: impl Into<String>) -> ThemeError {
    ThemeError::Watch {
        path: path.to_path_buf(),
        message: message.into(),
    }
}

fn relevant(event: &Event, target: Option<&Path>) -> bool {
    if event.need_rescan() || matches!(event.kind, EventKind::Any | EventKind::Other) {
        return true;
    }
    if event.kind.is_access() {
        return false;
    }
    match target {
        None => true,
        Some(_) if event.paths.is_empty() => true,
        Some(target) => event
            .paths
            .iter()
            .any(|changed| changed == target || changed.file_name() == Some(target.as_os_str())),
    }
}

fn snapshot(path: &Path) -> Snapshot {
    match std::fs::read_to_string(path) {
        Ok(content) => Snapshot::Content(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Snapshot::Missing,
        Err(error) => Snapshot::Unreadable(error.to_string()),
    }
}

fn collect_signals(
    first: Signal,
    rx: &mut mpsc::UnboundedReceiver<Signal>,
) -> (bool, Option<String>, bool) {
    let mut reload = false;
    let mut error = None;
    let mut signal = Some(first);
    while let Some(next) = signal {
        match next {
            Signal::Reload => reload = true,
            Signal::Error(message) => error = Some(message),
            Signal::Stale => return (reload, error, true),
        }
        signal = rx.try_recv().ok();
    }
    (reload, error, false)
}

fn watching_path(cx: &App, path: &Path) -> bool {
    cx.try_global::<ThemeState>()
        .is_some_and(|state| state.token_path.as_path() == path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, DataChange, Flag, ModifyKind};

    #[test]
    fn watch_target_accepts_a_relative_config_path() {
        let (parent, target) = watch_target(Path::new("tokens.toml")).unwrap();
        assert_eq!(parent, PathBuf::from("."));
        assert_eq!(target, PathBuf::from("tokens.toml"));
    }

    #[test]
    fn register_rejects_a_missing_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("tokens.toml");
        let (tx, _rx) = mpsc::unbounded_channel::<Signal>();
        assert!(matches!(
            register(&path, 1, tx),
            Err(ThemeError::Watch { .. })
        ));
    }

    #[test]
    fn relevant_matches_only_the_token_file_or_a_rescan() {
        let target = Some(Path::new("tokens.toml"));
        let change = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        assert!(relevant(
            &Event::new(change).add_path(PathBuf::from("cfg/tokens.toml")),
            target
        ));
        assert!(!relevant(
            &Event::new(change).add_path(PathBuf::from("cfg/other.toml")),
            target
        ));
        assert!(!relevant(
            &Event::new(EventKind::Access(AccessKind::Read))
                .add_path(PathBuf::from("cfg/tokens.toml")),
            target
        ));
        assert!(relevant(
            &Event::new(EventKind::Modify(ModifyKind::Any)).set_flag(Flag::Rescan),
            target
        ));
    }

    #[test]
    fn snapshot_tracks_missing_and_changed_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tokens.toml");
        assert_eq!(snapshot(&path), Snapshot::Missing);
        std::fs::write(&path, "mode = \"dark\"\n").unwrap();
        let first = snapshot(&path);
        assert_eq!(first, snapshot(&path));
        std::fs::write(&path, "mode = \"light\"\n").unwrap();
        assert_ne!(first, snapshot(&path));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(snapshot(&path), Snapshot::Missing);
    }

    #[test]
    fn collect_signals_coalesces_reloads_and_keeps_last_error() {
        let (tx, mut rx) = mpsc::unbounded_channel::<Signal>();
        tx.send(Signal::Reload).unwrap();
        tx.send(Signal::Reload).unwrap();
        tx.send(Signal::Error("boom".to_string())).unwrap();
        let first = rx.try_recv().unwrap();
        let (reload, error, stale) = collect_signals(first, &mut rx);
        assert!(reload);
        assert_eq!(error.as_deref(), Some("boom"));
        assert!(!stale);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn collect_signals_stops_on_stale() {
        let (tx, mut rx) = mpsc::unbounded_channel::<Signal>();
        tx.send(Signal::Reload).unwrap();
        tx.send(Signal::Stale).unwrap();
        tx.send(Signal::Error("ignored".to_string())).unwrap();
        let first = rx.try_recv().unwrap();
        let (reload, _, stale) = collect_signals(first, &mut rx);
        assert!(reload);
        assert!(stale);
    }
}
