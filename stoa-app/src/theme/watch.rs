use gpui::App;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use tokio::sync::mpsc;

pub fn watch(path: PathBuf, cx: &mut App) {
    let Some(parent) = path.parent().filter(|parent| parent.is_dir()) else {
        return;
    };
    let target = path.file_name().map(PathBuf::from);
    let (tx, mut rx) = mpsc::unbounded_channel::<()>();
    let mut watcher = match RecommendedWatcher::new(
        move |result: notify::Result<Event>| {
            let Ok(event) = result else {
                return;
            };
            let relevant = event.need_rescan()
                || matches!(
                    event.kind,
                    EventKind::Any
                        | EventKind::Create(_)
                        | EventKind::Modify(_)
                        | EventKind::Remove(_)
                )
                || target.as_ref().is_some_and(|target| {
                    event
                        .paths
                        .iter()
                        .any(|changed| changed.file_name() == Some(target.as_os_str()))
                });
            if relevant {
                let _ = tx.send(());
            }
        },
        Config::default().with_follow_symlinks(false),
    ) {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::warn!("token watcher unavailable: {error}");
            return;
        }
    };
    if let Err(error) = watcher.watch(parent, RecursiveMode::NonRecursive) {
        tracing::warn!("token watcher cannot watch {}: {error}", path.display());
        return;
    }
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        while rx.recv().await.is_some() {
            cx.update(crate::theme::reload);
        }
    })
    .detach();
}
