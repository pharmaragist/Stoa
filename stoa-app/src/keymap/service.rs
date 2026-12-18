use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::App;
use gpui::Context;
use gpui::EventEmitter;
use gpui::SharedString;
use gpui::Task;
use gpui::WeakEntity;
use notify::Event;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::Keymap;
use super::KeymapContext;
use super::KeymapError;
use super::write_default_user_keymap;

/// One-shot coalescing window for a burst of keymap watch notifications.
///
/// No polling is involved: a GPUI task waits on the notify channel, sleeps once
/// after the first event, then reloads from whatever the burst queued.
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(20);

/// Emitted when a reload installed different bindings, so hosts that render
/// shortcut labels can rebuild them without polling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeymapEvent {
    Changed,
}

fn defaults_safely() -> Keymap {
    catch_unwind(AssertUnwindSafe(Keymap::defaults)).unwrap_or_default()
}

fn load_safely(path: &Path) -> Result<Keymap, KeymapError> {
    catch_unwind(AssertUnwindSafe(|| Keymap::load(path))).unwrap_or_else(|_| {
        Err(KeymapError::Read {
            path: path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, "keymap loader panicked"),
        })
    })
}

fn shortcut_labels_safely(
    keymap: &Keymap,
    action_name: &str,
    context: KeymapContext,
) -> Vec<SharedString> {
    if action_name.trim().is_empty() {
        return Vec::new();
    }
    catch_unwind(AssertUnwindSafe(|| {
        keymap.shortcut_labels(action_name, context)
    }))
    .unwrap_or_default()
}

fn shortcut_label_safely(
    keymap: &Keymap,
    action_name: &str,
    context: KeymapContext,
) -> Option<SharedString> {
    shortcut_labels_safely(keymap, action_name, context)
        .into_iter()
        .next()
}

pub struct KeymapService {
    keymap: Keymap,
    path: PathBuf,
    watcher: Option<RecommendedWatcher>,
    reload_task: Option<Task<()>>,
    last_error: Option<SharedString>,
    reload_generation: u64,
    this: WeakEntity<Self>,
}

impl EventEmitter<KeymapEvent> for KeymapService {}

