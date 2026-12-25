use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(debug_assertions)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, Div, DragMoveEvent, Empty, Entity,
    Focusable as _, KeystrokeEvent, MouseButton, MouseDownEvent, Pixels, SharedString, Stateful,
    Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, px, size,
};
use stoa_app::theme::sync_window_rem_size;

use crate::APP_ID;
use crate::platform::{open_path, unmount_mount_point};

mod dbus;
mod dialogs;
mod events;
mod operations;
mod operations_view;
mod render;
mod tabs;
mod watch;
pub use dbus::handle_dbus_request;
use crate::actions;
use operations_view::{OperationsEvent, OperationsView};
use crate::chrome::{
    ContextMenuBindings, MessageKind, StatusView, SystemFreeSpace, ToastCenter, display_text,
};
use crate::clipboard::{Clipboard, Operation as ClipboardOperation};
use crate::dialogs::{
    ApplyOutcome, CancelRegistry, ConflictDecision, ItemErrorChoice, NameDialog, NameDialogToken,
    OperationFailure, OperationId, OperationRunner, ProgressState, progress_sink_with,
    split_removal_at,
};
use crate::dialogs::{
    open_conflict_dialog, open_delete_confirmation, open_error_dialog, open_item_error_dialog,
};
use crate::dnd::{DndController, DndEvent};
use crate::extensions::ExtensionRegistry;
use crate::filter::{BackendFilter, FilterBar, FilterEvent, SelectionSnapshot};
use crate::keymap::{KeymapEvent, KeymapService, user_keymap_path};
use crate::list::{DisplayOptions, EntryKey, FileList, FileListEvent, SortMemory, ViewMode};
use crate::nav::{HistoryState, NavBar, NavCommand, NavEvent, NavSnapshot};
use crate::open_with;
use crate::path_memory::PathMemory;
use crate::preview::{PreviewEvent, PreviewView};
use crate::settings::{SettingsSnapshot, SettingsStore};
use crate::sidebar::{SidebarEvent, SidebarView};
use crate::tabs::Tabs;
use stoa_core::api::{
    Backend, Entry, EntryKind, INVALID_UNDO_TOKEN, Operation, Plan, ProgressSink, SortDirection,
    SortKey, UndoToken, WatchSink,
};
use stoa_core::local::LocalBackend;

pub(super) use stoa_app::chrome::defer_with_window;
const FILTER_INTERVAL: Duration = Duration::from_millis(100);

/// Standalone file-picker mode. The chosen path goes to stdout and the
/// process exits, so `stoa --pick` can be used by scripts and other apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickMode {
    Any,
    Directory,
}

impl PickMode {
    fn from_launch(mode: crate::platform::LaunchMode) -> Option<Self> {
        match mode {
            crate::platform::LaunchMode::Browse => None,
            crate::platform::LaunchMode::Pick => Some(Self::Any),
            crate::platform::LaunchMode::PickDirectory => Some(Self::Directory),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Any => "Choose a file or folder",
            Self::Directory => "Choose a folder",
        }
    }
}

struct Pane {
    list: Entity<FileList>,
    nav: Entity<NavBar>,
    filter: Entity<FilterBar>,
}

#[derive(Clone, Copy)]
struct RightResizeGesture {
    start_x: Pixels,
    start_width: f32,
}

struct RightResizeDrag;

