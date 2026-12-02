use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CString;
#[cfg(debug_assertions)]
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, Focusable as _, SharedString, Subscription,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, WindowingModes, div, px,
    size,
};
use gpui_component::ActiveTheme as _;
use gpui_platform::linux;
use stoa_app::actions;
use stoa_app::chrome::{StatusView, SystemFreeSpace, with_keymap_context_menu};
use stoa_app::clipboard::{Clipboard, Operation as ClipboardOperation};
use stoa_app::dialogs::{
    self, ApplyOutcome, CancelRegistry, ConflictDecision, NameDialog, NameDialogToken,
    OperationFailure, OperationId, OperationRunner, ProgressPanel, ProgressState,
    progress_sink_with,
};
use stoa_app::dialogs::{open_conflict_dialog, open_delete_confirmation, open_error_dialog};
use stoa_app::dnd::{DndController, DndEvent};
use stoa_app::filter::{BackendFilter, FilterBar, FilterEvent, SelectionSnapshot};
use stoa_app::keymap::{KeymapService, user_keymap_path};
use stoa_app::list::{DisplayOptions, EntryKey, FileList, FileListEvent, ViewMode};
use stoa_app::nav::{NavBar, NavCommand, NavEvent, NavSnapshot};
use stoa_app::properties::PropertiesPopup;
use stoa_app::settings::{SettingsEvent, SettingsPopup, SettingsSnapshot, SettingsStore};
use stoa_app::sidebar::{SidebarEvent, SidebarView};
use stoa_app::theme::init_theme;
use stoa_core::api::{
    Backend, INVALID_UNDO_TOKEN, Operation, Plan, ProgressSink, SortKey, UndoToken, WatchSink,
};
use stoa_core::local::LocalBackend;

#[cfg(feature = "profiler")]
mod profile;

const APP_ID: &str = "stoa";
const FILTER_INTERVAL: Duration = Duration::from_millis(100);

struct StoaApp {
    window: AnyWindowHandle,
    backend: Arc<dyn Backend>,
    list: Entity<FileList>,
    nav: Entity<NavBar>,
    filter: Entity<FilterBar>,
    status: Entity<StatusView>,
    keymap_service: Entity<KeymapService>,
    settings: SettingsStore,
    settings_popup: Option<Entity<SettingsPopup>>,
    sidebar: Entity<SidebarView>,
    sidebar_open: bool,
    properties: Option<Entity<PropertiesPopup>>,
    progress: Option<Entity<ProgressPanel>>,
    progress_state: Option<Arc<Mutex<ProgressState>>>,
    operation_running: bool,
    undo_running: bool,
    operation_epoch: u64,
    rename: Option<Entity<NameDialog>>,
    runner: OperationRunner,
    canceller: Arc<CancelRegistry>,
    active_operation: Option<OperationId>,
    undo_tokens: Vec<UndoToken>,
    operation_waiters: Vec<tokio::sync::oneshot::Sender<()>>,
    dnd: Entity<DndController>,
    clipboard: Clipboard,
    pending: VecDeque<Operation>,
    watch_tx: tokio::sync::mpsc::UnboundedSender<(u64, PathBuf)>,
    watch_generation: u64,
    subscriptions: Vec<Subscription>,
}

