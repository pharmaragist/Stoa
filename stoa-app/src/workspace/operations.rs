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
                    Err(error) => {
                        let dest_clone = destination.clone();
                        let text_fallback = cx
                            .read_from_clipboard()
                            .and_then(|item| item.text());
                        let this_paste = cx.entity().downgrade();
                        cx.spawn(async move |_, cx| {
                            let saved = cx
                                .background_executor()
                                .spawn(async move {
                                    paste_clipboard_as_file(&dest_clone, text_fallback)
                                })
                                .await;
                            let _ = this_paste.update(cx, |this, cx| match saved {
                                Ok(Some(name)) => {
                                    this.list.update(cx, |list, cx| list.refresh(cx));
                                    this.sync_entries(cx);
                                    this.report(
                                        MessageKind::Info,
                                        format!("Pasted {name}"),
                                        cx,
                                    );
                                }
                                Ok(None) => this.report_error(&error, cx),
                                Err(msg) => this.report(MessageKind::Warning, msg, cx),
                            });
                        })
                        .detach();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn copy_shell_path(&mut self, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select items to copy shell path", cx);
            return;
        }
        let escaped: Vec<String> = paths
            .iter()
            .map(|p| {
                let raw = p.to_string_lossy();
                format!("'{}'", raw.replace('\'', "'\\''"))
            })
            .collect();
        let joined = escaped.join(" ");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(joined));
        self.report(
            MessageKind::Info,
            if paths.len() == 1 {
                "Copied shell-escaped path"
            } else {
                "Copied shell-escaped paths"
            },
            cx,
        );
    }

    pub(super) fn create_symlink_for_selection(&mut self, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select an item to symlink", cx);
            return;
        }
        let dir = self.current_dir(cx);
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut created = 0usize;
                    for target in paths {
                        let Some(name) = target.file_name().and_then(|n| n.to_str()) else {
                            continue;
                        };
                        let mut link_path = dir.join(format!("{name} (link)"));
                        let mut n = 2u32;
                        while link_path.exists() || link_path.symlink_metadata().is_ok() {
                            link_path = dir.join(format!("{name} (link {n})"));
                            n += 1;
                        }
                        std::os::unix::fs::symlink(&target, &link_path)
                            .map_err(|e| format!("Symlink failed: {e}"))?;
                        created += 1;
                    }
                    Ok::<usize, String>(created)
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(n) => {
                    this.list.update(cx, |list, cx| list.refresh(cx));
                    this.sync_entries(cx);
                    this.report(
                        MessageKind::Info,
                        if n == 1 {
                            "Created symlink".to_string()
                        } else {
                            format!("Created {n} symlinks")
                        },
                        cx,
                    );
                }
                Err(err) => this.report(MessageKind::Warning, err, cx),
            });
        })
        .detach();
    }

    pub(super) fn compress_selection(&mut self, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select items to compress", cx);
            return;
        }
        let dir = self.current_dir(cx);
        let base_name = if paths.len() == 1 {
            paths[0]
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("archive")
                .to_string()
        } else {
            dir.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("archive")
                .to_string()
        };
        let this = cx.entity().downgrade();
        self.report(MessageKind::Info, "Compressing selection…", cx);
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut out_path = dir.join(format!("{base_name}.zip"));
                    let mut n = 1u32;
                    while out_path.exists() {
                        out_path = dir.join(format!("{base_name} ({n}).zip"));
                        n += 1;
                    }
                    let rel_names: Vec<String> = paths
                        .iter()
                        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(String::from))
                        .collect();
                    if rel_names.is_empty() {
                        return Err("No valid items to compress".to_string());
                    }
                    let mut cmd = std::process::Command::new("zip");
                    cmd.current_dir(&dir).arg("-r").arg(&out_path);
                    for name in &rel_names {
                        cmd.arg(name);
                    }
                    let output = cmd
                        .output()
                        .map_err(|e| format!("Failed to launch zip: {e}"))?;
                    if !output.status.success() {
                        let err = String::from_utf8_lossy(&output.stderr);
                        return Err(format!("zip failed: {}", err.trim()));
                    }
                    let fname = out_path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "archive.zip".to_string());
                    Ok(fname)
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(name) => {
                    this.list.update(cx, |list, cx| list.refresh(cx));
                    this.sync_entries(cx);
                    this.report(MessageKind::Info, format!("Created {name}"), cx);
                }
                Err(err) => this.report(MessageKind::Warning, err, cx),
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
        let (journal_id, resumed) = self
            .pending_journal_ids
            .pop_front()
            .unwrap_or((None, false));
        self.active_journal_id = journal_id;
        self.active_resumed = resumed;
        if let Some(journal_id) = self.active_journal_id {
            self.operations_journal.set_paused(journal_id, false, 0, 0);
        }
        self.run_operation(operation, window, cx);
    }

    pub(super) fn pause_operation(&mut self, id: OperationId, paused: bool, cx: &mut Context<Self>) {
        if self.active_operation != Some(id) {
            return;
        }
        self.canceller.set_paused(id, paused);
        let (done, total) = if let Some(state) = &self.progress_state {
            let mut guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.set_paused(paused);
            let snapshot = guard.clone();
            let done = snapshot.done;
            let total = snapshot.total;
            drop(guard);
            let state = state.clone();
            self.operations_view
                .update(cx, |view, cx| view.set_progress(&state, snapshot, cx));
            (done, total)
        } else {
            (0, 0)
        };
        if let Some(journal_id) = self.active_journal_id {
            self.operations_journal
                .set_paused(journal_id, paused, done, total);
        }
    }

    pub(super) fn resume_saved_operation(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let Some(pos) = self
            .unfinished_operations
            .iter()
            .position(|entry| entry.id == saved_id)
        else {
            return;
        };
        let saved = self.unfinished_operations.remove(pos);
        self.operations_journal
            .set_paused(saved.id, false, saved.done, saved.total);
        self.pending.push_back(saved.operation);
        self.pending_journal_ids.push_back((Some(saved.id), true));
        let unfinished = self.unfinished_operations.clone();
        let total = self.pending.len();
        let queued = self.pending.back().cloned();
        self.operations_view.update(cx, |view, cx| {
            view.set_unfinished(&unfinished, cx);
            if let Some(op) = queued.as_ref() {
                view.push_pending(op, total, cx);
            }
        });
        let window = self.window;
        let this = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                let _ = this.update(app, |this, cx| this.start_next_operation(window, cx));
            });
        });
    }

    pub(super) fn discard_saved_operation(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let before = self.unfinished_operations.len();
        self.unfinished_operations.retain(|entry| entry.id != saved_id);
        if self.unfinished_operations.len() != before {
            self.operations_journal.remove(saved_id);
            let unfinished = self.unfinished_operations.clone();
            self.operations_view
                .update(cx, |view, cx| view.set_unfinished(&unfinished, cx));
            if self.settings.snapshot().auto_close_operations
                && self.active_operation.is_none()
                && self.pending.is_empty()
                && self.unfinished_operations.is_empty()
            {
                self.operations_open = false;
            }
            cx.notify();
        }
    }

    pub(super) fn resume_all_saved(&mut self, cx: &mut Context<Self>) {
        if self.unfinished_operations.is_empty() {
            return;
        }
        let saved_list = std::mem::take(&mut self.unfinished_operations);
        for saved in saved_list {
            self.operations_journal
                .set_paused(saved.id, false, saved.done, saved.total);
            self.pending.push_back(saved.operation);
            self.pending_journal_ids.push_back((Some(saved.id), true));
            let total = self.pending.len();
            if let Some(op) = self.pending.back() {
                self.operations_view
                    .update(cx, |view, cx| view.push_pending(op, total, cx));
            }
        }
        let unfinished = self.unfinished_operations.clone();
        self.operations_view
            .update(cx, |view, cx| view.set_unfinished(&unfinished, cx));
        let window = self.window;
        let this = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                let _ = this.update(app, |this, cx| this.start_next_operation(window, cx));
            });
        });
    }

    pub(super) fn discard_all_saved(&mut self, cx: &mut Context<Self>) {
        if self.unfinished_operations.is_empty() {
            return;
        }
        for saved in self.unfinished_operations.drain(..) {
            self.operations_journal.remove(saved.id);
        }
        let unfinished = self.unfinished_operations.clone();
        self.operations_view
            .update(cx, |view, cx| view.set_unfinished(&unfinished, cx));
        if self.settings.snapshot().auto_close_operations
            && self.active_operation.is_none()
            && self.pending.is_empty()
        {
            self.operations_open = false;
        }
        cx.notify();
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
        let was_open = self.operations_open;
        if self.settings.snapshot().auto_open_operations {
            self.operations_open = true;
        }
        let journal_id = self
            .operations_journal
            .record(&operation, stoa_core::api::ConflictResolution::Skip);
        self.pending.push_back(operation);
        self.pending_journal_ids.push_back((Some(journal_id), false));
        let total = self.pending.len();
        if let Some(operation) = self.pending.back() {
            self.operations_view
                .update(cx, |view, cx| view.push_pending(operation, total, cx));
        }
        if !was_busy || !was_open {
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
        self.active_op = Some(operation.clone());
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

        let only_exists_conflicts = plan
            .conflicts
            .iter()
            .all(|conflict| conflict.reason == stoa_core::api::ConflictReason::Exists);
        if self.active_resumed
            && matches!(plan.operation, Operation::Copy { .. })
            && only_exists_conflicts
        {
            // Resuming an interrupted folder/file copy merges into the existing
            // destination with rsync (--partial --partial-dir) instead of
            // prompting a conflict on the folder created before the interruption.
            let decisions = plan
                .conflicts
                .iter()
                .map(|conflict| ConflictDecision {
                    path: conflict.path.clone(),
                    action: crate::dialogs::ConflictAction::Overwrite,
                    rename_to: None,
                    apply_to_all: false,
                })
                .collect();
            self.begin_apply(id, plan, decisions, state, progress_tx, cx);
            return;
        }

        let is_removal = matches!(
            plan.operation,
            Operation::Trash { .. } | Operation::Delete { .. }
        );
        let only_permission_denied = plan
            .conflicts
            .iter()
            .all(|conflict| conflict.reason == stoa_core::api::ConflictReason::PermissionDenied);
        if is_removal && only_permission_denied {
            let conflict_path = plan.conflicts[0].path.clone();
            let remaining = split_removal_at(&plan.operation, 0, None).and_then(|(_, rest)| rest);
            let failure = OperationFailure::new(
                crate::dialogs::operation_label(&plan.operation),
                Some(conflict_path),
                "Permission denied: the current user cannot modify this location.",
            );
            let _ = progress_tx
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            self.finish_operation(
                id,
                Ok(ApplyOutcome::ItemFailed {
                    failure,
                    retry_elevated: Some(plan.operation),
                    remaining,
                }),
                cx,
            );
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

    fn push_remaining_front(&mut self, remaining: Operation, cx: &mut Context<Self>) {
        let journal_id = self
            .operations_journal
            .record(&remaining, stoa_core::api::ConflictResolution::Skip);
        self.pending.push_front(remaining);
        self.pending_journal_ids.push_front((Some(journal_id), false));
        self.sync_operations_view(None, cx);
    }

    fn report_skipped_if_idle(&mut self, cx: &mut Context<Self>) {
        if self.active_operation.is_none() && self.pending.is_empty() {
            let skipped = std::mem::take(&mut self.skipped_removal_count);
            self.skip_removal_errors = false;
            if skipped > 0 {
                let noun = if skipped == 1 { "item" } else { "items" };
                self.report(
                    MessageKind::Warning,
                    format!("Skipped {skipped} {noun}"),
                    cx,
                );
            }
        }
    }

    fn open_removal_error_dialog(
        &mut self,
        failure: OperationFailure,
        retry_elevated: Option<Operation>,
        remaining: Option<Operation>,
        cx: &mut Context<Self>,
    ) {
        let remaining_count = remaining
            .as_ref()
            .map(|op| match op {
                Operation::Trash { paths } | Operation::Delete { paths } => paths.len(),
                _ => 1,
            })
            .unwrap_or(0);
        let can_elevate = retry_elevated.is_some();
        let this = cx.entity().downgrade();
        let window = self.window;
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                if remaining_count == 0 && !can_elevate {
                    open_error_dialog(window, app, failure);
                    return;
                }
                open_item_error_dialog(
                    window,
                    app,
                    failure,
                    remaining_count,
                    can_elevate,
                    move |choice, _, app| {
                        let this = this.clone();
                        let retry_elevated = retry_elevated.clone();
                        let remaining = remaining.clone();
                        app.defer(move |app| {
                            let _ = this.update(app, |this, cx| {
                                let resume = |this: &mut Self, cx: &mut Context<Self>| {
                                    this.report_skipped_if_idle(cx);
                                    if !this.pending.is_empty() {
                                        let window = this.window;
                                        let start_this = cx.entity().downgrade();
                                        cx.defer(move |app| {
                                            let _ = window.update(app, |_, window, app| {
                                                let _ = start_this.update(app, |this, cx| {
                                                    this.start_next_operation(window, cx);
                                                });
                                            });
                                        });
                                    }
                                };
                                match choice {
                                    ItemErrorChoice::Stop => {
                                        this.skip_removal_errors = false;
                                        resume(this, cx);
                                    }
                                    ItemErrorChoice::Skip => {
                                        this.skipped_removal_count += 1;
                                        if let Some(rem) = remaining {
                                            this.push_remaining_front(rem, cx);
                                        }
                                        resume(this, cx);
                                    }
                                    ItemErrorChoice::SkipAll => {
                                        this.skip_removal_errors = true;
                                        this.skipped_removal_count += 1;
                                        if let Some(rem) = remaining {
                                            this.push_remaining_front(rem, cx);
                                        }
                                        resume(this, cx);
                                    }
                                    ItemErrorChoice::RetryElevated => {
                                        if let Some(op) = retry_elevated {
                                            this.retry_operation_elevated(op, remaining, cx);
                                        }
                                    }
                                }
                            });
                        });
                    },
                );
            });
        });
    }

    fn retry_operation_elevated(
        &mut self,
        operation: Operation,
        remaining: Option<Operation>,
        cx: &mut Context<Self>,
    ) {
        let id = self.runner.next_operation_id();
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        self.active_operation = Some(id);
        self.operation_running = true;
        self.sync_operations_view(Some(&operation), cx);
        let runner = self.runner.clone();
        let op_for_retry = operation.clone();
        let sink: ProgressSink = Arc::new(|_| {});
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runner.apply_elevated(
                        &op_for_retry,
                        stoa_core::api::ConflictResolution::Skip,
                        &sink,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let post_retry_remaining = remaining.as_ref().and_then(|rem| match (&operation, rem) {
                    (Operation::Trash { paths: retried }, Operation::Trash { paths }) => {
                        let left: Vec<PathBuf> = paths
                            .iter()
                            .filter(|p| !retried.contains(p))
                            .cloned()
                            .collect();
                        (!left.is_empty()).then_some(Operation::Trash { paths: left })
                    }
                    (Operation::Delete { paths: retried }, Operation::Delete { paths }) => {
                        let left: Vec<PathBuf> = paths
                            .iter()
                            .filter(|p| !retried.contains(p))
                            .cloned()
                            .collect();
                        (!left.is_empty()).then_some(Operation::Delete { paths: left })
                    }
                    _ => Some(rem.clone()),
                });
                let outcome = match result {
                    Ok(ApplyOutcome::Done(tokens)) => match post_retry_remaining {
                        Some(remaining) => Ok(ApplyOutcome::DoneWithRemaining { tokens, remaining }),
                        None => Ok(ApplyOutcome::Done(tokens)),
                    },
                    Ok(other) => Ok(other),
                    Err(failure) => Ok(ApplyOutcome::ItemFailed {
                        failure,
                        retry_elevated: Some(operation),
                        remaining,
                    }),
                };
                this.finish_operation(id, outcome, cx);
            });
        })
        .detach();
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
        self.active_op = None;
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        let mut paused_for_dialog = false;
        match result {
            Ok(ApplyOutcome::Done(tokens)) => {
                self.undo_tokens.extend(
                    tokens
                        .into_iter()
                        .filter(|token| *token != INVALID_UNDO_TOKEN),
                );
            }
            Ok(ApplyOutcome::DoneWithRemaining { tokens, remaining }) => {
                self.undo_tokens.extend(
                    tokens
                        .into_iter()
                        .filter(|token| *token != INVALID_UNDO_TOKEN),
                );
                self.push_remaining_front(remaining, cx);
            }
            Ok(ApplyOutcome::ItemFailed {
                failure,
                retry_elevated,
                remaining,
            }) => {
                self.pending_inline_rename = None;
                if self.skip_removal_errors {
                    self.skipped_removal_count += 1;
                    if let Some(rem) = remaining {
                        self.push_remaining_front(rem, cx);
                    }
                } else {
                    paused_for_dialog = true;
                    self.open_removal_error_dialog(failure, retry_elevated, remaining, cx);
                }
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
        if let Some(journal_id) = self.active_journal_id.take() {
            self.operations_journal.remove(journal_id);
        }
        self.active_resumed = false;
        self.canceller.finish(id);
        self.canceller.clear(id);
        self.operation_running = false;
        self.progress_state = None;
        self.sync_operations_view(None, cx);
        let all_finished = self.settings.snapshot().auto_close_operations
            && !paused_for_dialog
            && self.active_operation.is_none()
            && self.pending.is_empty()
            && self.unfinished_operations.is_empty();
        if all_finished {
            self.operations_open = false;
        }
        if self.pending.is_empty() {
            cx.notify();
        }
        for waiter in self.operation_waiters.drain(..) {
            let _ = waiter.send(());
        }
        self.list.update(cx, |list, cx| list.refresh(cx));
        self.sync_entries(cx);
        if !paused_for_dialog {
            self.report_skipped_if_idle(cx);
            let this = cx.entity().downgrade();
            let window = self.window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.start_next_operation(window, cx));
                });
            });
        }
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