pub struct Workspace {
    window: AnyWindowHandle,
    backend: Arc<dyn Backend>,
    // Aliases of the active pane's entities, not parallel state. Every existing
    // caller keeps using these handles; set_active_pane repoints them.
    pub(crate) list: Entity<FileList>,
    nav: Entity<NavBar>,
    filter: Entity<FilterBar>,
    panes: [Pane; 2],
    active_pane: usize,
    tabs: Tabs,
    status: Entity<StatusView>,
    toasts: Entity<ToastCenter>,
    keymap_service: Entity<KeymapService>,
    settings: SettingsStore,
    extensions: Arc<ExtensionRegistry>,
    sidebar: Entity<SidebarView>,
    sidebar_open: bool,
    sidebar_auto_collapsed: bool,
    sidebar_narrow: bool,
    preview: Entity<PreviewView>,
    command_palette: Entity<stoa_app::command_palette::CommandPalette>,
    command_palette_open: bool,
    peek_modal: Option<Entity<stoa_app::peek_modal::PeekModal>>,
    operations_view: Entity<OperationsView>,
    operations_open: bool,
    right_resize: Option<RightResizeGesture>,
    path_memory: PathMemory,
    navigation_epoch: u64,
    progress_state: Option<Arc<Mutex<ProgressState>>>,
    operation_running: bool,
    undo_running: bool,
    operation_epoch: u64,
    rename: Option<Entity<NameDialog>>,
    pending_inline_rename: Option<PathBuf>,
    runner: OperationRunner,
    canceller: Arc<CancelRegistry>,
    active_operation: Option<OperationId>,
    active_op: Option<Operation>,
    undo_tokens: Vec<UndoToken>,
    operation_waiters: Vec<tokio::sync::oneshot::Sender<()>>,
    dnd: Entity<DndController>,
    clipboard: Clipboard,
    pending: VecDeque<Operation>,
    pending_journal_ids: VecDeque<(Option<u64>, bool)>,
    active_journal_id: Option<u64>,
    active_resumed: bool,
    operations_journal: stoa_app::operations_journal::OperationsJournal,
    unfinished_operations: Vec<stoa_app::operations_journal::SavedOperation>,
    skip_removal_errors: bool,
    skipped_removal_count: usize,
    watch_tx: tokio::sync::mpsc::UnboundedSender<(u64, PathBuf)>,
    watch_generation: u64,
    watch_ids: [u64; 2],
    picker: Option<PickMode>,
    pending_selection: Option<dbus::PendingSelection>,
    subscriptions: Vec<Subscription>,
}

