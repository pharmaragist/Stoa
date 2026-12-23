use super::*;

impl Workspace {
    pub(super) fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select items to copy", cx);
            return;
        }
        let clipboard = self.clipboard.clone();
        let cut_mark = cut.then(|| paths.clone());
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if cut {
                        clipboard.cut(&paths)
                    } else {
                        clipboard.copy(&paths)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.list.update(cx, |list, cx| match &cut_mark {
                    Some(paths) => list.set_cut_paths(paths.iter().cloned(), cx),
                    None => list.clear_cut(cx),
                }),
                Err(error) => this.report_error(&error, cx),
            });
        })
        .detach();
    }

    pub(super) fn paste(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let destination = self.current_dir(cx);
        self.paste_into(destination, cx);
    }

    pub(super) fn paste_into(&mut self, destination: PathBuf, cx: &mut Context<Self>) {
        let clipboard = self.clipboard.clone();
        let expected_dir = self.current_dir(cx);
        let this = cx.entity().downgrade();
        let dispatch = this.clone();
        let window = self.window;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { clipboard.paste() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.current_dir(cx) != expected_dir {
                    return;
                }
                match result {
                    Ok(paste) => {
                        let mut operations = Vec::new();
                        for source in paste.paths {
                            let Some(name) = source.file_name() else {
                                continue;
                            };
                            let to = destination.join(name);
                            if source.as_path() == to.as_path() {
                                continue;
                            }
                            let operation = match paste.operation {
                                ClipboardOperation::Cut => Operation::Move { from: source, to },
                                ClipboardOperation::Copy => Operation::Copy { from: source, to },
                            };
                            operations.push(operation);
                        }
                        if operations.is_empty() {
                            this.report(MessageKind::Info, "Nothing to paste", cx);
                            return;
                        }
                        this.list.update(cx, |list, cx| list.clear_cut(cx));
                        defer_with_window(cx, window, dispatch, move |this, window, cx| {
                            for operation in operations {
                                this.enqueue_operation(operation, window, cx);
                            }
                        });
                    }
                    Err(error) => this.report_error(&error, cx),
                }
            });
        })
        .detach();
    }

    pub(super) fn duplicate_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select items to duplicate", cx);
            return;
        }
        for from in paths {
            if let Some(to) = unique_copy_path(&from) {
                self.enqueue_operation(Operation::Copy { from, to }, window, cx);
            }
        }
    }

    pub(super) fn start_next_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_operation.is_some() || self.undo_running {
            return;
        }
        let Some(operation) = self.pending.pop_front() else {
            return;
        };
        self.run_operation(operation, window, cx);
    }

    pub(super) fn claim_operation(&mut self, id: OperationId, epoch: u64) -> bool {
        if self.active_operation != Some(id) || self.operation_epoch != epoch {
            return false;
        }
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        true
    }

    pub(super) fn enqueue_operation(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_busy = self.active_operation.is_some() || !self.pending.is_empty();
        self.pending.push_back(operation);
        let total = self.pending.len();
        if let Some(operation) = self.pending.back() {
            self.operations_view
                .update(cx, |view, cx| view.push_pending(operation, total, cx));
        }
        if !was_busy {
            cx.notify();
        }
        self.start_next_operation(window, cx);
    }

    pub(super) fn toggle_operations(&mut self, cx: &mut Context<Self>) {
        self.operations_open = !self.operations_open;
        cx.notify();
    }

    fn sync_operations_view(&self, active: Option<&Operation>, cx: &mut Context<Self>) {
        let pending = &self.pending;
        self.operations_view
            .update(cx, |view, cx| view.set_queue(active, pending, cx));
    }

    #[cfg(debug_assertions)]
    pub(super) fn operation_waiter(&mut self) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.operation_waiters.push(tx);
        rx
    }

    pub(super) fn run_operation(
        &mut self,
        operation: Operation,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.runner.next_operation_id();
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        let epoch = self.operation_epoch;
        self.active_operation = Some(id);
        self.operation_running = false;
        self.sync_operations_view(Some(&operation), cx);

        let runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window = self.window;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runner.plan(&operation) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.active_operation != Some(id) || this.operation_epoch != epoch {
                    return;
                }
                match result {
                    Ok(plan) => this.start_plan(id, epoch, plan, window, cx),
                    Err(failure) => this.finish_operation(id, Err(failure), cx),
                }
            });
        })
        .detach();
    }

    pub(super) fn start_plan(
        &mut self,
        id: OperationId,
        epoch: u64,
        plan: Plan,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let state = Arc::new(Mutex::new(ProgressState::new(
            plan.steps.len().max(1) as u64
        )));
        let (progress_tx, progress_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let progress_tx = Arc::new(Mutex::new(Some(progress_tx)));
        self.progress_state = Some(state.clone());
        let feed_state = state.clone();
        self.operations_view
            .update(cx, |view, cx| view.bind_progress(feed_state.clone(), cx));
        self.spawn_progress_feed(
            self.operations_view.downgrade(),
            feed_state,
            progress_rx,
            cx,
        );

        if plan.conflicts.is_empty() {
            self.begin_apply(id, plan, Vec::new(), state, progress_tx, cx);
            return;
        }

        let this = cx.entity().downgrade();
        let resolve_this = this.clone();
        let cancel_this = this;
        let resolve_plan = plan.clone();
        let resolve_tx = progress_tx.clone();
        let cancel_tx = progress_tx;
        let cancel_state = state;
        let _ = window.update(cx, |_, window, app| {
            open_conflict_dialog(
                window,
                app,
                plan.conflicts,
                move |decisions, _, app| {
                    let this = resolve_this.clone();
                    let plan = resolve_plan.clone();
                    let state = cancel_state.clone();
                    let tx = resolve_tx.clone();
                    app.defer(move |app| {
                        let _ = this.update(app, |this, cx| {
                            if !this.claim_operation(id, epoch) {
                                return;
                            }
                            this.begin_apply(id, plan, decisions, state, tx, cx);
                        });
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    let tx = cancel_tx.clone();
                    app.defer(move |app| {
                        let _ = this.update(app, |this, cx| {
                            if !this.claim_operation(id, epoch) {
                                return;
                            }
                            let _ = tx
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .take();
                            this.canceller.request(id);
                            if let Some(state) = &this.progress_state {
                                state
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .cancel();
                            }
                            this.finish_operation(id, Ok(ApplyOutcome::Cancelled), cx);
                        });
                    });
                },
            );
        });
    }

    pub(super) fn spawn_progress_feed(
        &self,
        operations: WeakEntity<OperationsView>,
        state: Arc<Mutex<ProgressState>>,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |_: WeakEntity<Self>, cx| {
            while rx.recv().await.is_some() {
                while rx.try_recv().is_ok() {}
                let snapshot = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let _ = operations.update(cx, |view, cx| {
                    view.set_progress(&state, snapshot, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn begin_apply(
        &mut self,
        id: OperationId,
        plan: Plan,
        decisions: Vec<ConflictDecision>,
        state: Arc<Mutex<ProgressState>>,
        progress_tx: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>>>,
        cx: &mut Context<Self>,
    ) {
        self.operation_running = true;
        let runner = self.runner.clone();
        let tx = progress_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let sink: ProgressSink = progress_sink_with(state, move || {
            if let Some(tx) = &tx {
                let _ = tx.send(());
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runner.apply_with_decisions(id, &plan, &decisions, sink) })
                .await;
            let _ = this.update(cx, |this, cx| this.finish_operation(id, result, cx));
        })
        .detach();
    }

    pub(super) fn cancel_operation(&mut self, id: OperationId, cx: &mut Context<Self>) {
        let epoch = self.operation_epoch;
        if !self.claim_operation(id, epoch) {
            return;
        }
        self.canceller.request(id);
        if let Some(state) = &self.progress_state {
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .cancel();
        }
        if self.operation_running {
            if let Some(state) = &self.progress_state {
                let snapshot = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let state = state.clone();
                self.operations_view
                    .update(cx, |view, cx| view.set_progress(&state, snapshot, cx));
            }
        } else {
            self.canceller.finish(id);
            self.finish_operation(id, Ok(ApplyOutcome::Cancelled), cx);
        }
    }

    pub(super) fn finish_operation(
        &mut self,
        id: OperationId,
        result: Result<ApplyOutcome, OperationFailure>,
        cx: &mut Context<Self>,
    ) {
        if self.active_operation != Some(id) {
            return;
        }
        self.active_operation = None;
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        match result {
            Ok(ApplyOutcome::Done(tokens)) => {
                self.undo_tokens.extend(
                    tokens
                        .into_iter()
                        .filter(|token| *token != INVALID_UNDO_TOKEN),
                );
            }
            Ok(ApplyOutcome::Cancelled) => {
                self.pending_inline_rename = None;
            }
            Err(failure) => {
                self.pending_inline_rename = None;
                let window = self.window;
                cx.defer(move |app| {
                    let _ = window.update(app, |_, window, app| {
                        open_error_dialog(window, app, failure)
                    });
                });
            }
        }
        self.canceller.finish(id);
        self.canceller.clear(id);
        self.operation_running = false;
        self.progress_state = None;
        self.sync_operations_view(None, cx);
        if self.pending.is_empty() {
            cx.notify();
        }
        for waiter in self.operation_waiters.drain(..) {
            let _ = waiter.send(());
        }
        self.list.update(cx, |list, cx| list.refresh(cx));
        self.sync_entries(cx);
        let this = cx.entity().downgrade();
        let window = self.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.start_next_operation(window, cx));
            });
        });
    }

    pub(super) fn undo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.active_operation.is_some() || self.undo_running {
            self.report(MessageKind::Warning, "Wait for the current operation", cx);
            return;
        }
        if self.list.read(cx).has_cut() {
            self.list.update(cx, |list, cx| list.clear_cut(cx));
            return;
        }
        let Some(token) = self.undo_tokens.last().copied() else {
            self.report(MessageKind::Info, "Nothing to undo", cx);
            return;
        };
        self.undo_running = true;
        cx.notify();
        let runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let resume = this.clone();
        let window_handle = self.window;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runner.undo(token) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.undo_running {
                    return;
                }
                this.undo_running = false;
                if this.pending.is_empty() {
                    cx.notify();
                }
                match result {
                    Ok(()) => {
                        if this.undo_tokens.last().copied() == Some(token) {
                            this.undo_tokens.pop();
                        }
                        this.list.update(cx, |list, cx| list.refresh(cx));
                        this.sync_entries(cx);
                        let window = this.window;
                        cx.defer(move |cx| {
                            let _ = window.update(cx, |_, window, cx| {
                                let _ = resume.update(cx, |this, cx| {
                                    this.start_next_operation(window, cx);
                                });
                            });
                        });
                    }
                    Err(failure) => {
                        cx.defer(move |app| {
                            let _ = window_handle.update(app, |_, window, app| {
                                open_error_dialog(window, app, failure)
                            });
                        });
                    }
                }
            });
        })
        .detach();
    }
}

fn unique_copy_path(source: &Path) -> Option<PathBuf> {
    let parent = source.parent()?;
    let name = source.file_name()?;
    let is_dir = source.is_dir();
    let name_bytes = name.to_string_lossy();
    let (stem, ext) = if is_dir {
        (name_bytes.as_ref(), None)
    } else {
        match name_bytes.rfind('.') {
            Some(pos) if pos > 0 => (&name_bytes[..pos], Some(&name_bytes[pos..])),
            _ => (name_bytes.as_ref(), None),
        }
    };
    let mut index = 1usize;
    loop {
        let suffix = if index == 1 {
            " (copy)".to_owned()
        } else {
            format!(" (copy {index})")
        };
        let candidate_name = match ext {
            Some(ext) => format!("{stem}{suffix}{ext}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return Some(candidate);
        }
        index += 1;
    }
}
