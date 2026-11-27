use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Context, Entity, Focusable as _, SharedString, Subscription,
    TitlebarOptions, WeakEntity, Window, WindowOptions, WindowingModes, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{Input, InputState};
use gpui_platform::linux;
use stoa_app::actions;
use stoa_app::chrome::{StatusView, SystemFreeSpace, with_keymap_context_menu};
use stoa_app::clipboard::{Clipboard, Operation as ClipboardOperation};
use stoa_app::dialogs::{
    self, ApplyOutcome, CancelRegistry, ConflictDecision, InlineRenameView, OperationFailure,
    OperationId, OperationRunner, ProgressPanel, ProgressState, progress_sink,
};
use stoa_app::dialogs::{open_conflict_dialog, open_delete_confirmation, open_error_dialog};
use stoa_app::filter::{BackendFilter, FilterBar, FilterEvent, SelectionSnapshot};
use stoa_app::keymap::{KeymapService, user_keymap_path};
use stoa_app::list::{DisplayOptions, FileList, FileListEvent};
use stoa_app::nav::{NavBar, NavController, NavEvent};
use stoa_app::properties::PropertiesPopup;
use stoa_app::settings::{SettingsEvent, SettingsPopup, SettingsSnapshot, SettingsStore};
use stoa_app::sidebar::{SidebarEvent, SidebarView};
use stoa_app::theme::init as init_theme;
use stoa_core::api::{
    Backend, INVALID_UNDO_TOKEN, Operation, Plan, ProgressSink, SortKey, UndoToken, WatchSink,
};
use stoa_core::local::LocalBackend;

const FILTER_INTERVAL: Duration = Duration::from_millis(100);
const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(20);
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(20);

struct StoaApp {
    window: AnyWindowHandle,
    home: Option<PathBuf>,
    backend: Arc<dyn Backend>,
    list: Entity<FileList>,
    nav: Entity<NavBar>,
    nav_controller: NavController,
    filter: Entity<FilterBar>,
    status: Entity<StatusView>,
    keymap_service: Entity<KeymapService>,
    settings: SettingsStore,
    settings_popup: Option<Entity<SettingsPopup>>,
    sidebar: Entity<SidebarView>,
    sidebar_open: bool,
    properties: Option<Entity<PropertiesPopup>>,
    location: Entity<InputState>,
    location_open: bool,
    progress: Option<Entity<ProgressPanel>>,
    progress_state: Option<Arc<Mutex<ProgressState>>>,
    operation_running: bool,
    rename: Option<Entity<InlineRenameView>>,
    runner: OperationRunner,
    canceller: Arc<CancelRegistry>,
    active_operation: Option<OperationId>,
    undo_tokens: Vec<UndoToken>,
    clipboard: Clipboard,
    pending: VecDeque<Operation>,
    watch_rx: Receiver<()>,
    subscriptions: Vec<Subscription>,
}

