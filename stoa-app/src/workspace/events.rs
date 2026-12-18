use super::*;

impl Workspace {
    pub(super) fn on_list_event(&mut self, event: &FileListEvent, cx: &mut Context<Self>) {
        match event {
            FileListEvent::SelectionChanged => {
                self.sync_entries(cx);
                self.resolve_pending_selection(cx);
            }
            FileListEvent::OpenPath(path) => self.open_path_deferred(path.clone(), true, cx),
            FileListEvent::ListingFailed(message) => {
                self.status
                    .update(cx, |status, cx| status.set_error(Some(message.clone()), cx));
            }
            FileListEvent::SettingsChanged(snapshot) => {
                self.apply_visual_settings(*snapshot, cx);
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
        }
        if clear_drag {
            self.dnd.update(cx, |controller, cx| controller.cancel(cx));
        }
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
                Err(error) => this.report(&format!("Could not open {label}: {error}"), cx),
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
                Ok(message) => this.report(&message, cx),
                Err(error) => this.report(&format!("Extension action failed: {error}"), cx),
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
                Ok(()) => this.report(&format!("Ejected {}", path.display()), cx),
                Err(error) => this.report(&error, cx),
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
        let opened_from = self.list.read(cx).path().to_path_buf();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let is_dir_path = path.clone();
            let is_dir = cx
                .background_executor()
                .spawn(async move { is_dir_path.is_dir() })
                .await;
            let target = path.clone();
            let opened = if is_dir || !allow_file_open {
                None
            } else {
                Some(
                    cx.background_executor()
                        .spawn(async move { open_path(&target) })
                        .await,
                )
            };
            let _ = this.update(cx, |this, cx| {
                if this.list.read(cx).path() != opened_from {
                    return;
                }
                if is_dir {
                    this.navigate_path(&path, cx);
                } else if !allow_file_open {
                    this.report(&"Sidebar path is not a directory", cx);
                } else if let Some(Err(error)) = opened {
                    this.report(&error, cx);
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
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        let options = self.list.read(cx).options().clone();
        self.list.update(cx, |list, cx| list.open(path.clone(), cx));
        let destination = path.clone();
        self.filter.update(cx, |bar, cx| {
            bar.reset_context(destination.clone(), options, cx)
        });
        self.sync_search_state(cx);
        let filter = self.filter.clone();
        let this = cx.entity().downgrade();
        let window = self.window;
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                if this
                    .update(app, |app_state, cx| {
                        app_state.list.read(cx).path() == destination.as_path()
                    })
                    .unwrap_or(false)
                {
                    filter.update(app, |bar, cx| bar.clear_input(window, cx));
                }
            });
        });
        self.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        self.register_watch(&path, cx);
        self.sync_nav_state(cx);
        self.sync_entries(cx);
        self.sync_active_tab(cx);
        self.persist_path_history(self.settings.snapshot().remember_paths, cx);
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
