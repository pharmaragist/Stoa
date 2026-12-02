use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, AppContext as _, BackgroundExecutor, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::FocusTrapElement as _;
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogFooter;
use serde::{Deserialize, Serialize};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::dialogs::DIALOG_CONTEXT;
use crate::list::ViewMode;

const APP_ID: &str = "stoa";
const SETTINGS_FILE: &str = "settings.toml";

const DEFAULT_LIST_ICON_SCALE: f32 = 1.0;
const MIN_LIST_ICON_SCALE: f32 = 0.5;
const MAX_LIST_ICON_SCALE: f32 = 1.5;
const DEFAULT_GRID_ICON_SCALE: f32 = 1.0;
const MIN_GRID_ICON_SCALE: f32 = 0.5;
const MAX_GRID_ICON_SCALE: f32 = 6.0;
const SCALE_STEP: f32 = 0.05;

pub const LIST_ICON_VISIBILITY_MIN_SCALE: f32 = 0.6;
#[allow(dead_code)]
pub const ICON_VISIBILITY_MIN_SCALE: f32 = LIST_ICON_VISIBILITY_MIN_SCALE;

const DEFAULT_SIDEBAR_WIDTH_STEPS: f32 = 10.0;
const MIN_SIDEBAR_WIDTH_STEPS: f32 = 6.0;
const MAX_SIDEBAR_WIDTH_STEPS: f32 = 16.0;

fn clamp_list_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_LIST_ICON_SCALE, MAX_LIST_ICON_SCALE)
    } else {
        DEFAULT_LIST_ICON_SCALE
    }
}

fn clamp_grid_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_GRID_ICON_SCALE, MAX_GRID_ICON_SCALE)
    } else {
        DEFAULT_GRID_ICON_SCALE
    }
}

fn clamp_sidebar_width(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_SIDEBAR_WIDTH_STEPS, MAX_SIDEBAR_WIDTH_STEPS)
    } else {
        DEFAULT_SIDEBAR_WIDTH_STEPS
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path.with_extension("tmp");
    };
    let mut temp = OsString::from(".");
    temp.push(name);
    temp.push(".tmp");
    path.with_file_name(temp)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsSnapshot {
    pub show_icons: bool,
    pub show_thumbnails: bool,
    #[serde(alias = "icon_size_scale")]
    pub list_icon_size_scale: f32,
    pub grid_icon_size_scale: f32,
    pub view_mode: ViewMode,
    pub sidebar_width: f32,
    pub always_show_breadcrumbs: bool,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_thumbnails: false,
            list_icon_size_scale: DEFAULT_LIST_ICON_SCALE,
            grid_icon_size_scale: DEFAULT_GRID_ICON_SCALE,
            view_mode: ViewMode::List,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH_STEPS,
            always_show_breadcrumbs: false,
        }
    }
}

impl SettingsSnapshot {
    fn clamped(mut self) -> Self {
        self.list_icon_size_scale = clamp_list_scale(self.list_icon_size_scale);
        self.grid_icon_size_scale = clamp_grid_scale(self.grid_icon_size_scale);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self
    }

    pub fn icon_size_scale(self) -> f32 {
        match self.view_mode {
            ViewMode::List => self.list_icon_size_scale,
            ViewMode::Grid => self.grid_icon_size_scale,
        }
    }