impl StoaApp {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend: Arc<dyn Backend> = Arc::new(LocalBackend::new());
        let home = dirs::home_dir();
        let settings = SettingsStore::deferred();
        let dnd = cx.new(|_| DndController::new());
        let list = cx.new(|cx| {
            let mut list = FileList::new(path.clone(), backend.clone(), dnd.clone(), cx);
            list.set_settings(settings.clone(), cx);
            list
        });
        list.update(cx, |list, cx| list.open(path.clone(), cx));
        let options = list.read(cx).options().clone();
        let filter_backend = Arc::new(BackendFilter::new(backend.clone()));
        let filter = cx.new(|cx| {
            FilterBar::new(
                path.clone(),
                options.clone(),
                filter_backend,
                FILTER_INTERVAL,
                window,
                cx,
            )
        });
        let nav = cx.new(|cx| NavBar::new(path.clone(), home.clone(), false, window, cx));
        let sidebar = cx.new(|cx| SidebarView::new(window, cx));
        sidebar.update(cx, |sidebar, _cx| sidebar.set_settings(settings.clone()));
        let status_backend = backend.clone();
        let status = cx.new(|_| StatusView::new(status_backend, Arc::new(SystemFreeSpace)));
        let keymap_service = cx.new(|cx| KeymapService::new(user_keymap_path(), cx));
        let list_focus = list.focus_handle(cx);
        filter.update(cx, |bar, _cx| bar.set_list_focus(list_focus.clone()));
        nav.update(cx, |bar, _cx| bar.set_list_focus(list_focus));
        let canceller = Arc::new(CancelRegistry::default());
        let runner = OperationRunner::new(backend.clone(), canceller.clone());
        let (watch_tx, watch_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, PathBuf)>();
        let mut this = Self {
            window: window.window_handle(),
            backend,
            list,
            nav,
            filter,
            status,
            keymap_service,
            settings,
            settings_popup: None,
            sidebar,
            sidebar_open: true,
            properties: None,
            progress: None,
            progress_state: None,
            operation_running: false,
            undo_running: false,
            operation_epoch: 0,
            rename: None,
            runner,
            canceller,
            active_operation: None,
            undo_tokens: Vec::new(),
            operation_waiters: Vec::new(),
            dnd,
            clipboard: Clipboard::new(),
            pending: VecDeque::new(),
            watch_tx,
            watch_generation: 0,
            subscriptions: Vec::new(),
        };
        this.subscribe(cx);
        this.hydrate_settings(cx);
        this.register_watch(&path, cx);
        this.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        this.sync_nav_state(cx);
        this.sync_entries(cx);
        this.spawn_watch_feed(watch_rx, cx);
        this
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        self.subscriptions.push(cx.subscribe(
            &self.list,
            |this: &mut Self, _, event: &FileListEvent, cx| {
                this.on_list_event(event, cx);
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.nav,
            |this: &mut Self, _, event: &NavEvent, cx| match event {
                NavEvent::Navigated { path, .. } => {
                    this.navigate_to(path.clone(), cx);
                }
                NavEvent::ToggleSearch => {
                    let window = this.window;
                    let this = cx.entity().downgrade();
                    cx.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
                                if this.filter.read(cx).is_visible() {
                                    this.clear_filter(window, cx);
                                } else {
                                    this.begin_filter(window, cx);
                                }
                            });
                        });
                    });
                }
                NavEvent::SetViewMode(mode) => {
                    this.set_view_mode(*mode, cx);
                }
                _ => {
                    this.sync_nav_state(cx);
                }
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.filter,
            |this: &mut Self, _, event: &FilterEvent, cx| {
                this.on_filter_event(event, cx);
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.sidebar,
            |this: &mut Self, _, event: &SidebarEvent, cx| {
                this.on_sidebar_event(event, cx);
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.dnd,
            |this: &mut Self, _, event: &DndEvent, cx| {
                let destination = this.current_dir(cx);
                let operations = event.operations(&destination);
                if operations.is_empty() {
                    return;
                }
                let handle = this.window;
                let this = cx.entity().downgrade();
                cx.defer(move |app| {
                    let _ = handle.update(app, |_, window, app| {
                        let _ = this.update(app, |this, cx| {
                            for operation in operations {
                                this.enqueue_operation(operation, window, cx);
                            }
                        });
                    });
                });
            },
        ));
    }

    fn watch_is_current(&self, generation: u64, path: &Path, cx: &App) -> bool {
        self.watch_generation == generation && self.list.read(cx).path() == path
    }

    fn register_watch(&mut self, path: &Path, cx: &mut Context<Self>) {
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

    fn spawn_watch_feed(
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

    fn sync_entries(&self, cx: &mut Context<Self>) {
        let (selected, entries) = {
            let list = self.list.read(cx);
            (list.selected_entries(), list.entries_shared())
        };
        self.status
            .update(cx, |status, cx| status.set_selection(&selected, cx));
        self.filter
            .update(cx, |bar, cx| bar.set_entries(entries, cx));
    }

    fn sync_filter_context(&self, cx: &mut Context<Self>) {
        let path = self.list.read(cx).path().to_path_buf();
        let options = self.list.read(cx).options().clone();
        self.filter
            .update(cx, |bar, cx| bar.set_context(path, options, cx));
        self.sync_entries(cx);
    }

    fn sync_search_state(&self, cx: &mut Context<Self>) {
        let active = self.filter.read(cx).is_visible();
        self.nav
            .update(cx, |nav, cx| nav.set_search_active(active, cx));
    }

    fn on_list_event(&mut self, event: &FileListEvent, cx: &mut Context<Self>) {
        match event {
            FileListEvent::SelectionChanged => {
                self.sync_entries(cx);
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

    fn on_sidebar_event(&mut self, event: &SidebarEvent, cx: &mut Context<Self>) {
        let clear_drag = matches!(
            event,
            SidebarEvent::PinPaths(_) | SidebarEvent::Unpin(_) | SidebarEvent::ReorderPin { .. }
        );
        match event {
            SidebarEvent::Navigate(path) => self.open_path_deferred(path.clone(), false, cx),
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

    fn eject_drive(&mut self, path: PathBuf, cx: &mut Context<Self>) {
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

    fn on_filter_event(&mut self, event: &FilterEvent, cx: &mut Context<Self>) {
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

    fn apply_nav_command(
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

    fn apply_nav_command_deferred(&mut self, command: NavCommand, cx: &mut Context<Self>) {
        let handle = self.window;
        let this = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = handle.update(app, |_, window, app| {
                let _ = this.update(app, |this, cx| this.apply_nav_command(command, window, cx));
            });
        });
    }

    fn open_path_deferred(&mut self, path: PathBuf, allow_file_open: bool, cx: &mut Context<Self>) {
        let opened_from = self.list.read(cx).path().to_path_buf();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let is_dir_path = path.clone();
            let is_dir = cx
                .background_executor()
                .spawn(async move { is_dir_path.is_dir() })
                .await;
            let open_path = path.clone();
            let opened = if is_dir || !allow_file_open {
                None
            } else {
                Some(
                    cx.background_executor()
                        .spawn(async move { open_xdg_target(&open_path) })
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

    fn navigate_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.apply_nav_command_deferred(NavCommand::NavigateToPath(path.to_path_buf()), cx);
    }

    fn navigate_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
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
    }

    fn sync_nav_state(&mut self, cx: &mut Context<Self>) {
        let snapshot: NavSnapshot = self.nav.read(cx).snapshot();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_nav_state(snapshot, cx));
    }

    fn report(&self, error: &impl std::fmt::Display, cx: &mut Context<Self>) {
        self.status
            .update(cx, |status, cx| status.report_error(error, cx));
    }

    fn current_dir(&self, cx: &App) -> PathBuf {
        self.nav.read(cx).current().to_path_buf()
    }

    fn selected_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.list
            .read(cx)
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path)
            .collect()
    }

    fn absolute_paths(&self, paths: Vec<PathBuf>, cx: &App) -> Vec<PathBuf> {
        let base = self.current_dir(cx);
        paths
            .into_iter()
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    base.join(path)
                }
            })
            .collect()
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        let handle = self.list.focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn begin_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.list.read(cx).selection();
        let snapshot = SelectionSnapshot {
            selected: selection.keys().map(|key| key.id).collect(),
            focused: selection.focused().map(|key| key.id),
        };
        self.filter
            .update(cx, |bar, cx| bar.begin(snapshot, window, cx));
        self.sync_search_state(cx);
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |bar, cx| bar.clear(window, cx));
        self.sync_search_state(cx);
    }

    fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(&"Select items to copy", cx);
            return;
        }
        let clipboard = self.clipboard.clone();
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
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.report(&error, cx);
                }
            });
        })
        .detach();
    }

    fn paste(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let clipboard = self.clipboard.clone();
        let destination = self.current_dir(cx);
        let this = cx.entity().downgrade();
        let dispatch = this.clone();
        let window = self.window;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { clipboard.paste() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.current_dir(cx) != destination {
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
                            this.report(&"Nothing to paste", cx);
                            return;
                        }
                        cx.defer(move |app| {
                            let _ = window.update(app, |_, window, app| {
                                let _ = dispatch.update(app, |this, cx| {
                                    this.pending.extend(operations);
                                    this.start_next_operation(window, cx);
                                });
                            });
                        });
                    }
                    Err(error) => this.report(&error, cx),
                }
            });
        })
        .detach();
    }

    fn start_next_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() || self.active_operation.is_some() || self.undo_running {
            return;
        }
        let Some(operation) = self.pending.pop_front() else {
            return;
        };
        self.run_operation(operation, window, cx);
    }

    fn claim_operation(&mut self, id: OperationId, epoch: u64) -> bool {
        if self.active_operation != Some(id) || self.operation_epoch != epoch {
            return false;
        }
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        true
    }

    fn enqueue_operation(
        &mut self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending.push_back(operation);
        self.start_next_operation(window, cx);
    }

    #[cfg(debug_assertions)]
    fn operation_waiter(&mut self) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.operation_waiters.push(tx);
        rx
    }

    fn run_operation(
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

    fn start_plan(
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
        let panel = cx.new(|_| ProgressPanel::new(state.clone(), self.canceller.clone(), id));
        self.progress_state = Some(state.clone());
        self.progress = Some(panel.clone());
        self.spawn_progress_feed(panel.downgrade(), progress_rx, cx);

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

    fn spawn_progress_feed(
        &self,
        panel: WeakEntity<ProgressPanel>,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |_: WeakEntity<Self>, cx| {
            while rx.recv().await.is_some() {
                while rx.try_recv().is_ok() {}
                let _ = panel.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn begin_apply(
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

    fn cancel_operation(&mut self, id: OperationId, cx: &mut Context<Self>) {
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
            if let Some(panel) = &self.progress {
                panel.update(cx, |_, cx| cx.notify());
            }
        } else {
            self.canceller.finish(id);
            self.finish_operation(id, Ok(ApplyOutcome::Cancelled), cx);
        }
    }

    fn finish_operation(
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
            Ok(ApplyOutcome::Cancelled) => {}
            Err(failure) => {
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
        self.progress = None;
        self.progress_state = None;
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

    fn undo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.active_operation.is_some() || self.undo_running {
            self.report(&"Wait for the current operation", cx);
            return;
        }
        let Some(token) = self.undo_tokens.last().copied() else {
            self.report(&"Nothing to undo", cx);
            return;
        };
        self.undo_running = true;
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

    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            return;
        }
        let Some(entry) = self.list.read(cx).focused_entry().cloned() else {
            self.report(&"Select an item to rename", cx);
            return;
        };
        let source = entry.path;
        let validate_runner = self.runner.clone();
        let validate_source = source.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let commit_source = source.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_with_token(
                source,
                window,
                cx,
                move |target| validate_runner.check_rename(&validate_source, target),
                move |token: NameDialogToken, target, _, app| {
                    let this = commit_this.clone();
                    let source = commit_source.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
                                if this.rename.as_ref().map(|dialog| dialog.read(cx).token())
                                    != Some(token)
                                {
                                    return;
                                }
                                this.rename = None;
                                this.focus_list(window, cx);
                                this.enqueue_operation(
                                    Operation::Rename {
                                        from: source,
                                        to: target,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        });
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
                                this.rename = None;
                                this.focus_list(window, cx);
                                cx.notify();
                            });
                        });
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    fn begin_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            return;
        }
        let parent = self.current_dir(cx);
        let validate_runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_create_with_token(
                parent,
                window,
                cx,
                move |target| validate_runner.check_create(target),
                move |token: NameDialogToken, path, _, app| {
                    let this = commit_this.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
                                if this.rename.as_ref().map(|dialog| dialog.read(cx).token())
                                    != Some(token)
                                {
                                    return;
                                }
                                this.rename = None;
                                this.focus_list(window, cx);
                                this.enqueue_operation(
                                    Operation::CreateFolder { path },
                                    window,
                                    cx,
                                );
                            });
                        });
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
                                this.rename = None;
                                this.focus_list(window, cx);
                                cx.notify();
                            });
                        });
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    fn hydrate_settings(&mut self, cx: &mut Context<Self>) {
        let path = SettingsStore::default_path();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { SettingsStore::read_snapshot(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.settings.is_dirty() {
                    return;
                }
                if snapshot == SettingsSnapshot::default() {
                    return;
                }
                this.settings.update(snapshot);
                this.apply_settings(snapshot, cx);
            });
        })
        .detach();
    }

    fn apply_visual_settings(&mut self, snapshot: SettingsSnapshot, cx: &mut Context<Self>) {
        let display = DisplayOptions::new(
            snapshot.show_icons,
            snapshot.show_thumbnails,
            snapshot.icon_size_scale(),
            snapshot.view_mode,
        );
        self.list
            .update(cx, |list, cx| list.set_display_options(display, cx));
        self.nav
            .update(cx, |nav, cx| nav.set_view_mode(snapshot.view_mode, cx));
    }

    fn apply_settings(&mut self, snapshot: SettingsSnapshot, cx: &mut Context<Self>) {
        self.apply_visual_settings(snapshot, cx);
        cx.notify();
    }

    fn set_view_mode(&mut self, view_mode: ViewMode, cx: &mut Context<Self>) {
        let mut snapshot = self.settings.snapshot();
        if snapshot.view_mode == view_mode {
            return;
        }
        snapshot.view_mode = view_mode;
        self.settings.update(snapshot);
        self.settings.queue_write(cx.background_executor());
        self.apply_visual_settings(snapshot, cx);
        if let Some(popup) = self.settings_popup.clone() {
            popup.update(cx, |popup, cx| popup.sync_external_view_mode(view_mode, cx));
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_popup.is_some() {
            return;
        }
        let popup = SettingsPopup::new(self.settings.clone(), window, cx);
        self.subscriptions.push(cx.subscribe(
            &popup,
            |this: &mut Self, _, event: &SettingsEvent, cx| match event {
                SettingsEvent::Changed(snapshot) => this.apply_settings(*snapshot, cx),
                SettingsEvent::Closed => {
                    this.settings_popup = None;
                    let window_handle = this.window;
                    let this = cx.entity().downgrade();
                    cx.defer(move |app| {
                        let _ = window_handle.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| this.focus_list(window, cx));
                        });
                    });
                }
            },
        ));
        self.settings_popup = Some(popup);
        cx.notify();
    }

    fn open_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.properties.is_some() {
            return;
        }
        let entries = self.list.read(cx).selected_entries();
        if entries.is_empty() {
            self.report(&"Select items to inspect", cx);
            return;
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let popup = PropertiesPopup::with_close_callback(entries, window, cx, move |_, app| {
            let this = this.clone();
            let window = window_handle;
            app.defer(move |app| {
                let _ = window.update(app, |_, window, app| {
                    let _ = this.update(app, |this, cx| {
                        this.properties = None;
                        this.focus_list(window, cx);
                    });
                });
            });
        });
        self.properties = Some(popup);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn pin_current(&mut self, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.pin(path.clone(), cx));
        self.report(&"Pinned current folder", cx);
    }

    #[cfg(debug_assertions)]
    fn run_delete_smoke(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let root = std::env::temp_dir().join(format!("stoa-delete-smoke-{}", std::process::id()));
        let trash_file = root.join("trash.txt");
        let delete_file = root.join("delete.txt");
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let setup_root = root.clone();
        let setup_trash = trash_file.clone();
        let setup_delete = delete_file.clone();
        cx.spawn(async move |_, cx| {
            let setup = cx
                .background_executor()
                .spawn(async move {
                    let _ = fs::remove_dir_all(&setup_root);
                    fs::create_dir_all(&setup_root)?;
                    fs::write(&setup_trash, b"trash")?;
                    fs::write(&setup_delete, b"delete")?;
                    Ok::<_, std::io::Error>(())
                })
                .await;
            if let Err(error) = setup {
                eprintln!("STOA_DELETE_SMOKE setup_failed={error}");
                return;
            }
            eprintln!("STOA_DELETE_SMOKE dir={}", root.display());

            let mut trash_waiter = None;
            cx.update(|app| {
                let _ = window_handle.update(app, |_, window, app| {
                    let _ = this.update(app, |this, cx| {
                        this.navigate_to(root, cx);
                        trash_waiter = Some(this.operation_waiter());
                        this.enqueue_operation(
                            Operation::Trash {
                                paths: vec![trash_file.clone()],
                            },
                            window,
                            cx,
                        );
                    });
                });
            });
            let Some(trash_waiter) = trash_waiter else {
                return;
            };
            let _ = trash_waiter.await;
            eprintln!(
                "STOA_DELETE_SMOKE trash_file_exists={}",
                trash_file.exists()
            );

            let delete_probe = delete_file.clone();
            let delete_waiter = cx.update(|app| {
                let mut waiter = None;
                let _ = window_handle.update(app, |_, window, app| {
                    let waiter_slot = &mut waiter;
                    let _ = this.update(app, |this, cx| {
                        let index = this
                            .list
                            .read(cx)
                            .entries()
                            .iter()
                            .position(|entry| entry.path == delete_probe);
                        let Some(index) = index else {
                            eprintln!("STOA_DELETE_SMOKE selection_failed=entry_not_found");
                            return;
                        };
                        this.list
                            .update(cx, |list, cx| list.click_index(index, false, false, cx));
                        *waiter_slot = Some(this.operation_waiter());
                        this.delete_permanently(window, cx);
                    });
                    window.on_next_frame(|window, _| {
                        window.on_next_frame(|window, cx| {
                            window.dispatch_action(Box::new(actions::Confirm), cx);
                        });
                    });
                });
                waiter
            });
            if let Some(delete_waiter) = delete_waiter {
                let _ = delete_waiter.await;
            }
            eprintln!(
                "STOA_DELETE_SMOKE delete_file_exists={}",
                delete_file.exists()
            );
        })
        .detach();
    }

    fn delete_permanently(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(&"Select items to delete", cx);
            return;
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let confirm_this = this.clone();
        let cancel_this = this;
        open_delete_confirmation(
            window,
            cx,
            paths,
            move |operation, _, app| {
                let this = confirm_this.clone();
                let window = window_handle;
                app.defer(move |app| {
                    let _ = window.update(app, |_, window, app| {
                        let _ = this.update(app, |this, cx| {
                            this.enqueue_operation(operation, window, cx);
                        });
                    });
                });
            },
            move |_, app| {
                let this = cancel_this.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |_this, cx| cx.notify());
                });
            },
        );
    }
}

