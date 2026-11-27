use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use gpui::App;
use gpui::Context;
use gpui::SharedString;
use gpui::Task;
use gpui::WeakEntity;
use notify::Event;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;

use super::Keymap;
use super::KeymapContext;
use super::KeymapError;
use super::write_default_user_keymap;

pub const RELOAD_POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct KeymapService {
    keymap: Keymap,
    path: PathBuf,
    watcher: Option<RecommendedWatcher>,
    events: Receiver<notify::Result<Event>>,
    reload_task: Option<Task<()>>,
    last_error: Option<SharedString>,
}

impl KeymapService {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        let (watcher, watcher_error) = match start_watcher(&path, sender) {
            Ok(watcher) => (Some(watcher), None),
            Err(error) => (
                None,
                Some(SharedString::from(format!(
                    "keymap watcher unavailable: {error}"
                ))),
            ),
        };
        let (keymap, load_error) = match Keymap::load(&path) {
            Ok(keymap) => (keymap, None),
            Err(error) => (
                Keymap::defaults(),
                Some(SharedString::from(error.to_string())),
            ),
        };
        let initial_error = match (load_error, watcher_error) {
            (Some(load), Some(watcher)) => Some(SharedString::from(format!("{load}; {watcher}"))),
            (Some(error), None) | (None, Some(error)) => Some(error),
            (None, None) => None,
        };
        let mut service = Self {
            keymap,
            path,
            watcher,
            events: receiver,
            reload_task: None,
            last_error: None,
        };
        service.install_all(cx);
        if let Some(error) = initial_error {
            service.record_error(error);
        }
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(RELOAD_POLL_INTERVAL).await;
                let _ = this.update(cx, |service, cx| service.process_events(cx));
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
            Some(error) => SharedString::from(format!(
                "Keymap error; last valid bindings kept: {error}"
            )),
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
        self.keymap.shortcut_labels(action_name, context)
    }

    pub fn shortcut_label(
        &self,
        action_name: &str,
        context: KeymapContext,
    ) -> Option<SharedString> {
        self.keymap.shortcut_label(action_name, context)
    }

    pub fn reload(&mut self, cx: &mut App) -> Result<(), KeymapError> {
        let result = self.apply_reload(cx);
        cx.refresh_windows();
        result
    }

    pub fn reset_to_defaults(&mut self, cx: &mut App) -> Result<(), KeymapError> {
        if let Err(error) = write_default_user_keymap(&self.path) {
            self.record_error(SharedString::from(error.to_string()));
            cx.refresh_windows();
            return Err(error);
        }
        self.reload(cx)
    }

    fn install_all(&mut self, cx: &mut App) {
        match self.keymap.gpu_bindings(cx) {
            Ok(bindings) => cx.bind_keys(bindings),
            Err(error) => self.record_error(SharedString::from(error.to_string())),
        }
    }

    fn apply_reload(&mut self, cx: &mut App) -> Result<(), KeymapError> {
        let next = match Keymap::load(&self.path) {
            Ok(keymap) => keymap,
            Err(error) => {
                self.record_error(SharedString::from(error.to_string()));
                return Err(error);
            }
        };
        let next_bindings = match next.gpu_bindings(cx) {
            Ok(bindings) => bindings,
            Err(error) => {
                self.record_error(SharedString::from(error.to_string()));
                return Err(error);
            }
        };
        if next == self.keymap && self.last_error.is_none() {
            return Ok(());
        }
        let mut unbindings = Vec::with_capacity(self.keymap.bindings().len());
        let mut unbind_error = None;
        for old in self.keymap.bindings() {
            if !next.bindings().any(|new| new == old) {
                match old.gpu_unbinding(cx) {
                    Ok(unbinding) => unbindings.push(unbinding),
                    Err(error) => {
                        unbind_error = Some(error);
                        break;
                    }
                }
            }
        }
        if let Some(error) = unbind_error {
            self.record_error(SharedString::from(error.to_string()));
            return Err(error);
        }
        cx.bind_keys(unbindings);
        cx.bind_keys(next_bindings);
        self.keymap = next;
        self.clear_error();
        Ok(())
    }

    fn process_events(&mut self, cx: &mut App) {
        let mut touched = false;
        let mut watcher_error = None;
        while let Ok(result) = self.events.try_recv() {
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
                    watcher_error = Some(SharedString::from(format!(
                        "keymap watcher error: {error}"
                    )));
                }
            }
        }
        if let Some(error) = watcher_error {
            self.record_error(error);
            cx.refresh_windows();
        }
        if touched {
            let _ = self.reload(cx);
        }
    }

    fn record_error(&mut self, error: SharedString) {
        tracing::warn!("{}", error.as_ref());
        self.last_error = Some(error);
    }

    fn clear_error(&mut self) {
        self.last_error = None;
    }
}

fn start_watcher(
    path: &Path,
    sender: Sender<notify::Result<Event>>,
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