impl KeymapService {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let (sender, mut events) = mpsc::unbounded_channel::<notify::Result<Event>>();
        let this = cx.weak_entity();
        let load_path = path.clone();
        let guard_path = path.clone();
        let generation = 1;
        let mut service = Self {
            keymap: defaults_safely(),
            path,
            watcher: None,
            reload_task: None,
            last_error: None,
            reload_generation: generation,
            this,
        };
        service.install_all(cx);
        // Startup is fully local: embedded defaults are installed first. The
        // watcher and the first config read run on the background executor and
        // install only while this load is still current.
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let (watcher, keymap) = cx
                .background_executor()
                .spawn(async move { (start_watcher(&load_path, sender), load_safely(&load_path)) })
                .await;
            let _ = this.update(cx, |service, cx| {
                if !service.is_current(generation, &guard_path) {
                    return;
                }
                match watcher {
                    Ok(watcher) => service.watcher = Some(watcher),
                    Err(error) => service.record_error(SharedString::from(format!(
                        "keymap watcher unavailable: {error}"
                    ))),
                }
                match keymap {
                    Ok(keymap) => {
                        service.install_loaded(keymap, cx);
                    }
                    Err(error) => service.record_error(SharedString::from(error.to_string())),
                }
            });
            // Notify-driven: parked until the watcher callback sends an event.
            // The only await is a one-shot debounce after an event.
            while events.recv().await.is_some() {
                cx.background_executor().timer(RELOAD_DEBOUNCE).await;
                let _ = this.update(cx, |service, cx| service.process_events(cx, &mut events));
            }
        });
        service.reload_task = Some(task);
        service
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn status(&self) -> SharedString {
        match &self.last_error {
            Some(error) => {
                SharedString::from(format!("Keymap error; last valid bindings kept: {error}"))
            }
            None if self.watcher.is_none() => {
                SharedString::from("Keymap loaded; watching unavailable")
            }
            None => SharedString::from("Keymap loaded"),
        }
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn error_message(&self) -> Option<SharedString> {
        self.last_error.clone()
    }

    pub fn is_watching(&self) -> bool {
        self.watcher.is_some()
    }

    pub fn shortcut_labels(&self, action_name: &str, context: KeymapContext) -> Vec<SharedString> {
        shortcut_labels_safely(&self.keymap, action_name, context)
    }

    pub fn shortcut_label(
        &self,
        action_name: &str,
        context: KeymapContext,
    ) -> Option<SharedString> {
        shortcut_label_safely(&self.keymap, action_name, context)
    }

    /// Read and parse the keymap off the foreground. Bindings and status text
    /// change only in the guarded completion, never from a stale load.
    pub fn reload(&mut self, cx: &mut App) {
        let (generation, path) = self.begin_reload();
        let guard_path = path.clone();
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_safely(&path) })
                .await;
            let _ = this.update(cx, |service, cx| {
                if !service.is_current(generation, &guard_path) {
                    return;
                }
                match result {
                    Ok(keymap) => {
                        if service.install_loaded(keymap, cx) {
                            cx.refresh_windows();
                        }
                    }
                    Err(error) => service.record_error(SharedString::from(error.to_string())),
                }
            });
        })
        .detach();
    }

    /// Write the embedded defaults and reload on the background executor.
    pub fn reset_to_defaults(&mut self, cx: &mut App) {
        let (generation, path) = self.begin_reload();
        let guard_path = path.clone();
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    write_default_user_keymap(&path)?;
                    load_safely(&path)
                })
                .await;
            let _ = this.update(cx, |service, cx| {
                if !service.is_current(generation, &guard_path) {
                    return;
                }
                match result {
                    Ok(keymap) => {
                        if service.install_loaded(keymap, cx) {
                            cx.refresh_windows();
                        }
                    }
                    Err(error) => service.record_error(SharedString::from(error.to_string())),
                }
            });
        })
        .detach();
    }

    fn begin_reload(&mut self) -> (u64, PathBuf) {
        self.reload_generation = self.reload_generation.wrapping_add(1);
        (self.reload_generation, self.path.clone())
    }

    fn is_current(&self, generation: u64, path: &Path) -> bool {
        load_is_current(
            generation,
            self.reload_generation,
            self.path.as_path(),
            path,
        )
    }

    fn install_all(&mut self, cx: &mut App) {
        if let Err(error) = self.keymap.install_gpu_bindings(cx) {
            self.record_error(SharedString::from(error.to_string()));
        }
    }

    /// Install a parsed keymap. Returns true only when bindings or status
    /// changed, so callers refresh windows for accepted hot reloads alone.
    fn install_loaded(&mut self, next: Keymap, cx: &mut Context<Self>) -> bool {
        if next == self.keymap {
            return self.last_error.take().is_some();
        }
        let next_bindings = match next.gpu_bindings(cx) {
            Ok(bindings) => bindings,
            Err(error) => {
                self.record_error(SharedString::from(error.to_string()));
                return false;
            }
        };
        let unbindings = match next.gpu_unbindings_from(&self.keymap, cx) {
            Ok(unbindings) => unbindings,
            Err(error) => {
                self.record_error(SharedString::from(error.to_string()));
                return false;
            }
        };
        cx.bind_keys(unbindings);
        cx.bind_keys(next_bindings);
        self.keymap = next;
        self.last_error = None;
        cx.emit(KeymapEvent::Changed);
        true
    }

    fn process_events(
        &mut self,
        cx: &mut App,
        events: &mut UnboundedReceiver<notify::Result<Event>>,
    ) {
        let mut touched = false;
        let mut watcher_error = None;
        // Drain the whole queued burst into one reload (coalescing, not polling).
        while let Ok(result) = events.try_recv() {
            match result {
                Ok(event) => {
                    let target = self.path.file_name();
                    if event.need_rescan()
                        || event.paths.iter().any(|path| {
                            path == &self.path
                                || target.is_some_and(|target| path.file_name() == Some(target))
                        })
                    {
                        touched = true;
                    }
                }
                Err(error) => {
                    watcher_error =
                        Some(SharedString::from(format!("keymap watcher error: {error}")));
                }
            }
        }
        if let Some(error) = watcher_error {
            self.record_error(error);
        }
        if touched {
            self.reload(cx);
        }
    }

    fn record_error(&mut self, error: SharedString) {
        tracing::warn!("{}", error.as_ref());
        self.last_error = Some(error);
    }
}