    fn active_scale_mut(&mut self) -> &mut f32 {
        match self.view_mode {
            ViewMode::List => &mut self.list_icon_size_scale,
            ViewMode::Grid => &mut self.grid_icon_size_scale,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SettingsSession {
    original: SettingsSnapshot,
    draft: SettingsSnapshot,
    closed: bool,
    list_scale_edited: bool,
    grid_scale_edited: bool,
    view_mode_edited: bool,
}

impl SettingsSession {
    fn new(original: SettingsSnapshot) -> Self {
        Self {
            original,
            draft: original,
            closed: false,
            list_scale_edited: false,
            grid_scale_edited: false,
            view_mode_edited: false,
        }
    }

    fn snapshot(&self) -> SettingsSnapshot {
        self.draft
    }

    fn change(&mut self, next: SettingsSnapshot) -> Option<SettingsSnapshot> {
        if self.closed {
            return None;
        }
        let next = next.clamped();
        if next == self.draft {
            return None;
        }
        if next.list_icon_size_scale != self.draft.list_icon_size_scale {
            self.list_scale_edited = true;
        }
        if next.grid_icon_size_scale != self.draft.grid_icon_size_scale {
            self.grid_scale_edited = true;
        }
        if next.view_mode != self.draft.view_mode {
            self.view_mode_edited = true;
        }
        self.draft = next;
        Some(self.draft)
    }

    fn confirm(&mut self, external: SettingsSnapshot) -> Option<SettingsSnapshot> {
        if self.closed {
            return None;
        }
        self.closed = true;
        let mut next = self.draft.clamped();
        if !self.list_scale_edited {
            next.list_icon_size_scale = external.list_icon_size_scale;
        }
        if !self.grid_scale_edited {
            next.grid_icon_size_scale = external.grid_icon_size_scale;
        }
        if !self.view_mode_edited {
            next.view_mode = external.view_mode;
        }
        next.sidebar_width = external.sidebar_width;
        self.draft = next;
        Some(next)
    }

    fn cancel(&mut self, external: SettingsSnapshot) -> Option<SettingsSnapshot> {
        if self.closed {
            return None;
        }
        self.closed = true;
        let mut restored = self.original;
        restored.list_icon_size_scale = external.list_icon_size_scale;
        restored.grid_icon_size_scale = external.grid_icon_size_scale;
        restored.view_mode = external.view_mode;
        restored.sidebar_width = external.sidebar_width;
        self.draft = restored;
        Some(restored)
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}

#[derive(Clone)]
pub struct SettingsStore {
    path: PathBuf,
    values: Rc<RefCell<SettingsSnapshot>>,
    write_epoch: Arc<AtomicU64>,
    write_lock: Arc<Mutex<()>>,
}

impl SettingsStore {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_ID)
            .join(SETTINGS_FILE)
    }

    pub fn config_search_paths() -> Vec<PathBuf> {
        let mut paths = vec![Self::default_path()];
        if let Some(dir) = dirs::config_dir() {
            let candidate = dir.join(APP_ID).join(SETTINGS_FILE);
            if candidate.exists() {
                paths.push(candidate);
            }
        }
        paths.dedup();
        paths
    }

    #[cfg(test)]
    fn load_from(path: PathBuf) -> Self {
        let values = Self::read_snapshot(&path);
        Self::from_values(path, values)
    }

    fn from_values(path: PathBuf, values: SettingsSnapshot) -> Self {
        Self {
            path,
            values: Rc::new(RefCell::new(values.clamped())),
            write_epoch: Arc::new(AtomicU64::new(0)),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn read_snapshot(path: &Path) -> SettingsSnapshot {
        let candidate = if path.exists() {
            Some(path.to_path_buf())
        } else if path == Self::default_path() {
            dirs::config_dir().map(|dir| dir.join(APP_ID).join(SETTINGS_FILE))
        } else {
            None
        };

        candidate
            .and_then(|file| fs::read_to_string(file).ok())
            .and_then(|content| toml::from_str::<SettingsSnapshot>(&content).ok())
            .unwrap_or_default()
            .clamped()
    }

    pub fn deferred() -> Self {
        Self::from_values(Self::default_path(), SettingsSnapshot::default())
    }

    #[cfg(test)]
    fn with_path(path: impl Into<PathBuf>) -> Self {
        Self::load_from(path.into())
    }

    pub fn snapshot(&self) -> SettingsSnapshot {
        *self.values.borrow()
    }

    pub fn is_dirty(&self) -> bool {
        self.write_epoch.load(Ordering::SeqCst) > 0
    }

    pub fn encoded(&self) -> io::Result<Vec<u8>> {
        toml::to_string_pretty(&*self.values.borrow())
            .map(String::into_bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn write_encoded(path: &Path, bytes: &[u8]) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = temp_path(path);
        fs::write(&temp, bytes)?;
        if let Err(error) = fs::rename(&temp, path) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(())
    }

    pub fn update(&self, next: SettingsSnapshot) {
        *self.values.borrow_mut() = next.clamped();
    }

    pub fn queue_write(&self, executor: &BackgroundExecutor) {
        let bytes = match self.encoded() {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!("failed to encode settings: {error}");
                return;
            }
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        executor
            .spawn(async move {
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = Self::write_encoded(&path, &bytes) {
                    tracing::warn!("failed to save settings: {error}");
                }
            })
            .detach();
    }

    pub fn queue_write_debounced(&self, executor: &BackgroundExecutor) {
        const DEBOUNCE: Duration = Duration::from_millis(250);
        let bytes = match self.encoded() {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!("failed to encode settings: {error}");
                return;
            }
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        let timer_executor = executor.clone();
        executor
            .spawn(async move {
                timer_executor.timer(DEBOUNCE).await;
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = Self::write_encoded(&path, &bytes) {
                    tracing::warn!("failed to save settings: {error}");
                }
            })
            .detach();
    }

    pub fn save(&self) -> io::Result<()> {
        let bytes = self.encoded()?;
        self.write_epoch.fetch_add(1, Ordering::SeqCst);
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::write_encoded(&self.path, &bytes)
    }

    pub fn toggle_icons(&self) {
        let mut next = self.snapshot();
        next.show_icons = !next.show_icons;
        self.update(next);
    }

    pub fn toggle_thumbnails(&self) {
        let mut next = self.snapshot();
        next.show_thumbnails = !next.show_thumbnails;
        self.update(next);
    }

    pub fn set_icon_size_scale(&self, value: f32) {
        let mut next = self.snapshot();
        *next.active_scale_mut() = value;
        self.update(next);
    }

    pub fn step_icon_size_scale(&self, direction: i8) -> SettingsSnapshot {
        let mut next = self.snapshot();
        *next.active_scale_mut() += SCALE_STEP * direction as f32;
        self.update(next);
        self.snapshot()
    }
}

fn restore(settings: &SettingsStore, snapshot: SettingsSnapshot) -> SettingsSnapshot {
    settings.update(snapshot);
    settings.snapshot()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingsEvent {
    Changed(SettingsSnapshot),
    Closed,
}

type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

pub struct SettingsPopup {
    settings: SettingsStore,
    session: SettingsSession,
    focus_handle: FocusHandle,
    on_close: Option<CloseCallback>,
}

impl SettingsPopup {
    pub fn new(settings: SettingsStore, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::build(settings, window, cx, None)
    }

    pub fn with_close_callback(
        settings: SettingsStore,
        window: &mut Window,
        cx: &mut App,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        Self::build(settings, window, cx, Some(Rc::new(on_close)))
    }

    fn build(
        settings: SettingsStore,
        window: &mut Window,
        cx: &mut App,
        on_close: Option<CloseCallback>,
    ) -> Entity<Self> {
        let original = settings.snapshot();
        let focus_handle = cx.focus_handle();
        let this = cx.new(|_| Self {
            settings,
            session: SettingsSession::new(original),
            focus_handle: focus_handle.clone(),
            on_close,
        });
        let popup = this.clone();
        let first_focus = Cell::new(true);
        let content = this.clone();
        let cancel_content = this.clone();
        let confirm_content = this.clone();
        let cancel_footer = this.clone();
        let confirm_footer = this.clone();
        let done_footer = this.clone();

        window.open_dialog(cx, move |dialog, window, cx| {
            if first_focus.replace(false) {
                popup.focus_handle(cx).focus(window, cx);
            }
            let cancel_content = cancel_content.clone();
            let confirm_content = confirm_content.clone();
            let cancel_footer = cancel_footer.clone();
            let confirm_footer = confirm_footer.clone();
            let done = done_footer.clone();
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title("Settings")
                .child(
                    div()
                        .id("settings-dialog-content")
                        .track_focus(&focus_handle)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(move |_: &CancelDialogAction, window, cx| {
                            cancel_content.update(cx, |this, cx| this.cancel(window, cx));
                            window.close_dialog(cx);
                        })
                        .on_action(move |_: &ConfirmDialogAction, window, cx| {
                            confirm_content.update(cx, |this, cx| this.confirm(window, cx));
                            window.close_dialog(cx);
                        })
                        .child(content.clone()),
                )
                .footer(
                    div()
                        .id("settings-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(move |_: &CancelDialogAction, window, cx| {
                            cancel_footer.update(cx, |this, cx| this.cancel(window, cx));
                            window.close_dialog(cx);
                        })
                        .on_action(move |_: &ConfirmDialogAction, window, cx| {
                            confirm_footer.update(cx, |this, cx| this.confirm(window, cx));
                            window.close_dialog(cx);
                        })
                        .child(DialogFooter::new().child(
                            Button::new("settings-done").label("Done").on_click(
                                move |_, window, cx| {
                                    done.update(cx, |this, cx| this.confirm(window, cx));
                                    window.close_dialog(cx);
                                },
                            ),
                        )),
                )
        });

        this
    }

    fn edit(&mut self, next: SettingsSnapshot, cx: &mut Context<Self>) {
        let Some(snapshot) = self.session.change(next) else {
            return;
        };
        cx.emit(SettingsEvent::Changed(snapshot));
        cx.notify();
    }

    fn step_scale(&mut self, direction: i8, cx: &mut Context<Self>) {
        let external = self.settings.snapshot();
        let mut next = self.session.snapshot();
        let base = match next.view_mode {
            ViewMode::List => {
                if self.session.list_scale_edited {
                    next.list_icon_size_scale
                } else {
                    external.list_icon_size_scale
                }
            }
            ViewMode::Grid => {
                if self.session.grid_scale_edited {
                    next.grid_icon_size_scale
                } else {
                    external.grid_icon_size_scale
                }
            }
        };
        let stepped = base + SCALE_STEP * direction as f32;
        match next.view_mode {
            ViewMode::List => next.list_icon_size_scale = stepped,
            ViewMode::Grid => next.grid_icon_size_scale = stepped,
        }
        next.sidebar_width = external.sidebar_width;
        self.edit(next, cx);
    }

    pub fn sync_external_view_mode(&mut self, view_mode: ViewMode, cx: &mut Context<Self>) {
        if self.session.view_mode_edited || self.session.draft.view_mode == view_mode {
            return;
        }
        self.session.draft.view_mode = view_mode;
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let external = self.settings.snapshot();
        let Some(next) = self.session.confirm(external) else {
            return;
        };
        self.settings.update(next);
        self.settings.queue_write(cx.background_executor());
        let snapshot = self.settings.snapshot();
        self.finish(window, cx, snapshot);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let external = self.settings.snapshot();
        let Some(original) = self.session.cancel(external) else {
            return;
        };
        let snapshot = restore(&self.settings, original);
        self.finish(window, cx, snapshot);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(window, cx);
        window.close_dialog(cx);
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>, snapshot: SettingsSnapshot) {
        cx.emit(SettingsEvent::Changed(snapshot));
        if let Some(on_close) = self.on_close.take() {
            on_close(window, cx);
        }
        cx.emit(SettingsEvent::Closed);
        cx.notify();
    }

    pub fn is_closed(&self) -> bool {
        self.session.is_closed()
    }
}

impl EventEmitter<SettingsEvent> for SettingsPopup {}

impl Focusable for SettingsPopup {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let snapshot = self.session.snapshot();
        let popup = cx.weak_entity();

        let icons = popup.clone();
        let thumbnails = popup.clone();
        let grid = popup.clone();
        let breadcrumbs = popup.clone();
        let decrease = popup.clone();
        let increase = popup.clone();

        div()
            .id("settings-popup")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .gap(tokens.spacing.md)
            .p(tokens.spacing.lg)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .child(
                Checkbox::new("settings-show-icons")
                    .label("Show icons")
                    .checked(snapshot.show_icons)
                    .on_click(move |checked, _, cx| {
                        if let Some(popup) = icons.upgrade() {
                            popup.update(cx, |this, cx| {
                                let mut next = this.session.snapshot();
                                next.show_icons = *checked;
                                this.edit(next, cx);
                            });
                        }
                    }),
            )
            .child(
                Checkbox::new("settings-show-thumbnails")
                    .label("Show thumbnails")
                    .checked(snapshot.show_thumbnails)
                    .on_click(move |checked, _, cx| {
                        if let Some(popup) = thumbnails.upgrade() {
                            popup.update(cx, |this, cx| {
                                let mut next = this.session.snapshot();
                                next.show_thumbnails = *checked;
                                this.edit(next, cx);
                            });
                        }
                    }),
            )
            .child(
                Checkbox::new("settings-grid-view")
                    .label("Grid view")
                    .checked(snapshot.view_mode == ViewMode::Grid)
                    .on_click(move |checked, _, cx| {
                        if let Some(popup) = grid.upgrade() {
                            popup.update(cx, |this, cx| {
                                let mut next = this.session.snapshot();
                                next.view_mode = if *checked {
                                    ViewMode::Grid
                                } else {
                                    ViewMode::List
                                };
                                this.edit(next, cx);
                            });
                        }
                    }),
            )
            .child(
                Checkbox::new("settings-always-show-breadcrumbs")
                    .label("Always show breadcrumbs")
                    .checked(snapshot.always_show_breadcrumbs)
                    .on_click(move |checked, _, cx| {
                        if let Some(popup) = breadcrumbs.upgrade() {
                            popup.update(cx, |this, cx| {
                                let mut next = this.session.snapshot();
                                next.always_show_breadcrumbs = *checked;
                                this.edit(next, cx);
                            });
                        }
                    }),
            )
            .child(
                div()
                    .id("settings-icon-scale")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens.spacing.md)
                    .child(match snapshot.view_mode {
                        ViewMode::List => "List icon size",
                        ViewMode::Grid => "Grid icon size",
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(tokens.spacing.sm)
                            .child(Button::new("settings-scale-decrease").label("-").on_click(
                                move |_, _, cx| {
                                    if let Some(popup) = decrease.upgrade() {
                                        popup.update(cx, |this, cx| this.step_scale(-1, cx));
                                    }
                                },
                            ))
                            .child(
                                div()
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(format!("{:.2}x", snapshot.icon_size_scale())),
                            )
                            .child(Button::new("settings-scale-increase").label("+").on_click(
                                move |_, _, cx| {
                                    if let Some(popup) = increase.upgrade() {
                                        popup.update(cx, |this, cx| this.step_scale(1, cx));
                                    }
                                },
                            )),
                    ),
            )
            .focus_trap("settings-popup", &self.focus_handle)
    }
}
