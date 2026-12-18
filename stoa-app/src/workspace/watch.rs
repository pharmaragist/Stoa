use super::*;

impl Workspace {
    pub(super) fn watch_is_current(&self, generation: u64, path: &Path, cx: &App) -> bool {
        self.watch_generation == generation && self.list.read(cx).path() == path
    }

    pub(super) fn register_watch(&mut self, path: &Path, cx: &mut Context<Self>) {
        let generation = self.watch_generation.wrapping_add(1);
        self.watch_generation = generation;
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
                    this.status
                        .update(cx, |status, cx| status.report_error(&error, cx));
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
                    this.list.update(cx, |list, cx| list.refresh(cx));
                    this.sync_entries(cx);
                });
            }
        })
        .detach();
    }
}