impl StoaApp {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend: Arc<dyn Backend> = Arc::new(LocalBackend::new());
        let home = dirs::home_dir();
        let settings = SettingsStore::load();
        let snapshot = settings.snapshot();
        let display = DisplayOptions::new(
            snapshot.show_icons,
            snapshot.show_thumbnails,
            snapshot.icon_size_scale,
        );
        let list = cx.new(|cx| {
            let mut list = FileList::new(path.clone(), backend.clone(), cx);
            list.set_display_options(display, cx);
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
        let nav = cx.new(|cx| NavBar::new(path.clone(), home.clone(), window, cx));
        let sidebar = cx.new(|cx| SidebarView::new(window, cx));
        sidebar.update(cx, |view, cx| view.set_current(path.clone(), cx));
        let status_backend = backend.clone();
        let status = cx.new(|_| StatusView::new(status_backend, Arc::new(SystemFreeSpace)));
        let keymap_service = cx.new(|cx| KeymapService::new(user_keymap_path(), cx));
        let location = cx.new(|cx| InputState::new(window, cx).placeholder("Location"));
        let list_focus = list.focus_handle(cx);
        filter.update(cx, |bar, _cx| bar.set_list_focus(list_focus.clone()));
        nav.update(cx, |bar, _cx| bar.set_list_focus(list_focus));
        let canceller = Arc::new(CancelRegistry::default());
        let runner = OperationRunner::new(backend.clone(), canceller.clone());
        let (sender, receiver) = mpsc::channel();
        let sender = Arc::new(Mutex::new(sender));
        let sink: WatchSink = Arc::new(move |_| {
            let _ = sender.lock().unwrap().send(());
        });
        if let Err(error) = backend.watch(&path, sink) {
            status.update(cx, |status, cx| status.report_error(&error, cx));
        }
        let mut this = Self {
            window: window.window_handle(),
            home,
            backend,
            list,
            nav,
            nav_controller: NavController::new(path.clone()),
            filter,
            status,
            keymap_service,
            settings,
            settings_popup: None,
            sidebar,
            sidebar_open: true,
            properties: None,
            location,
            location_open: false,
            progress: None,
            progress_state: None,
            operation_running: false,
            rename: None,
            runner,
            canceller,
            active_operation: None,
            undo_tokens: Vec::new(),
            clipboard: Clipboard::new(),
            pending: VecDeque::new(),
            watch_rx: receiver,
            subscriptions: Vec::new(),
        };
        this.subscribe(cx);
        this.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        this.sync_entries(cx);
        this.spawn_watch_poll(cx);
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
            |this: &mut Self, _, event: &NavEvent, cx| {
                if let NavEvent::Navigated { path, .. } = event {
                    this.nav_controller.handle_action(
                        &actions::NavigateToPath { path: path.clone() },
                        this.home.as_deref(),
                    );
                    this.navigate_to(path.clone(), cx);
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
    }

    fn spawn_watch_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(WATCH_POLL_INTERVAL).await;
                let changed = this
                    .update(cx, |this, cx| this.drain_watch(cx))
                    .unwrap_or(false);
                if changed {
                    cx.update(|cx| cx.refresh_windows());
                }
            }
        })
        .detach();
    }

    fn drain_watch(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while self.watch_rx.try_recv().is_ok() {
            changed = true;
        }
        if changed {
            self.list.update(cx, |list, cx| list.refresh(cx));
            self.sync_entries(cx);
        }
        changed
    }

    fn sync_entries(&self, cx: &mut Context<Self>) {
        let entries = self.list.read(cx).entries().to_vec();
        self.filter
            .update(cx, |bar, cx| bar.set_entries(entries.clone(), cx));
        let selection = self.list.read(cx).selection().clone();
        self.status.update(cx, |status, cx| {
            status.set_selection(&selection, &entries, cx)
        });
    }

    fn on_list_event(&mut self, event: &FileListEvent, cx: &mut Context<Self>) {
        match event {
            FileListEvent::SelectionChanged => {
                let selection = self.list.read(cx).selection().clone();
                let entries = self.list.read(cx).entries().to_vec();
                self.status.update(cx, |status, cx| {
                    status.set_selection(&selection, &entries, cx)
                });
            }
            FileListEvent::OpenPath(path) => {
                if path.is_dir() {
                    self.navigate_path(path, cx);
                } else if let Err(error) = Command::new("xdg-open").arg(path).spawn() {
                    self.report(&error, cx);
                }
            }
            FileListEvent::ListingFailed(message) => {
                self.status
                    .update(cx, |status, cx| status.set_error(Some(message.clone()), cx));
            }
        }
    }

    fn on_sidebar_event(&mut self, event: &SidebarEvent, cx: &mut Context<Self>) {
        match event {
            SidebarEvent::Navigate(path) => {
                if path.is_dir() {
                    self.navigate_path(path, cx);
                } else {
                    self.report(&"Sidebar path is not a directory", cx);
                }
            }
            SidebarEvent::Feedback(message) => self.report(message, cx),
            SidebarEvent::Unpin(path) => {
                let path = path.clone();
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.unpin(&path, cx));
                cx.notify();
            }
        }
    }

    fn on_filter_event(&mut self, event: &FilterEvent, cx: &mut Context<Self>) {
        match event {
            FilterEvent::Started => {}
            FilterEvent::Changed { .. } => {
                let results = self.filter.read(cx).results().to_vec();
                self.list
                    .update(cx, |list, cx| list.set_entries(results, cx));
            }
            FilterEvent::Cleared { selection } => {
                let results = self.filter.read(cx).results().to_vec();
                self.list
                    .update(cx, |list, cx| list.set_entries(results, cx));
                let entries = self.list.read(cx).entries().to_vec();
                let mut ids = selection.selected.clone();
                ids.retain(|id| Some(*id) != selection.focused);
                if let Some(focused) = selection.focused {
                    ids.push(focused);
                }
                self.list.update(cx, |list, cx| {
                    list.clear_selection(cx);
                    for id in ids {
                        if let Some(index) = entries.iter().position(|entry| entry.id == id) {
                            list.click_index(index, true, false, cx);
                        }
                    }
                });
            }
        }
    }

    fn apply_nav_event(&mut self, event: Option<NavEvent>, cx: &mut Context<Self>) {
        if let Some(NavEvent::Navigated { path, .. }) = event {
            self.nav.update(cx, |bar, cx| bar.go_to(&path, cx));
        }
    }

    fn navigate_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let event = self.nav_controller.handle_action(
            &actions::NavigateToPath {
                path: path.to_path_buf(),
            },
            self.home.as_deref(),
        );
        self.apply_nav_event(event, cx);
    }

    fn navigate_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let options = self.list.read(cx).options().clone();
        self.list.update(cx, |list, cx| list.open(path.clone(), cx));
        let entries = self.list.read(cx).entries().to_vec();
        let filter = self.filter.clone();
        let destination = path.clone();
        let window = self.window;
        cx.defer(move |app| {
            let _ = window.update(app, |_, window, app| {
                filter.update(app, |bar, cx| {
                    bar.set_directory(destination, options, entries, window, cx)
                });
            });
        });
        self.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_current(path.clone(), cx);
        });
        self.sync_entries(cx);
        let (tx, receiver) = mpsc::channel();
        let tx = Arc::new(Mutex::new(tx));
        let sink: WatchSink = Arc::new(move |_| {
            let _ = tx.lock().unwrap().send(());
        });
        if let Err(error) = self.backend.watch(&path, sink) {
            self.status
                .update(cx, |status, cx| status.report_error(&error, cx));
        }
        self.watch_rx = receiver;
    }

    fn report(&self, error: &impl std::fmt::Display, cx: &mut Context<Self>) {
        self.status
            .update(cx, |status, cx| status.report_error(error, cx));
    }

    fn current_dir(&self) -> PathBuf {
        self.nav_controller.current().to_path_buf()
    }

    fn selected_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.list
            .read(cx)
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path)
            .collect()
    }

    fn absolute_paths(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let base = self.current_dir();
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

    fn open_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let event = self
            .nav_controller
            .handle_action(&actions::OpenLocation, self.home.as_deref());
        self.apply_nav_event(event, cx);
        let path = self.current_dir();
        let text = path.to_string_lossy().into_owned();
        self.location
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.location_open = true;
        self.location
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn commit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.location.read(cx).value().to_string();
        self.location_open = false;
        self.nav_controller.set_location_text(text);
        let event = self
            .nav_controller
            .handle_action(&actions::ConfirmLocation, self.home.as_deref());
        self.apply_nav_event(event, cx);
        self.focus_list(window, cx);
        cx.notify();
    }

    fn cancel_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_controller
            .handle_action(&actions::CancelLocation, self.home.as_deref());
        self.location_open = false;
        self.focus_list(window, cx);
        cx.notify();
    }

    fn begin_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.list.read(cx).selection();
        let snapshot = SelectionSnapshot {
            selected: selection.keys().map(|key| key.id).collect(),
            focused: selection.focused().map(|key| key.id),
        };
        self.filter
            .update(cx, |bar, cx| bar.begin(snapshot, window, cx));
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |bar, cx| bar.clear(window, cx));
    }

    fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx));
        if paths.is_empty() {
            self.report(&"Select items to copy", cx);
            return;
        }
        let result = if cut {
            self.clipboard.cut(&paths)
        } else {
            self.clipboard.copy(&paths)
        };
        if let Err(error) = result {
            self.report(&error, cx);
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paste = match self.clipboard.paste() {
            Ok(paste) => paste,
            Err(error) => {
                self.report(&error, cx);
                return;
            }
        };
        let destination = self.current_dir();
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
            self.report(&"Nothing to paste", cx);
            return;
        }
        self.pending.extend(operations);
        self.start_next_operation(window, cx);
    }

    fn start_next_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        let Some(operation) = self.pending.pop_front() else {
            return;
        };
        self.run_operation(operation, window, cx);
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

    fn run_operation(&mut self, operation: Operation, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.runner.next_operation_id();
        let plan = match self.runner.plan(&operation) {
            Ok(plan) => plan,
            Err(failure) => {
                open_error_dialog(window, cx, failure);
                let this = cx.entity().downgrade();
                let window_handle = self.window;
                cx.defer(move |app| {
                    let _ = window_handle.update(app, |_, window, app| {
                        let _ = this.update(app, |this, cx| {
                            this.start_next_operation(window, cx);
                        });
                    });
                });
                return;
            }
        };
        let state = Arc::new(Mutex::new(ProgressState::new(
            plan.steps.len().max(1) as u64
        )));
        let panel = cx.new(|_| ProgressPanel::new(state.clone(), self.canceller.clone(), id));
        self.active_operation = Some(id);
        self.operation_running = false;
        self.progress_state = Some(state.clone());
        self.progress = Some(panel.clone());
        self.spawn_progress_poll(panel.downgrade(), state.clone(), cx);
        if plan.conflicts.is_empty() {
            self.begin_apply(id, plan, Vec::new(), state, cx);
            return;
        }
        let this = cx.entity().downgrade();
        let resolve_this = this.clone();
        let cancel_this = this;
        let resolve_plan = plan.clone();
        let cancel_state = state;
        open_conflict_dialog(
            window,
            cx,
            plan.conflicts,
            move |decisions, _, app| {
                let this = resolve_this.clone();
                let plan = resolve_plan.clone();
                let state = cancel_state.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |this, cx| {
                        if this.active_operation != Some(id) {
                            return;
                        }
                        this.begin_apply(id, plan, decisions, state, cx);
                    });
                });
            },
            move |_, app| {
                let this = cancel_this.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |this, cx| {
                        if this.active_operation != Some(id) {
                            return;
                        }
                        this.canceller.request(id);
                        if let Some(state) = &this.progress_state {
                            state.lock().unwrap().cancel();
                        }
                        this.finish_operation(Ok(ApplyOutcome::Cancelled), cx);
                    });
                });
            },
        );
    }

    fn spawn_progress_poll(
        &self,
        panel: WeakEntity<ProgressPanel>,
        state: Arc<Mutex<ProgressState>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |_: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_POLL_INTERVAL).await;
                if state.lock().unwrap().is_terminal() {
                    break;
                }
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
        cx: &mut Context<Self>,
    ) {
        self.operation_running = true;
        let runner = self.runner.clone();
        let sink: ProgressSink = progress_sink(state);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runner.apply_with_decisions(id, &plan, &decisions, sink) })
                .await;
            let _ = this.update(cx, |this, cx| this.finish_operation(result, cx));
        })
        .detach();
    }

    fn cancel_operation(&mut self, id: OperationId, cx: &mut Context<Self>) {
        if self.active_operation != Some(id) {
            return;
        }
        self.canceller.request(id);
        if let Some(state) = &self.progress_state {
            state.lock().unwrap().cancel();
        }
        if self.operation_running {
            if let Some(panel) = &self.progress {
                panel.update(cx, |_, cx| cx.notify());
            }
        } else {
            self.finish_operation(Ok(ApplyOutcome::Cancelled), cx);
        }
    }

    fn finish_operation(
        &mut self,
        result: Result<ApplyOutcome, OperationFailure>,
        cx: &mut Context<Self>,
    ) {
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
        if let Some(id) = self.active_operation.take() {
            self.canceller.clear(id);
        }
        self.operation_running = false;
        self.progress = None;
        self.progress_state = None;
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

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = self.undo_tokens.last().copied() else {
            self.report(&"Nothing to undo", cx);
            return;
        };
        match self.runner.undo(token) {
            Ok(()) => {
                self.undo_tokens.pop();
                self.list.update(cx, |list, cx| list.refresh(cx));
                self.sync_entries(cx);
            }
            Err(failure) => {
                open_error_dialog(window, cx, failure);
            }
        }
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
            InlineRenameView::new(
                source,
                window,
                cx,
                move |target| validate_runner.check_rename(&validate_source, target),
                move |target, _, app| {
                    let this = commit_this.clone();
                    let source = commit_source.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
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
        let parent = self.current_dir();
        let validate_runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            InlineRenameView::new_create(
                parent,
                window,
                cx,
                move |target| validate_runner.check_create(target),
                move |path, _, app| {
                    let this = commit_this.clone();
                    let window = window_handle;
                    app.defer(move |app| {
                        let _ = window.update(app, |_, window, app| {
                            let _ = this.update(app, |this, cx| {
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

    fn apply_settings(&mut self, snapshot: SettingsSnapshot, cx: &mut Context<Self>) {
        let display = DisplayOptions::new(
            snapshot.show_icons,
            snapshot.show_thumbnails,
            snapshot.icon_size_scale,
        );
        self.list
            .update(cx, |list, cx| list.set_display_options(display, cx));
        self.sync_entries(cx);
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_popup.is_some() {
            return;
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let popup =
            SettingsPopup::with_close_callback(self.settings.clone(), window, cx, move |_, app| {
                let this = this.clone();
                let window = window_handle;
                app.defer(move |app| {
                    let _ = window.update(app, |_, window, app| {
                        let _ = this.update(app, |this, cx| {
                            this.settings_popup = None;
                            this.focus_list(window, cx);
                        });
                    });
                });
            });
        self.subscriptions.push(cx.subscribe(
            &popup,
            |this: &mut Self, _, event: &SettingsEvent, cx| {
                if let SettingsEvent::Changed(snapshot) = event {
                    this.apply_settings(*snapshot, cx);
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
        let path = self.current_dir();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.pin(path.clone(), cx));
        self.report(&"Pinned current folder", cx);
    }

    fn run_delete_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = std::env::temp_dir().join(format!("stoa-delete-smoke-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        if let Err(error) = fs::create_dir_all(&root) {
            eprintln!("STOA_DELETE_SMOKE setup_failed={error}");
            return;
        }
        let trash_file = root.join("trash.txt");
        let delete_file = root.join("delete.txt");
        if let Err(error) = fs::write(&trash_file, b"trash") {
            eprintln!("STOA_DELETE_SMOKE trash_setup_failed={error}");
            return;
        }
        if let Err(error) = fs::write(&delete_file, b"delete") {
            eprintln!("STOA_DELETE_SMOKE delete_setup_failed={error}");
            return;
        }
        eprintln!("STOA_DELETE_SMOKE dir={}", root.display());
        self.navigate_to(root, cx);
        self.enqueue_operation(
            Operation::Trash {
                paths: vec![trash_file.clone()],
            },
            window,
            cx,
        );

        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let trash_probe = trash_file.clone();
        let delete_probe = delete_file.clone();
        cx.spawn(async move |_, cx| {
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if !trash_probe.exists() {
                    break;
                }
            }
            eprintln!(
                "STOA_DELETE_SMOKE trash_file_exists={}",
                trash_probe.exists()
            );

            let confirm_this = this.clone();
            let confirm_window = window_handle;
            let confirm_probe = delete_probe.clone();
            cx.update(|app| {
                let _ = confirm_window.update(app, |_, window, app| {
                    let _ = confirm_this.update(app, |this, cx| {
                        let index = this
                            .list
                            .read(cx)
                            .entries()
                            .iter()
                            .position(|entry| entry.path == confirm_probe)
                            .unwrap_or(0);
                        this.list
                            .update(cx, |list, cx| list.click_index(index, false, false, cx));
                        this.delete_permanently(window, cx);
                    });
                });
            });

            for _ in 0..40 {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if !delete_probe.exists() {
                    break;
                }
                cx.update(|app| app.dispatch_action(&actions::Confirm));
            }
            eprintln!(
                "STOA_DELETE_SMOKE delete_file_exists={}",
                delete_probe.exists()
            );
        })
        .detach();
    }

    fn delete_permanently(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx));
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
        let mut root = div()
            .id("stoa-root")
            .size_full()
            .flex()
            .flex_col()
            .gap(tokens.spacing.xs)
            .p(tokens.spacing.xs)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .key_context("global")
            .on_action(cx.listener(|this: &mut Self, _: &actions::Open, _, cx| {
                this.list.update(cx, |list, cx| list.activate_focused(cx));
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoToParent, window, cx| {
                    let event = this
                        .nav_controller
                        .handle_action(&actions::GoToParent, this.home.as_deref());
                    this.apply_nav_event(event, cx);
                    this.focus_list(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoBack, window, cx| {
                    let event = this
                        .nav_controller
                        .handle_action(&actions::GoBack, this.home.as_deref());
                    this.apply_nav_event(event, cx);
                    this.focus_list(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoForward, window, cx| {
                    let event = this
                        .nav_controller
                        .handle_action(&actions::GoForward, this.home.as_deref());
                    this.apply_nav_event(event, cx);
                    this.focus_list(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenLocation, window, cx| {
                    this.open_location(window, cx);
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
                    let event = this
                        .nav_controller
                        .handle_action(&actions::GoToParent, this.home.as_deref());
                    this.apply_nav_event(event, cx);
                    this.focus_list(window, cx);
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
                    let paths = this.absolute_paths(this.selected_paths(cx));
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
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortBySize, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Size, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByDate, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Modified, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByType, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Kind, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSortDirection, _, cx| {
                    let key = this.list.read(cx).options().sort_key;
                    this.list.update(cx, |list, cx| list.set_sort_key(key, cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleHidden, _, cx| {
                    let show_hidden = !this.list.read(cx).options().show_hidden;
                    this.list
                        .update(cx, |list, cx| list.set_show_hidden(show_hidden, cx));
                    this.sync_entries(cx);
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
                                .w(tokens.spacing.xxl * 10)
                                .flex_shrink_0()
                                .child(self.sidebar.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("stoa-main")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(div().id("stoa-nav").child(self.nav.clone()))
                            .child(
                                div()
                                    .id("stoa-filter")
                                    .when(self.filter.read(cx).is_active(), |bar| {
                                        bar.child(SharedString::from("Filter:"))
                                    })
                                    .child(self.filter.clone()),
                            )
                            .child(self.list.clone())
                            .child(
                                div()
                                    .id("stoa-progress")
                                    .when_some(self.progress.clone(), |slot, panel| {
                                        slot.child(panel)
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("stoa-rename")
                    .when_some(self.rename.clone(), |slot, view| slot.child(view)),
            );

        if self.location_open {
            root = root.child(
                div()
                    .id("stoa-location")
                    .key_context("location")
                    .on_action(cx.listener(
                        |this: &mut Self, _: &actions::ConfirmLocation, window, cx| {
                            this.commit_location(window, cx);
                        },
                    ))
                    .on_action(cx.listener(
                        |this: &mut Self, _: &actions::CancelLocation, window, cx| {
                            this.cancel_location(window, cx);
                        },
                    ))
                    .child(Input::new(&self.location)),
            );
        }

        root = root.child(div().id("stoa-status").child(self.status.clone()));
        with_keymap_context_menu(root, keymap)
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("stoa requires a Wayland session");
        std::process::exit(1);
    }
    linux(WindowingModes::WAYLAND).run(|cx: &mut App| {
        gpui_component::init(cx);
        if let Err(error) = init_theme(cx) {
            eprintln!("theme initialization failed: {error}");
        }
        dialogs::init(cx);
        let path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("Stoa")),
                ..Default::default()
            }),
            app_id: Some("stoa".to_owned()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let app = cx.new(|cx| StoaApp::new(path, window, cx));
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
        })
        .expect("open Stoa window");
    });
}