fn load_is_current(
    generation: u64,
    current_generation: u64,
    loaded_path: &Path,
    guard_path: &Path,
) -> bool {
    generation == current_generation && loaded_path == guard_path
}

fn start_watcher(
    path: &Path,
    sender: UnboundedSender<notify::Result<Event>>,
) -> notify::Result<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = sender.send(event);
    })?;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    watcher.watch(directory, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn keymap_file(source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().expect("create temp dir");
        let path = directory.path().join("keymap.toml");
        fs::write(&path, source).expect("write keymap");
        (directory, path)
    }

    #[test]
    fn safe_defaults_preserve_embedded_keymap() {
        assert_eq!(defaults_safely(), Keymap::defaults());
    }

    #[test]
    fn stale_generation_or_path_cannot_be_accepted() {
        let path = Path::new("/config/keymap.toml");
        assert!(load_is_current(5, 5, path, path));
        assert!(!load_is_current(4, 5, path, path));
        assert!(!load_is_current(
            5,
            5,
            path,
            Path::new("/config/other.toml")
        ));
    }

    #[test]
    fn missing_config_uses_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let keymap = load_safely(&directory.path().join("absent.toml")).unwrap();
        assert_eq!(keymap, Keymap::defaults());
        assert_eq!(
            shortcut_label_safely(&keymap, "copy", KeymapContext::List),
            Some("Ctrl+C".into())
        );
    }

    #[test]
    fn malformed_toml_is_an_error_not_a_panic() {
        let (_directory, path) = keymap_file("version = [");
        assert!(matches!(load_safely(&path), Err(KeymapError::Parse(_))));
    }

    #[test]
    fn unknown_action_is_an_error_not_a_panic() {
        let (_directory, path) = keymap_file("[global]\n\"ctrl-c\" = \"stoa::NoSuchAction\"\n");
        assert!(matches!(
            load_safely(&path),
            Err(KeymapError::UnknownAction(_))
        ));
    }

    #[test]
    fn duplicate_binding_is_an_error_not_a_panic() {
        let (_directory, path) = keymap_file(
            "[global]\n\"ctrl-shift-n\" = \"stoa::CreateFolder\"\n\"shift-ctrl-n\" = \"stoa::Undo\"\n",
        );
        assert!(matches!(
            load_safely(&path),
            Err(KeymapError::DuplicateBinding { .. })
        ));
    }

    #[test]
    fn case_variants_keep_canonical_action_names() {
        let keymap = Keymap::defaults();
        for name in ["copy", "COPY", "stoa::Copy", "STOA::COPY"] {
            assert_eq!(
                shortcut_label_safely(&keymap, name, KeymapContext::List),
                Some("Ctrl+C".into()),
                "unexpected label for {name}"
            );
        }
        assert_eq!(
            shortcut_label_safely(&keymap, " sToA::GoToParent ", KeymapContext::Global),
            Some("Alt+Up".into())
        );

        let (_directory, path) = keymap_file("[global]\n\"ctrl-c\" = \"COPY\"\n");
        let user = load_safely(&path).unwrap();
        let effective = Keymap::merged(&Keymap::defaults(), &user);
        assert_eq!(
            shortcut_label_safely(&effective, "copy", KeymapContext::Global),
            Some("Ctrl+C".into())
        );
    }

    #[test]
    fn empty_action_and_unknown_context_names_are_inert() {
        let keymap = Keymap::defaults();
        for name in ["", "   ", "stoa::Missing"] {
            assert!(shortcut_labels_safely(&keymap, name, KeymapContext::Global).is_empty());
        }
        assert!(KeymapContext::parse("").is_none());
        assert!(KeymapContext::parse("GLOBAL").is_none());
    }

    #[test]
    fn empty_context_tables_keep_defaults() {
        let (_directory, path) = keymap_file("version = 1\n[global]\n[list]\n");
        let keymap = load_safely(&path).unwrap();
        assert_eq!(keymap, Keymap::defaults());
        assert_eq!(
            shortcut_label_safely(&keymap, "stoa::Open", KeymapContext::List),
            Some("Enter".into())
        );
    }
}