impl Render for StoaApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let keymap = self.keymap_service.read(cx).keymap();

        let root = div()
            .id("stoa-root")
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.colors.background)
            .text_color(tokens.colors.foreground)
            .key_context("global")
            .on_action(cx.listener(|this: &mut Self, _: &actions::Open, _, cx| {
                this.list.update(cx, |list, cx| list.activate_focused(cx));
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoToParent, window, cx| {
                    this.apply_nav_command(NavCommand::GoToParent, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoBack, window, cx| {
                    this.apply_nav_command(NavCommand::GoBack, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoForward, window, cx| {
                    this.apply_nav_command(NavCommand::GoForward, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenLocation, window, cx| {
                    this.apply_nav_command(NavCommand::OpenLocation, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::ConfirmLocation, window, cx| {
                    this.apply_nav_command(NavCommand::ConfirmLocation, window, cx);
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CancelLocation, window, cx| {
                    this.apply_nav_command(NavCommand::CancelLocation, window, cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::MoveUp, _, cx| {
                this.list
                    .update(cx, |list, cx| list.move_focus(-1, false, cx));
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::MoveDown, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.move_focus(1, false, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::MoveLeft, window, cx| {
                    this.apply_nav_command(NavCommand::GoToParent, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::MoveRight, _, cx| {
                    this.list.update(cx, |list, cx| list.activate_focused(cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::MoveToFirst, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.move_to_index(0, false, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::MoveToLast, _, cx| {
                    let index = this.list.read(cx).entries().len().saturating_sub(1);
                    this.list
                        .update(cx, |list, cx| list.move_to_index(index, false, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ExtendSelectionUp, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.move_focus(-1, true, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ExtendSelectionDown, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.move_focus(1, true, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SelectAll, _, cx| {
                    this.list.update(cx, |list, cx| list.select_all(cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSelection, _, cx| {
                    let index = this.list.read(cx).selection().focus_index();
                    if let Some(index) = index {
                        this.list
                            .update(cx, |list, cx| list.click_index(index, true, false, cx));
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::StartFilter, window, cx| {
                    this.begin_filter(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ApplyFilter, window, cx| {
                    this.filter.update(cx, |bar, cx| bar.accept(window, cx));
                    this.focus_list(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ClearFilter, window, cx| {
                    this.clear_filter(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CreateFolder, window, cx| {
                    this.begin_create_folder(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Rename, window, cx| {
                    this.begin_rename(window, cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::Copy, _, cx| {
                this.copy_selection(false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &actions::Cut, _, cx| {
                this.copy_selection(true, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Paste, window, cx| {
                    this.paste(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Trash, window, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(&"Select items to trash", cx);
                        return;
                    }
                    this.enqueue_operation(Operation::Trash { paths }, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::DeletePermanently, window, cx| {
                    this.delete_permanently(window, cx);
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Undo, window, cx| {
                    this.undo(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByName, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Name, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortBySize, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Size, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByDate, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Modified, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByType, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Kind, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSortDirection, _, cx| {
                    let key = this.list.read(cx).options().sort_key;
                    this.list.update(cx, |list, cx| list.set_sort_key(key, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleHidden, _, cx| {
                    let show_hidden = !this.list.read(cx).options().show_hidden;
                    this.list
                        .update(cx, |list, cx| list.set_show_hidden(show_hidden, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::TogglePreview, _, cx| {
                    let paths = this.selected_paths(cx);
                    if paths.is_empty() {
                        this.report(&"Select an item to preview", cx);
                    } else {
                        this.report(&"Preview is not available in v0.1", cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CancelOperation, _, cx| {
                    if let Some(id) = this.active_operation {
                        this.cancel_operation(id, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowContextMenu, _, cx| {
                    this.report(&"Right-click for the context menu", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSidebar, _, cx| {
                    this.toggle_sidebar(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowSettings, window, cx| {
                    this.open_settings(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ViewAsList, _, cx| {
                    this.set_view_mode(ViewMode::List, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ViewAsGrid, _, cx| {
                    this.set_view_mode(ViewMode::Grid, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowProperties, window, cx| {
                    this.open_properties(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::PinCurrentFolder, _, cx| {
                    this.pin_current(cx);
                }),
            )
            .child(
                div()
                    .id("stoa-workspace")
                    .size_full()
                    .flex()
                    .when(self.sidebar_open, |workspace| {
                        workspace.child(
                            div()
                                .id("stoa-sidebar")
                                .relative()
                                .w(tokens.spacing.xxl * self.settings.snapshot().sidebar_width)
                                .flex_shrink_0()
                                .border_r(tokens.spacing.hairline)
                                .border_color(tokens.colors.border)
                                .child(self.sidebar.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("stoa-main")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(
                                div()
                                    .id("stoa-nav")
                                    .h(px(50.))
                                    .flex()
                                    .items_center()
                                    .pl(tokens.spacing.lg)
                                    .child(div().flex_1().child(self.nav.clone())),
                            )
                            .child(
                                div()
                                    .id("stoa-content-stack")
                                    .relative()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id("stoa-list-slot")
                                            .flex_1()
                                            .child(self.list.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("stoa-filter")
                                            .absolute()
                                            .top(tokens.spacing.xs)
                                            .right(tokens.spacing.md)
                                            .w(px(320.))
                                            .child(self.filter.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("stoa-progress")
                                    .when_some(self.progress.clone(), |slot, panel| {
                                        slot.child(panel)
                                    }),
                            )
                            .child(div().id("stoa-status").child(self.status.clone())),
                    ),
            );

        with_keymap_context_menu(root, keymap)
    }
}

fn unmount_mount_point(path: &Path) -> Result<(), String> {
    let c_path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "Invalid mount path".to_owned())?;
    let rc = unsafe { libc::umount2(c_path.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

fn open_xdg_target(path: &Path) -> std::io::Result<()> {
    if path.extension().and_then(|ext| ext.to_str()) == Some("desktop")
        && let Ok(bytes) = std::fs::read_to_string(path)
        && let Ok(entry) =
            freedesktop_desktop_entry::DesktopEntry::from_str(path, &bytes, None::<&[&str]>)
        && let Ok(exec) = entry.parse_exec()
        && let Some((program, args)) = exec.split_first()
    {
        return std::process::Command::new(program)
            .args(args)
            .spawn()
            .map(|_| ());
    }
    open::that(path).map(|_| ())
}

fn runtime_socket_path() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("stoa.sock")
}

fn initial_launch_path() -> PathBuf {
    #[cfg(feature = "profiler")]
    return profile::startup_path();

    #[cfg(not(feature = "profiler"))]
    std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .map(|arg| {
            let trimmed = arg.to_string_lossy();
            if let Some(rest) = trimmed.strip_prefix("file://") {
                let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
                PathBuf::from(path_part)
            } else {
                arg
            }
        })
        .unwrap_or_else(|| {
            dirs::home_dir()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("/"))
        })
}

fn open_main_window(cx: &mut App, path: PathBuf) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1280.), px(800.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from("Stoa")),
            ..Default::default()
        }),
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    };
    if let Err(error) = cx.open_window(options, |window, cx| {
        let app = cx.new(|cx| StoaApp::new(path.clone(), window, cx));
        #[cfg(feature = "profiler")]
        if let Some(config) = profile::config() {
            let profile_app = app.downgrade();
            let profile_window = window.window_handle();
            cx.defer(move |cx| {
                profile::run(profile_app, profile_window, config, cx);
            });
        }
        #[cfg(debug_assertions)]
        if std::env::var_os("STOA_DELETE_SMOKE").is_some() {
            let smoke = app.clone();
            let window_handle = window.window_handle();
            cx.defer(move |cx| {
                let _ = window_handle.update(cx, |_, window, cx| {
                    smoke.update(cx, |this, cx| this.run_delete_smoke(window, cx));
                });
            });
        }
        cx.new(|cx| gpui_component::Root::new(app, window, cx))
    }) {
        eprintln!("failed to open Stoa window: {error}");
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("stoa requires a Wayland session");
        std::process::exit(1);
    }

    let socket_path = runtime_socket_path();
    let launch_path = initial_launch_path();

    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        let payload = format!("open\t{}\n", launch_path.display());
        let _ = stream.write_all(payload.as_bytes());
        std::process::exit(0);
    }

    let _ = std::fs::remove_file(&socket_path);
    let listener = UnixListener::bind(&socket_path).expect("bind stoa socket");
    listener.set_nonblocking(false).ok();

    let (tx, rx) = async_channel::unbounded::<PathBuf>();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = String::new();
            if stream.read_to_string(&mut buf).is_ok() {
                let target = buf
                    .trim()
                    .strip_prefix("open\t")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")));
                let _ = tx.send_blocking(target);
            }
        }
    });

    let icon_discovery = stoa_app::system_icons::spawn_discovery();
    let _ = icon_discovery.join();
    linux(WindowingModes::WAYLAND)
        .with_assets(stoa_app::system_icons::SystemIcons)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            stoa_app::theme::resolve_fonts(cx);
            stoa_app::system_icons::install(cx);
            if let Err(error) = init_theme(cx) {
                eprintln!("theme initialization failed: {error}");
            }
            dialogs::init(cx);
            open_main_window(cx, launch_path.clone());

            cx.spawn(async move |cx| {
                while let Ok(new_path) = rx.recv().await {
                    let _ = cx.update(|cx| {
                        open_main_window(cx, new_path);
                    });
                }
            })
            .detach();
        });
}
