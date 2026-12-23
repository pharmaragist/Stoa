use super::*;

impl Workspace {
    /// A watch is current while its id is still held by one of the panes and
    /// its path matches either pane's list.
    pub(super) fn watch_is_current(&self, generation: u64, path: &Path, cx: &App) -> bool {
        self.watch_ids.contains(&generation)
            && (self.panes[0].list.read(cx).path() == path
                || self.panes[1].list.read(cx).path() == path)
    }

    pub(super) fn register_watch(
        &mut self,
        pane: usize,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let generation = self.watch_generation.wrapping_add(1);
        self.watch_generation = generation;
        self.watch_ids[pane] = generation;
        let watch_path = path.to_path_buf();
        let guard_path = watch_path.clone();
        let backend = self.backend.clone();
        let tx = self.watch_tx.clone();
        let sink_path = watch_path.clone();
        let sink: WatchSink = Arc::new(move |_| {
            let _ = tx.send((generation, sink_path.clone()));
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.watch(&watch_path, sink) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    if !this.watch_is_current(generation, &guard_path, cx) {
                        return;
                    }
                    this.report_error(&error, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn spawn_watch_feed(
        &self,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<(u64, PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            while let Some(signal) = rx.recv().await {
                let mut latest = signal;
                while let Ok(next) = rx.try_recv() {
                    latest = next;
                }
                let (generation, path) = latest;
                let _ = this.update(cx, |this, cx| {
                    if !this.watch_is_current(generation, &path, cx) {
                        return;
                    }
                    for pane in 0..2 {
                        let matches = this.panes[pane].list.read(cx).path() == path.as_path();
                        if matches {
                            let list = this.panes[pane].list.clone();
                            list.update(cx, |list, cx| list.refresh(cx));
                        }
                    }
                    this.sync_entries(cx);
                });
            }
        })
        .detach();
    }
}
