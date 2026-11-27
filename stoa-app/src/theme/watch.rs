use gpui::App;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

use super::ThemeError;

enum Signal {
    Reload,
    Error(String),
}

pub fn watch(path: PathBuf, cx: &mut App) -> Result<(), ThemeError> {
    let Some(parent) = path.parent().filter(|parent| parent.is_dir()) else {
        return Err(ThemeError::Watch {
            path,
            message: "parent directory does not exist".to_string(),
        });
    };
    let target = path.file_name().map(PathBuf::from);
    let (tx, mut rx) = mpsc::unbounded_channel::<Signal>();
    let mut watcher = match RecommendedWatcher::new(
        move |result: notify::Result<Event>| {
            let signal = match result {
                Ok(event) if relevant(&event, target.as_deref()) => Signal::Reload,
                Ok(_) => return,
                Err(error) => Signal::Error(error.to_string()),
            };
            if tx.send(signal).is_err() {
                tracing::error!("token watcher channel closed");
            }
        },
        Config::default().with_follow_symlinks(false),
    ) {
        Ok(watcher) => watcher,
        Err(error) => {
            return Err(ThemeError::Watch {
                path,
                message: error.to_string(),
            });
        }
    };
    if let Err(error) = watcher.watch(parent, RecursiveMode::NonRecursive) {
        return Err(ThemeError::Watch {
            path,
            message: error.to_string(),
        });
    }
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        while let Some(signal) = rx.recv().await {
            match signal {
                Signal::Reload => {
                    cx.update(|cx| {
                        if let Err(error) = super::reload(cx) {
                            tracing::warn!("{error}");
                        }
                    });
                }
                Signal::Error(message) => {
                    cx.update(|cx| super::record_error(cx, message));
                }
            }
        }
    })
    .detach();
    Ok(())
}

fn relevant(event: &Event, target: Option<&Path>) -> bool {
    event.need_rescan()
        || matches!(
            event.kind,
            EventKind::Any
                | EventKind::Create(_)
                | EventKind::Modify(_)
                | EventKind::Remove(_)
        )
        || target.is_some_and(|target| {
            event
                .paths
                .iter()
                .any(|changed| changed.file_name() == Some(target.as_os_str()))
        })
}
