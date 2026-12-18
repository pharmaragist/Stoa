use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(debug_assertions)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, Focusable as _, KeystrokeEvent, MouseButton,
    MouseDownEvent, SharedString, Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use gpui_component::ActiveTheme as _;

use crate::APP_ID;
use crate::app_picker::AppPicker;
use crate::platform::{open_path, unmount_mount_point};

mod dbus;
mod dialogs;
mod events;
mod operations;
mod render;
mod tabs;
mod watch;
pub use dbus::handle_dbus_request;
use crate::actions;
use crate::chrome::{ContextMenuBindings, StatusView, SystemFreeSpace};
use crate::clipboard::{Clipboard, Operation as ClipboardOperation};
use crate::dialogs::{
    ApplyOutcome, CancelRegistry, ConflictDecision, NameDialog, NameDialogToken, OperationFailure,
    OperationId, OperationRunner, ProgressPanel, ProgressState, progress_sink_with,
};
use crate::dialogs::{open_conflict_dialog, open_delete_confirmation, open_error_dialog};
use crate::dnd::{DndController, DndEvent};
use crate::extensions::ExtensionRegistry;
use crate::filter::{BackendFilter, FilterBar, FilterEvent, SelectionSnapshot};
use crate::keymap::{KeymapEvent, KeymapService, user_keymap_path};
use crate::list::{DisplayOptions, EntryKey, FileList, FileListEvent, SortMemory, ViewMode};
use crate::nav::{HistoryState, NavBar, NavCommand, NavEvent, NavSnapshot};
use crate::open_with;
use crate::path_memory::PathMemory;
use crate::preview::PreviewView;
use crate::properties::PropertiesPopup;
use crate::settings::{SettingsEvent, SettingsPopup, SettingsSnapshot, SettingsStore};
use crate::sidebar::{SidebarEvent, SidebarView};
use crate::tabs::Tabs;
use stoa_core::api::{
    Backend, Entry, EntryKind, INVALID_UNDO_TOKEN, Operation, Plan, ProgressSink, SortDirection,
    SortKey, UndoToken, WatchSink,
};
use stoa_core::local::LocalBackend;

pub(super) fn defer_with_window(
    cx: &mut App,
    window: AnyWindowHandle,
    workspace: WeakEntity<Workspace>,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            let _ = workspace.update(cx, |workspace, cx| f(workspace, window, cx));
        });
    });
}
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

pub struct Workspace {
    window: AnyWindowHandle,
    backend: Arc<dyn Backend>,
    pub(crate) list: Entity<FileList>,
    nav: Entity<NavBar>,
    tabs: Tabs,
    filter: Entity<FilterBar>,
    status: Entity<StatusView>,
    keymap_service: Entity<KeymapService>,
    settings: SettingsStore,
    settings_popup: Option<Entity<SettingsPopup>>,
    extensions: Arc<ExtensionRegistry>,
    sidebar: Entity<SidebarView>,
    sidebar_open: bool,
    preview: Entity<PreviewView>,
    path_memory: PathMemory,
    navigation_epoch: u64,
    properties: Option<Entity<PropertiesPopup>>,
    default_app: Option<Entity<AppPicker>>,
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
        let list = cx.new(|cx| {
            let mut list = FileList::new(path.clone(), backend.clone(), dnd.clone(), cx);
            list.set_settings(settings.clone(), cx);
            list.set_sort_memory(SortMemory::load(SortMemory::default_path()));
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
        let extensions = Arc::new(ExtensionRegistry::builtin());
        let sidebar_registry = extensions.clone();
        let sidebar = cx.new(|cx| SidebarView::new(window, sidebar_registry, cx));
        sidebar.update(cx, |sidebar, _cx| sidebar.set_settings(settings.clone()));
        let preview = cx.new(|cx| PreviewView::new(cx));
        let status_backend = backend.clone();
        let status = cx.new(|_| StatusView::new(status_backend, Arc::new(SystemFreeSpace)));
        let keymap_service = cx.new(|cx| KeymapService::new(user_keymap_path(), cx));
        let list_focus = list.focus_handle(cx);
        filter.update(cx, |bar, _cx| bar.set_list_focus(list_focus.clone()));
        nav.update(cx, |bar, _cx| bar.set_list_focus(list_focus));
        let canceller = Arc::new(CancelRegistry::default());
        let runner = OperationRunner::new(backend.clone(), canceller.clone());
        let (watch_tx, watch_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, PathBuf)>();
        let tabs = Tabs::new(path.clone());
        let mut this = Self {
            window: window.window_handle(),
            backend,
            list,
            nav,
            tabs,
            filter,
            status,
            keymap_service,
            settings,
            settings_popup: None,
            extensions,
            sidebar,
            sidebar_open: true,
            preview,
            path_memory: PathMemory::new(PathMemory::default_path()),
            navigation_epoch: 0,
            properties: None,
            default_app: None,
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
            picker: PickMode::from_launch(launch),
            pending_selection: None,
            subscriptions: Vec::new(),
        };
        this.subscribe(cx);
        this.refresh_menu_bindings(cx);
        this.hydrate_settings(restore_paths, cx);
        this.register_watch(&path, cx);
        this.status
            .update(cx, |status, cx| status.set_directory(&path, cx));
        this.sync_nav_state(cx);
        this.sync_entries(cx);
        this.spawn_watch_feed(watch_rx, cx);
        this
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
                    let window_handle = this.window;
                    let this = cx.entity().downgrade();
                    defer_with_window(cx, window_handle, this, |this, window, cx| {
                        if this.filter.read(cx).is_visible() {
                            this.clear_filter(window, cx);
                        } else {
                            this.begin_filter(window, cx);
                        }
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
    }

    /// Menu shortcut labels and per-item open-with providers are rebuilt only
    /// when the keymap changes, never on every frame.
    fn refresh_menu_bindings(&mut self, cx: &mut Context<Self>) {
        let keymap = self.keymap_service.read(cx).keymap().clone();
        let list = self.list.clone();
        let open_with = std::rc::Rc::new(move |cx: &App| {
            let list = list.read(cx);
            let focus = list.focused_entry().cloned();
            open_with::apps_for_entries(&list.selected_entries(), focus.as_ref())
        });
        let extensions = self.extensions.clone();
        let extension_menus = std::rc::Rc::new(move |_: &App| extensions.menus());
        let bindings = ContextMenuBindings::from_keymap(&keymap)
            .with_open_with(open_with)
            .with_extensions(extension_menus);
        self.list
            .update(cx, |list, _| list.set_context_menu(bindings));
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
                let _ = this.update(cx, |this, cx| this.report(&error, cx));
            }
        })
        .detach();
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        let handle = self.list.focus_handle(cx);
        window.focus(&handle, cx);
    }
}

impl Workspace {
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
        use std::io::Write as _;
        println!("{}", path.display());
        let _ = std::io::stdout().flush();
        cx.quit();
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