impl Workspace {
    fn new(
        path: PathBuf,
        launch: crate::platform::LaunchMode,
        restore_paths: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let backend: Arc<dyn Backend> = Arc::new(LocalBackend::new());
        let home = dirs::home_dir();
        let settings = SettingsStore::deferred();
        let dnd = cx.new(|_| DndController::new());
        let sort_memory = SortMemory::load(SortMemory::default_path());
        let filter_backend = Arc::new(BackendFilter::new(backend.clone()));
        let thumbnails = cx.new(|_| stoa_app::thumbnail::ThumbnailCache::new());
        let panes = [
            Self::build_pane(
                0, &path, &backend, &home, &settings, &dnd, &sort_memory, &filter_backend, &thumbnails, window,
                cx,
            ),
            Self::build_pane(
                1, &path, &backend, &home, &settings, &dnd, &sort_memory, &filter_backend, &thumbnails, window,
                cx,
            ),
        ];
        let list = panes[0].list.clone();
        let nav = panes[0].nav.clone();
        let filter = panes[0].filter.clone();
        let extensions = Arc::new(ExtensionRegistry::builtin());
        let sidebar_registry = extensions.clone();
        let sidebar = cx.new(|cx| SidebarView::new(window, sidebar_registry, cx));
        sidebar.update(cx, |sidebar, _cx| sidebar.set_settings(settings.clone()));
        let preview = cx.new(|cx| PreviewView::new(thumbnails.clone(), window, cx));
        let workspace_entity = cx.entity().downgrade();
        let command_palette = cx.new(|cx| {
            let mut palette = stoa_app::command_palette::CommandPalette::new(window, cx);
            let close_entity = workspace_entity.clone();
            palette.set_on_close(move |window, cx| {
                let _ = close_entity.update(cx, |this, cx| {
                    this.command_palette_open = false;
                    this.focus_list(window, cx);
                    cx.notify();
                });
            });
            let task_entity = workspace_entity.clone();
            palette.set_on_run_task(move |task, _, cx| {
                let _ = task_entity.update(cx, |_this, cx| {
                    let weak = cx.entity().downgrade();
                    cx.spawn(async move |_, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move { stoa_app::tasks::run_task(&task) })
                            .await;
                        let _ = weak.update(cx, |this, cx| match result {
                            Ok(Some(message)) => {
                                this.report(MessageKind::Info, message, cx);
                                this.list.update(cx, |list, cx| list.refresh(cx));
                                this.sync_entries(cx);
                            }
                            Ok(None) => {}
                            Err(error) => this.report_error(&error, cx),
                        });
                    })
                    .detach();
                });
            });
            palette
        });
        let (operations_journal, unfinished_operations) =
            stoa_app::operations_journal::OperationsJournal::load_default();
        let has_unfinished = !unfinished_operations.is_empty();
        let operations_view = cx.new(|cx| {
            let mut view = OperationsView::new();
            if !unfinished_operations.is_empty() {
                view.set_unfinished(&unfinished_operations, cx);
            }
            view
        });
        let status_backend = backend.clone();
        let status = cx.new(|_| StatusView::new(status_backend, Arc::new(SystemFreeSpace)));
        let toasts = cx.new(|_| ToastCenter::new());
        let keymap_service = cx.new(|cx| KeymapService::new(user_keymap_path(), cx));
        let canceller = Arc::new(CancelRegistry::default());
        let runner = OperationRunner::new(backend.clone(), canceller.clone());
        let (watch_tx, watch_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, PathBuf)>();
        let tabs = Tabs::new(path.clone());
        let mut this = Self {
            window: window.window_handle(),
            backend,
            list,
            nav,
            panes,
            active_pane: 0,
            tabs,
            filter,
            status,
            toasts,
            keymap_service,
            settings,
            extensions,
            sidebar,
            sidebar_open: true,
            sidebar_auto_collapsed: false,
            sidebar_narrow: false,
            preview,
            command_palette,
            command_palette_open: false,
            peek_modal: None,
            operations_view,
            operations_open: has_unfinished,
            right_resize: None,
            path_memory: PathMemory::new(PathMemory::default_path()),
            navigation_epoch: 0,
            progress_state: None,
            operation_running: false,
            undo_running: false,
            operation_epoch: 0,
            rename: None,
            pending_inline_rename: None,
            runner,
            canceller,
            active_operation: None,
            active_op: None,
            undo_tokens: Vec::new(),
            operation_waiters: Vec::new(),
            dnd,
            clipboard: Clipboard::new(),
            pending: VecDeque::new(),
            pending_journal_ids: VecDeque::new(),
            active_journal_id: None,
            active_resumed: false,
            operations_journal,
            unfinished_operations,
            skip_removal_errors: false,
            skipped_removal_count: 0,
            watch_tx,
            watch_generation: 0,
            watch_ids: [0; 2],
            picker: PickMode::from_launch(launch),
            pending_selection: None,
            subscriptions: Vec::new(),
        };
        this.subscribe(cx);
        this.refresh_menu_bindings(cx);
        this.hydrate_settings(restore_paths, cx);
        this.register_watch(0, &path, cx);
        this.register_watch(1, &path, cx);
        this.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        this.sync_nav_state(cx);
        this.sync_entries(cx);
        this.spawn_watch_feed(watch_rx, cx);
        this
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pane(
        instance: usize,
        path: &Path,
        backend: &Arc<dyn Backend>,
        home: &Option<PathBuf>,
        settings: &SettingsStore,
        dnd: &Entity<DndController>,
        sort_memory: &SortMemory,
        filter_backend: &Arc<BackendFilter>,
        thumbnails: &Entity<stoa_app::thumbnail::ThumbnailCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let list = cx.new(|cx| {
            let mut list = FileList::new_with_shared_cache(
                instance,
                path.to_path_buf(),
                backend.clone(),
                dnd.clone(),
                thumbnails.clone(),
                cx,
            );
            list.set_settings(settings.clone(), cx);
            list.set_sort_memory(sort_memory.clone());
            list
        });
        list.update(cx, |list, cx| list.open(path.to_path_buf(), cx));
        let options = list.read(cx).options().clone();
        let filter = cx.new(|cx| {
            FilterBar::new(
                path.to_path_buf(),
                options,
                filter_backend.clone(),
                FILTER_INTERVAL,
                window,
                cx,
            )
        });
        let nav = cx.new(|cx| NavBar::new(path.to_path_buf(), home.clone(), false, window, cx));
        let list_focus = list.focus_handle(cx);
        filter.update(cx, |bar, _| bar.set_list_focus(list_focus.clone()));
        nav.update(cx, |bar, _| bar.set_list_focus(list_focus));
        Pane { list, nav, filter }
    }

    /// Typing on the focused list opens the search field. Registered after the
    /// workspace exists because the interceptor needs this entity's handle.
    pub(super) fn install_type_search(&mut self, cx: &mut Context<Self>) {
        let workspace = cx.entity().downgrade();
        let subscription = cx.intercept_keystrokes(move |event, window, cx| {
            let handled = workspace
                .update(cx, |this, cx| this.handle_type_search(event, window, cx))
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        self.subscriptions.push(subscription);
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        for pane in 0..2 {
            let list = self.panes[pane].list.clone();
            self.subscriptions
                .push(cx.subscribe(&list, move |this: &mut Self, _, event: &FileListEvent, cx| {
                    this.on_pane_list_event(pane, event, cx);
                }));
            let nav = self.panes[pane].nav.clone();
            self.subscriptions.push(cx.subscribe(
                &nav,
                move |this: &mut Self, _, event: &NavEvent, cx| {
                    this.on_pane_nav_event(pane, event, cx);
                },
            ));
            let filter = self.panes[pane].filter.clone();
            self.subscriptions.push(cx.subscribe(
                &filter,
                move |this: &mut Self, _, event: &FilterEvent, cx| {
                    this.on_pane_filter_event(pane, event, cx);
                },
            ));
        }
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
                let window_handle = this.window;
                let this = cx.entity().downgrade();
                defer_with_window(cx, window_handle, this, move |this, window, cx| {
                    for operation in operations {
                        this.enqueue_operation(operation, window, cx);
                    }
                });
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.keymap_service,
            |this: &mut Self, _, _: &KeymapEvent, cx| {
                this.refresh_menu_bindings(cx);
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.preview,
            |this: &mut Self, _, event: &PreviewEvent, cx| {
                this.on_preview_event(event, cx);
            },
        ));
        self.subscriptions.push(cx.subscribe(
            &self.operations_view,
            |this: &mut Self, _, event: &OperationsEvent, cx| match event {
                OperationsEvent::Pause => {
                    if let Some(id) = this.active_operation {
                        this.pause_operation(id, true, cx);
                    }
                }
                OperationsEvent::Resume => {
                    if let Some(id) = this.active_operation {
                        this.pause_operation(id, false, cx);
                    }
                }
                OperationsEvent::Cancel => {
                    if let Some(id) = this.active_operation {
                        this.cancel_operation(id, cx);
                    }
                }
                OperationsEvent::ResumeSaved(id) => this.resume_saved_operation(*id, cx),
                OperationsEvent::DiscardSaved(id) => this.discard_saved_operation(*id, cx),
                OperationsEvent::ResumeAllSaved => this.resume_all_saved(cx),
                OperationsEvent::DiscardAllSaved => this.discard_all_saved(cx),
            },
        ));
    }

    /// Menu shortcut labels and per-item open-with providers are rebuilt only
    /// when the keymap changes, never on every frame.
    fn refresh_menu_bindings(&mut self, cx: &mut Context<Self>) {
        let keymap = self.keymap_service.read(cx).keymap().clone();
        let workspace = cx.entity().downgrade();
        let open_with = std::rc::Rc::new(move |cx: &App| {
            let Some(workspace) = workspace.upgrade() else {
                return Vec::new();
            };
            let workspace = workspace.read(cx);
            let list = workspace.list.read(cx);
            let focus = list.focused_entry().cloned();
            open_with::apps_for_entries(&list.selected_entries(), focus.as_ref())
        });
        let workspace_conv = cx.entity().downgrade();
        let convert_targets = std::rc::Rc::new(move |cx: &App| {
            let Some(workspace) = workspace_conv.upgrade() else {
                return Vec::new();
            };
            let workspace = workspace.read(cx);
            let list = workspace.list.read(cx);
            let selected = list.selected_entries();
            let paths: Vec<PathBuf> = if !selected.is_empty() {
                selected
                    .into_iter()
                    .filter(|e| !e.is_dir())
                    .map(|e| e.path)
                    .collect()
            } else if let Some(focused) = list.focused_entry() {
                if !focused.is_dir() {
                    vec![focused.path.clone()]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            if paths.is_empty() {
                return Vec::new();
            }
            stoa_app::converter::common_targets(
                &paths,
                stoa_app::converter::ToolAvailability::detect(),
            )
        });
        let extensions = self.extensions.clone();
        let extension_menus = std::rc::Rc::new(move |_: &App| extensions.menus());
        let bindings = ContextMenuBindings::from_keymap(&keymap)
            .with_open_with(open_with)
            .with_convert_targets(convert_targets)
            .with_extensions(extension_menus);
        for pane in &self.panes {
            pane.list
                .update(cx, |list, _| list.set_context_menu(bindings.clone()));
        }
    }

    fn sync_entries(&self, cx: &mut Context<Self>) {
        let (selected, entries) = {
            let list = self.list.read(cx);
            (list.selected_entries(), list.entries_shared())
        };
        self.status
            .update(cx, |status, cx| status.set_selection(&selected, cx));
        self.preview
            .update(cx, |preview, cx| preview.set_selection(&selected, cx));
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

    fn sync_nav_state(&mut self, cx: &mut Context<Self>) {
        let snapshot: NavSnapshot = self.nav.read(cx).snapshot();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_nav_state(snapshot, cx));
    }

    fn refresh_pane_aliases(&mut self) {
        let pane = self.active_pane;
        self.list = self.panes[pane].list.clone();
        self.nav = self.panes[pane].nav.clone();
        self.filter = self.panes[pane].filter.clone();
    }

    /// The alias points at whichever pane is active, so its history belongs to
    /// that pane's slot on the tab.
    fn sync_active_pane_history(&mut self, cx: &App) {
        let history = self.nav.read(cx).history_state().clone();
        if self.active_pane == 0 {
            self.tabs.set_active_history(history);
        } else {
            self.tabs.set_active_secondary(history);
        }
    }

    fn snapshot_pane_histories(&mut self, cx: &App) {
        self.tabs.set_active_history(
            self.panes[self.active_pane]
                .nav
                .read(cx)
                .history_state()
                .clone(),
        );
        let secondary = if self.active_pane == 0 { 1 } else { 0 };
        let secondary_history = self.panes[secondary].nav.read(cx).history_state().clone();
        self.tabs.set_active_secondary(secondary_history);
        self.tabs.set_active_pane(self.active_pane);
    }

    fn set_active_pane(&mut self, pane: usize, cx: &mut Context<Self>) -> bool {
        let pane = pane.min(1);
        if pane == self.active_pane {
            return false;
        }
        self.sync_active_pane_history(cx);
        self.active_pane = pane;
        self.refresh_pane_aliases();
        self.tabs.set_active_pane(pane);
        self.apply_visual_settings(self.settings.snapshot(), cx);
        self.sync_search_state(cx);
        self.sync_nav_state(cx);
        self.sync_entries(cx);
        true
    }

    fn report(&self, kind: MessageKind, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toasts
            .update(cx, |toasts, cx| toasts.push(kind, message, cx));
    }

    fn report_error(&self, error: &impl std::fmt::Display, cx: &mut Context<Self>) {
        self.report(MessageKind::Error, display_text(error), cx);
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

    fn primary_entry(&self, cx: &App) -> Option<Entry> {
        let list = self.list.read(cx);
        list.focused_entry()
            .filter(|entry| entry.kind != EntryKind::Directory)
            .cloned()
            .or_else(|| {
                list.selected_entries()
                    .into_iter()
                    .find(|entry| entry.kind != EntryKind::Directory)
            })
    }

    fn launch_open_with(
        &self,
        desktop_entry: PathBuf,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::platform::open_with(&desktop_entry, &paths) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| this.report_error(&error, cx));
            }
        })
        .detach();
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        let handle = self.list.focus_handle(cx);
        window.focus(&handle, cx);
    }

    pub(super) fn finish_pick(&self, path: &Path, cx: &mut Context<Self>) {
        use std::io::Write as _;
        println!("{}", path.display());
        let _ = std::io::stdout().flush();
        cx.quit();
    }

    /// Completes picker mode: the focused entry (or the open folder) is the
    /// answer, written to stdout for the process that launched Stoa.
    pub(super) fn pick_current(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = self.picker else {
            return;
        };
        let focused = self.list.read(cx).focused_entry().cloned();
        let path = match mode {
            PickMode::Directory => match focused {
                Some(entry) if entry.kind == EntryKind::Directory => entry.path,
                _ => self.current_dir(cx),
            },
            PickMode::Any => focused
                .map(|entry| entry.path)
                .unwrap_or_else(|| self.current_dir(cx)),
        };
        self.finish_pick(&path, cx);
    }
}