/// Attempts to save clipboard image (via `wl-paste --type image/png`) or text
/// as a timestamped file in `destination` when no file URIs are on the clipboard.
fn paste_clipboard_as_file(
    destination: &Path,
    text_fallback: Option<String>,
) -> Result<Option<String>, String> {
    let stamp = time::OffsetDateTime::now_utc();
    let ts = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        stamp.year(),
        stamp.month() as u8,
        stamp.day(),
        stamp.hour(),
        stamp.minute(),
        stamp.second(),
    );

    if let Ok(out) = std::process::Command::new("wl-paste")
        .args(["--no-newline", "--type", "image/png"])
        .output()
    {
        if out.status.success() && !out.stdout.is_empty() {
            let name = unique_stamped_name(destination, &format!("screenshot-{ts}"), "png");
            std::fs::write(destination.join(&name), &out.stdout)
                .map_err(|e| format!("Failed to save clipboard image: {e}"))?;
            return Ok(Some(name));
        }
    }

    if let Some(text) = text_fallback.filter(|s| !s.is_empty()) {
        let name = unique_stamped_name(destination, &format!("clip-{ts}"), "txt");
        std::fs::write(destination.join(&name), text)
            .map_err(|e| format!("Failed to save clipboard text: {e}"))?;
        return Ok(Some(name));
    }

    Ok(None)
}

fn unique_stamped_name(dir: &Path, stem: &str, ext: &str) -> String {
    let base = format!("{stem}.{ext}");
    if !dir.join(&base).exists() {
        return base;
    }
    for n in 1u32..1000 {
        let candidate = format!("{stem}-{n}.{ext}");
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{stem}-copy.{ext}")
}
