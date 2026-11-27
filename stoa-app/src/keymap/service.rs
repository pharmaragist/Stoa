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
        let watcher = start_watcher(&path, sender).ok();
        let (keymap, last_error) = match Keymap::load(&path) {
            Ok(keymap) => (keymap, None),
            Err(error) => (
                Keymap::defaults(),
                Some(SharedString::from(error.to_string())),
            ),
        };
        let mut service = Self {
            keymap,
            path,
            watcher,
            events: receiver,
            reload_task: None,
            last_error,
        };
        service.install_all(cx);
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(RELOAD_POLL_INTERVAL).await;
                let changed = this
                    .update(cx, |service, cx| service.process_events(cx))
                    .unwrap_or(false);
                if changed {
                    cx.refresh();
                }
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

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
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
        let next = match Keymap::load(&self.path) {
            Ok(keymap) => keymap,
            Err(error) => {
                self.last_error = Some(SharedString::from(error.to_string()));
                return Err(error);
            }
        };
        self.last_error = None;
        if next == self.keymap {
            return Ok(());
        }
        let unbindings: Vec<_> = self
            .keymap
            .bindings()
            .filter(|old| !next.bindings().any(|new| new == *old))
            .filter_map(|old| old.gpu_unbinding(cx).ok())
            .collect();
        cx.bind_keys(unbindings);
        match next.gpu_bindings(cx) {
            Ok(bindings) => cx.bind_keys(bindings),
            Err(error) => {
                self.last_error = Some(SharedString::from(error.to_string()));
                return Err(error);
            }
        }
        self.keymap = next;
        cx.refresh_windows();
        Ok(())
    }

    pub fn reset_to_defaults(&mut self, cx: &mut App) -> Result<(), KeymapError> {
        write_default_user_keymap(&self.path)?;
        self.reload(cx)
    }

    fn install_all(&mut self, cx: &mut App) {
        match self.keymap.gpu_bindings(cx) {
            Ok(bindings) => cx.bind_keys(bindings),
            Err(error) => self.last_error = Some(SharedString::from(error.to_string())),
        }
    }

    fn process_events(&mut self, cx: &mut App) -> bool {
        let mut touched = false;
        while let Ok(result) = self.events.try_recv() {
            match result {
                Ok(event) => {
                    if event.paths.iter().any(|path| path == &self.path) {
                        touched = true;
                    }
                }
                Err(error) => {
                    self.last_error = Some(SharedString::from(error.to_string()));
                }
            }
        }
        touched && self.reload(cx).is_ok()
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