pub fn open_window(
    cx: &mut App,
    path: PathBuf,
    launch: crate::platform::LaunchMode,
    restore_paths: bool,
) {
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
        sync_window_rem_size(window, cx);
        let workspace = cx.new(|cx| {
            Workspace::new(path.clone(), launch, restore_paths, window, cx)
        });
        #[cfg(feature = "profiler")]
        if let Some(config) = crate::profile::config() {
            let profile_workspace = workspace.downgrade();
            let profile_window = window.window_handle();
            cx.defer(move |cx| {
                crate::profile::run(profile_workspace, profile_window, config, cx);
            });
        }
        #[cfg(debug_assertions)]
        if std::env::var_os("STOA_DELETE_SMOKE").is_some() {
            let smoke = workspace.clone();
            let window_handle = window.window_handle();
            cx.defer(move |cx| {
                let _ = window_handle.update(cx, |_, window, cx| {
                    smoke.update(cx, |this, cx| this.run_delete_smoke(window, cx));
                });
            });
        }
        let root = cx.new(|cx| gpui_component::Root::new(workspace.clone(), window, cx));
        // Keep the file list keyboard-ready from the first frame instead of
        // waiting for the user to click it.
        workspace.update(cx, |this, cx| {
            this.install_type_search(cx);
            this.focus_list(window, cx);
        });
        root
    }) {
        eprintln!("failed to open Stoa window: {error}");
    }
}
