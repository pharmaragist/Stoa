use super::*;

impl Workspace {
    /// An event from the other pane first makes that pane active, so all the
    /// existing handlers can keep reading the aliases.
    pub(super) fn on_pane_list_event(
        &mut self,
        pane: usize,
        event: &FileListEvent,
        cx: &mut Context<Self>,
    ) {
        // Background relists must not steal the active pane.
        if pane != self.active_pane {
            if matches!(event, FileListEvent::ListingUpdated) {
                return;
            }
            self.set_active_pane(pane, cx);
        }
        self.on_list_event(event, cx);
    }

    pub(super) fn on_pane_nav_event(
        &mut self,
        pane: usize,
        event: &NavEvent,
        cx: &mut Context<Self>,
    ) {
        if pane != self.active_pane {
            self.set_active_pane(pane, cx);
        }
        match event {
            NavEvent::Navigated { path, .. } => self.navigate_to(path.clone(), cx),
            NavEvent::ToggleSearch => {
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, |this, window, cx| {
                    if this.filter.read(cx).is_visible() {
                        this.clear_filter(window, cx);
                    } else {
                        this.begin_filter(window, cx);
                    }
                });
            }
            NavEvent::SetViewMode(mode) => self.set_view_mode(*mode, cx),
            _ => self.sync_nav_state(cx),
        }
    }

    pub(super) fn on_pane_filter_event(
        &mut self,
        pane: usize,
        event: &FilterEvent,
        cx: &mut Context<Self>,
    ) {
        if pane != self.active_pane {
            self.set_active_pane(pane, cx);
        }
        self.on_filter_event(event, cx);
    }

    pub(super) fn on_list_event(&mut self, event: &FileListEvent, cx: &mut Context<Self>) {
        match event {
            FileListEvent::Activated => {}
            FileListEvent::SelectionChanged => {
                self.sync_entries(cx);
                self.resolve_pending_selection(cx);
            }
            FileListEvent::OpenPath(path) => self.open_path_deferred(path.clone(), true, cx),
            FileListEvent::ListingFailed(message) => {
                self.report_error(message, cx);
            }
            FileListEvent::ListingUpdated => {
                let Some(path) = self.pending_inline_rename.clone() else {
                    return;
                };
                let present = self
                    .list
                    .read(cx)
                    .entries()
                    .iter()
                    .any(|entry| entry.path == path);
                if !present {
                    return;
                }
                self.pending_inline_rename = None;
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| {
                    this.list.update(cx, |list, cx| {
                        list.begin_inline_rename_path(&path, window, cx)
                    });
                });
            }
            FileListEvent::RenameCommitted { from, to } => {
                let (from, to) = (from.clone(), to.clone());
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| {
                    this.focus_list(window, cx);
                    this.enqueue_operation(Operation::Rename { from, to }, window, cx);
                });
            }
            FileListEvent::InlineEditFinished => {
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, |this, window, cx| {
                    this.focus_list(window, cx);
                });
            }
            FileListEvent::SettingsChanged(snapshot) => {
                self.apply_visual_settings(*snapshot, cx);
            }
        }
    }

    pub(super) fn on_preview_event(&mut self, event: &PreviewEvent, cx: &mut Context<Self>) {
        match event {
            PreviewEvent::Open(path) => self.open_path_deferred(path.clone(), true, cx),
            PreviewEvent::OpenWith(_) => {
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, |this, window, cx| {
                    this.open_app_chooser(window, cx);
                });
            }
            PreviewEvent::Rename(path) => {
                let path = path.clone();
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| {
                    this.list.update(cx, |list, cx| {
                        list.begin_inline_rename_path(&path, window, cx)
                    });
                });
            }
            PreviewEvent::DiskCleanup(target) => {
                let target = target.clone();
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| match target {
                    Some(dir) => this.open_disk_cleanup_for(
                        dir,
                        stoa_app::disk_cleanup::CleanupScope::LargeItems,
                        window,
                        cx,
                    ),
                    None => this.open_disk_cleanup(window, cx),
                });
            }
        }
    }

    pub(super) fn on_sidebar_event(&mut self, event: &SidebarEvent, cx: &mut Context<Self>) {
        let clear_drag = matches!(
            event,
            SidebarEvent::PinPaths(_) | SidebarEvent::Unpin(_) | SidebarEvent::ReorderPin { .. }
        );
        match event {
            SidebarEvent::Navigate(path) => self.open_path_deferred(path.clone(), false, cx),
            SidebarEvent::OpenExtension {
                plugin,
                item,
                label,
            } => self.open_extension_item(plugin.clone(), item.clone(), label.clone(), cx),
            SidebarEvent::GoBack => self.apply_nav_command_deferred(NavCommand::GoBack, cx),
            SidebarEvent::GoForward => self.apply_nav_command_deferred(NavCommand::GoForward, cx),
            SidebarEvent::GoToParent => self.apply_nav_command_deferred(NavCommand::GoToParent, cx),
            SidebarEvent::Unpin(path) => {
                let path = path.clone();
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.unpin(&path, cx));
            }
            SidebarEvent::PinPaths(paths) => {
                let paths = paths.clone();
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.pin_many(paths, cx));
            }
            SidebarEvent::ReorderPin { path, to } => {
                let (path, to) = (path.clone(), to.clone());
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.reorder_pin(&path, &to, cx));
            }
            SidebarEvent::Resized => cx.notify(),
            SidebarEvent::Eject(path) => self.eject_drive(path.clone(), cx),
            SidebarEvent::DiskCleanup(path) => {
                let path = path.clone();
                let window_handle = self.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| {
                    this.open_disk_cleanup_for(
                        path,
                        stoa_app::disk_cleanup::CleanupScope::LargeItems,
                        window,
                        cx,
                    );
                });
            }
        }
        if clear_drag {
            self.dnd.update(cx, |controller, cx| controller.cancel(cx));
        }
    }

    pub(super) fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        let mut snapshot = self.settings.snapshot();
        snapshot.show_hidden = !self.list.read(cx).options().show_hidden;
        self.settings.update(snapshot);
        self.settings.queue_write(cx.background_executor());
        self.apply_visual_settings(snapshot, cx);
        self.sync_filter_context(cx);
        cx.notify();
    }

    pub(super) fn open_extension_item(
        &mut self,
        plugin: String,
        item: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let registry = self.extensions.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { registry.open(&plugin, &item) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(path) => this.navigate_path(&path, cx),
                Err(error) => {
                    this.report(MessageKind::Error, format!("Could not open {label}: {error}"), cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn run_extension_action(
        &mut self,
        plugin: String,
        command: String,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let registry = self.extensions.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { registry.run(&plugin, &command, &paths) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(message) => this.report(MessageKind::Success, message, cx),
                Err(error) => {
                    this.report(MessageKind::Error, format!("Extension action failed: {error}"), cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn eject_drive(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.current_dir(cx).starts_with(&path) {
            let fallback = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
            self.navigate_path(&fallback, cx);
        }
        let this = cx.entity().downgrade();
        let target = path.clone();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { unmount_mount_point(&target) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.report(MessageKind::Success, format!("Ejected {}", path.display()), cx)
                }
                Err(error) => this.report_error(&error, cx),
            });
        })
        .detach();
    }

    pub(super) fn on_filter_event(&mut self, event: &FilterEvent, cx: &mut Context<Self>) {
        match event {
            FilterEvent::Started => {
                self.sync_search_state(cx);
            }
            FilterEvent::Changed {
                generation,
                query: _,
                path,
                options,
            } => {
                let current = self.list.read(cx);
                if current.path() != path.as_path()
                    || current.options() != options
                    || self.filter.read(cx).generation() != *generation
                {
                    return;
                }
                let results = self.filter.read(cx).results_shared();
                self.list
                    .update(cx, |list, cx| list.set_entries(results, cx));
            }
            FilterEvent::Cleared {
                selection,
                path,
                options,
            } => {
                self.sync_search_state(cx);
                let current = self.list.read(cx);
                if current.path() != path.as_path() || current.options() != options {
                    return;
                }
                let results = self.filter.read(cx).results_shared();
                let selected = selection.selected.clone();
                let focused = selection.focused;
                self.list.update(cx, |list, cx| {
                    list.set_entries(results, cx);
                    let by_id: HashMap<_, _> = list
                        .entries()
                        .iter()
                        .map(|entry| (entry.id, entry))
                        .collect();
                    let mut keys: Vec<EntryKey> = Vec::with_capacity(
                        selected
                            .len()
                            .saturating_add(usize::from(focused.is_some())),
                    );
                    let mut seen = HashSet::new();
                    let mut focus_key: Option<EntryKey> = None;
                    for id in selected.into_iter().chain(focused) {
                        let Some(entry) = by_id.get(&id) else {
                            continue;
                        };
                        let key = EntryKey::from_entry(entry);
                        if Some(id) == focused {
                            focus_key = Some(key.clone());
                        }
                        if seen.insert(key.clone()) {
                            keys.push(key);
                        }
                    }
                    if let Some(focus) = focus_key {
                        keys.retain(|key| *key != focus);
                        keys.push(focus);
                    }
                    list.restore_keys(keys, cx);
                });
                self.sync_entries(cx);
            }
        }
    }

    pub(super) fn apply_nav_command(
        &mut self,
        command: NavCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let event = self
            .nav
            .update(cx, |bar, cx| bar.apply(command, window, cx));
        if let Some(NavEvent::Navigated { path, .. }) = event {
            self.navigate_to(path, cx);
        }
    }

    pub(super) fn apply_nav_command_deferred(
        &mut self,
        command: NavCommand,
        cx: &mut Context<Self>,
    ) {
        let window = self.window;
        let this = cx.entity().downgrade();
        defer_with_window(cx, window, this, move |this, window, cx| {
            this.apply_nav_command(command, window, cx);
        });
    }

    pub(super) fn open_path_deferred(
        &mut self,
        path: PathBuf,
        allow_file_open: bool,
        cx: &mut Context<Self>,
    ) {
        let mut resolved = path;
        let mut wait_for_target = false;
        let queued = self.active_op.iter().chain(self.pending.iter());
        for op in queued {
            match op {
                Operation::Rename { from, to } if *from == resolved => {
                    resolved = to.clone();
                    wait_for_target = true;
                }
                Operation::Rename { to, .. }
                | Operation::Copy { to, .. }
                | Operation::Move { to, .. }
                | Operation::RestoreFromTrash { to, .. }
                    if *to == resolved =>
                {
                    wait_for_target = true;
                }
                Operation::CreateFolder { path: target } if *target == resolved => {
                    wait_for_target = true;
                }
                _ => {}
            }
        }
        let opened_from = self.list.read(cx).path().to_path_buf();
        let picker_mode = self.picker;
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let target = resolved.clone();
            let (is_dir, opened) = cx
                .background_executor()
                .spawn(async move {
                    if wait_for_target {
                        for _ in 0..50 {
                            if std::fs::symlink_metadata(&target).is_ok() {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(40));
                        }
                    }
                    let is_dir = target.is_dir();
                    if is_dir || !allow_file_open || picker_mode.is_some() {
                        return (is_dir, None);
                    }
                    let mut result = open_path(&target);
                    if let Err(ref err) = result
                        && err
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                    {
                        // Editors doing atomic write-temp+rename briefly unlink
                        // the target; retry once before reporting NotFound.
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        result = open_path(&target);
                    }
                    (is_dir, Some(result))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.list.read(cx).path() != opened_from {
                    return;
                }
                if is_dir {
                    this.navigate_path(&resolved, cx);
                } else if !allow_file_open {
                    this.report(MessageKind::Warning, "Sidebar path is not a directory", cx);
                } else if let Some(mode) = picker_mode {
                    match mode {
                        PickMode::Any => this.finish_pick(&resolved, cx),
                        PickMode::Directory => {
                            this.report(MessageKind::Warning, "Choose a folder", cx);
                        }
                    }
                } else if let Some(Err(error)) = opened {
                    this.report_error(&error, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn navigate_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.apply_nav_command_deferred(NavCommand::NavigateToPath(path.to_path_buf()), cx);
    }

    /// Writes the current folder and both history stacks when the user has
    /// opted in. The actual file write is debounced and off the foreground.
    pub(super) fn persist_path_history(&self, enabled: bool, cx: &App) {
        if !enabled {
            return;
        }
        let state = self.nav.read(cx).history_state();
        self.path_memory.remember(state, cx.background_executor());
    }

    pub(super) fn restore_path_history(
        &mut self,
        state: HistoryState<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let current = state.current.clone();
        self.nav.update(cx, |nav, cx| nav.restore_history(state, cx));
        self.navigate_to(current, cx);
    }

    pub(super) fn navigate_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pane = self.active_pane;
        self.navigate_pane(pane, path, cx);
        self.sync_active_tab(cx);
        self.persist_path_history(self.settings.snapshot().remember_paths, cx);
    }

    /// Loads one pane's list/filter at `path` without touching the other pane.
    pub(super) fn navigate_pane(&mut self, pane: usize, path: PathBuf, cx: &mut Context<Self>) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        if pane == self.active_pane {
            self.pending_inline_rename = None;
        }
        let list = self.panes[pane].list.clone();
        let filter = self.panes[pane].filter.clone();
        let options = list.read(cx).options().clone();
        list.update(cx, |list, cx| list.open(path.clone(), cx));
        let destination = path.clone();
        filter.update(cx, |bar, cx| {
            bar.reset_context(destination.clone(), options, cx)
        });
        if pane == self.active_pane {
            self.sync_search_state(cx);
        }
        let this = cx.entity().downgrade();
        let window = self.window;
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                if this
                    .update(app, |app_state, cx| {
                        app_state.panes[pane].list.read(cx).path() == destination.as_path()
                    })
                    .unwrap_or(false)
                {
                    filter.update(app, |bar, cx| bar.clear_input(window, cx));
                }
            });
        });
        self.register_watch(pane, &path, cx);
        if pane == self.active_pane {
            self.status
                .update(cx, |status, cx| status.set_directory(&path, cx));
            self.sync_nav_state(cx);
            self.sync_entries(cx);
        }
    }

    pub(super) fn begin_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.selection_snapshot(cx);
        self.filter
            .update(cx, |bar, cx| bar.begin(snapshot, window, cx));
        self.sync_search_state(cx);
    }

    fn selection_snapshot(&self, cx: &App) -> SelectionSnapshot {
        let selection = self.list.read(cx).selection();
        SelectionSnapshot {
            selected: selection.keys().map(|key| key.id).collect(),
            focused: selection.focused().map(|key| key.id),
        }
    }

    /// Starts the filter from a typed character, like a file manager: a bare
    /// letter on the focused list searches instead of running a command.
    pub(super) fn type_search(&mut self, ch: char, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.selection_snapshot(cx);
        self.filter
            .update(cx, |bar, cx| bar.type_search(ch, snapshot, window, cx));
        self.sync_search_state(cx);
    }

    /// Keystroke interceptor body. Returns whether the key was consumed.
    /// Modifier chords and list commands (`space`, `/`) keep their meaning;
    /// text widgets are left alone because focus must be on the list.
    pub(super) fn handle_type_search(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.control
            || keystroke.modifiers.alt
            || keystroke.modifiers.platform
            || keystroke.modifiers.function
        {
            return false;
        }
        let Some(text) = keystroke.key_char.as_deref() else {
            return false;
        };
        let mut chars = text.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            return false;
        };
        if ch.is_control()
            || ch == '/'
            || ch == ' '
            || !self.list.read(cx).focus_handle(cx).is_focused(window)
        {
            return false;
        }
        self.type_search(ch, window, cx);
        true
    }

    pub(super) fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |bar, cx| bar.clear(window, cx));
        self.sync_search_state(cx);
    }
}
