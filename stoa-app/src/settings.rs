use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, BackgroundExecutor, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, WeakEntity, Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::Disableable as _;
use gpui_component::FocusTrapElement as _;
use gpui_component::SemanticThemeTokens;
use gpui_component::WindowExt as _;
use gpui_component::button::{Button, Toggle, ToggleGroup};
use gpui_component::dialog::DialogFooter;
use gpui_component::switch::Switch;
use serde::{Deserialize, Serialize};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::chrome::{dialog_surface, dialog_title, filled as filled_button};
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

const DEFAULT_PREVIEW_WIDTH_STEPS: f32 = 14.0;
const MIN_PREVIEW_WIDTH_STEPS: f32 = 8.0;
const MAX_PREVIEW_WIDTH_STEPS: f32 = 24.0;
const PREVIEW_WIDTH_STEP: f32 = 1.0;
const SIDEBAR_WIDTH_STEP: f32 = 1.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreviewMode {
    Disabled,
    #[default]
    OnDemand,
    Always,
}

impl PreviewMode {
    pub const ALL: [Self; 3] = [Self::Disabled, Self::OnDemand, Self::Always];

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::OnDemand => "On demand",
            Self::Always => "Always",
        }
    }

    pub fn is_enabled(self) -> bool {
        self != Self::Disabled
    }
}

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

fn clamp_preview_width(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_PREVIEW_WIDTH_STEPS, MAX_PREVIEW_WIDTH_STEPS)
    } else {
        DEFAULT_PREVIEW_WIDTH_STEPS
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
    pub show_hidden: bool,
    pub preview_mode: PreviewMode,
    pub preview_width: f32,
    pub remember_paths: bool,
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
            show_hidden: false,
            preview_mode: PreviewMode::OnDemand,
            preview_width: DEFAULT_PREVIEW_WIDTH_STEPS,
            remember_paths: true,
        }
    }
}

impl SettingsSnapshot {
    fn clamped(mut self) -> Self {
        self.list_icon_size_scale = clamp_list_scale(self.list_icon_size_scale);
        self.grid_icon_size_scale = clamp_grid_scale(self.grid_icon_size_scale);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self.preview_width = clamp_preview_width(self.preview_width);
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
    sidebar_width_edited: bool,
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
            sidebar_width_edited: false,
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
        if next.sidebar_width != self.draft.sidebar_width {
            self.sidebar_width_edited = true;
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
        if !self.sidebar_width_edited {
            next.sidebar_width = external.sidebar_width;
        }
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
        if !self.sidebar_width_edited {
            restored.sidebar_width = external.sidebar_width;
        }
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
    scale_label: SharedString,
    sidebar_label: SharedString,
    preview_label: SharedString,
    focus_handle: FocusHandle,
    on_close: Option<CloseCallback>,
}

fn scale_label(snapshot: &SettingsSnapshot) -> SharedString {
    SharedString::from(format!("{:.2}x", snapshot.icon_size_scale()))
}

fn width_label(steps: f32) -> SharedString {
    SharedString::from(format!("{:.0} px", steps * 32.0))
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
        let (scale, sidebar, preview) = (
            scale_label(&original),
            width_label(original.sidebar_width),
            width_label(original.preview_width),
        );
        let this = cx.new(|_| Self {
            settings,
            session: SettingsSession::new(original),
            scale_label: scale,
            sidebar_label: sidebar,
            preview_label: preview,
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
            dialog_surface(
                dialog
                    .keyboard(false)
                    .overlay_closable(false)
                    .title(dialog_title("Settings", cx))
                    .child(
                        div()
                            .id("settings-dialog-content")
                            .w_full()
                            .min_w_0()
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
                                filled_button("settings-done", "Done", cx).on_click(
                                    move |_, window, cx| {
                                        done.update(cx, |this, cx| this.confirm(window, cx));
                                        window.close_dialog(cx);
                                    },
                                ),
                            )),
                    ),
                cx,
            )
        });

        this
    }

    fn refresh_labels(&mut self) {
        let snapshot = self.session.snapshot();
        self.scale_label = scale_label(&snapshot);
        self.sidebar_label = width_label(snapshot.sidebar_width);
        self.preview_label = width_label(snapshot.preview_width);
    }

    fn edit(&mut self, next: SettingsSnapshot, cx: &mut Context<Self>) {
        let Some(snapshot) = self.session.change(next) else {
            return;
        };
        self.refresh_labels();
        cx.emit(SettingsEvent::Changed(snapshot));
        cx.notify();
    }

    fn edit_with(&mut self, apply: impl FnOnce(&mut SettingsSnapshot), cx: &mut Context<Self>) {
        let external = self.settings.snapshot();
        let mut next = self.session.snapshot();
        if !self.session.sidebar_width_edited {
            next.sidebar_width = external.sidebar_width;
        }
        apply(&mut next);
        self.edit(next, cx);
    }

    fn step_scale(&mut self, direction: i8, cx: &mut Context<Self>) {
        let external = self.settings.snapshot();
        let draft = self.session.snapshot();
        let base = match draft.view_mode {
            ViewMode::List if self.session.list_scale_edited => draft.list_icon_size_scale,
            ViewMode::Grid if self.session.grid_scale_edited => draft.grid_icon_size_scale,
            ViewMode::List => external.list_icon_size_scale,
            ViewMode::Grid => external.grid_icon_size_scale,
        };
        let stepped = base + SCALE_STEP * direction as f32;
        self.edit_with(|next| *next.active_scale_mut() = stepped, cx);
    }

    fn step_preview_width(&mut self, direction: i8, cx: &mut Context<Self>) {
        let stepped = self.session.snapshot().preview_width + PREVIEW_WIDTH_STEP * direction as f32;
        self.edit_with(|next| next.preview_width = stepped, cx);
    }

    fn step_sidebar_width(&mut self, direction: i8, cx: &mut Context<Self>) {
        let stepped =
            self.session.snapshot().sidebar_width + SIDEBAR_WIDTH_STEP * direction as f32;
        self.edit_with(|next| next.sidebar_width = stepped, cx);
    }

    pub fn sync_external_view_mode(&mut self, view_mode: ViewMode, cx: &mut Context<Self>) {
        if self.session.view_mode_edited || self.session.draft.view_mode == view_mode {
            return;
        }
        self.session.draft.view_mode = view_mode;
        self.refresh_labels();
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
fn settings_switch(
    id: &'static str,
    label: &'static str,
    checked: bool,
    popup: WeakEntity<SettingsPopup>,
    apply: impl Fn(&mut SettingsSnapshot, bool) + 'static,
) -> Switch {
    let apply = Rc::new(apply);
    Switch::new(id)
        .checked(checked)
        .accessibility_label(label)
        .on_click(move |checked, _, cx| {
            if let Some(popup) = popup.upgrade() {
                let checked = *checked;
                popup.update(cx, |this, cx| {
                    this.edit_with(|next| apply(next, checked), cx)
                });
            }
        })
}

fn settings_toggle_group(
    id: &'static str,
    options: &'static [&'static str],
    selected: usize,
    popup: WeakEntity<SettingsPopup>,
    apply: impl Fn(&mut SettingsSnapshot, usize) + 'static,
) -> ToggleGroup {
    let apply = Rc::new(apply);
    ToggleGroup::new(id)
        .segmented()
        .single()
        .children(options.iter().enumerate().map(|(index, label)| {
            Toggle::new((id, index))
                .label(*label)
                .checked(index == selected)
        }))
        .on_click(move |checks, _, cx| {
            let Some(index) = checks.iter().position(|checked| *checked) else {
                return;
            };
            if let Some(popup) = popup.upgrade() {
                popup.update(cx, |this, cx| {
                    this.edit_with(|next| apply(next, index), cx)
                });
            }
        })
}

#[derive(Clone, Copy)]
enum Stepper {
    Scale,
    Sidebar,
    Preview,
}

fn settings_stepper(
    decrease_id: &'static str,
    increase_id: &'static str,
    value: SharedString,
    enabled: bool,
    kind: Stepper,
    popup: WeakEntity<SettingsPopup>,
    tokens: &SemanticThemeTokens,
) -> AnyElement {
    let decrease = popup.clone();
    let increase = popup;
    let step = move |this: &mut SettingsPopup, direction: i8, cx: &mut Context<SettingsPopup>| {
        match kind {
            Stepper::Scale => this.step_scale(direction, cx),
            Stepper::Sidebar => this.step_sidebar_width(direction, cx),
            Stepper::Preview => this.step_preview_width(direction, cx),
        }
    };
    let step_decrease = step;
    let step_increase = step;
    div()
        .flex()
        .items_center()
        .gap(tokens.spacing.sm)
        .child(
            Button::new(decrease_id)
                .label("-")
                .disabled(!enabled)
                .on_click(move |_, _, cx| {
                    if let Some(popup) = decrease.upgrade() {
                        popup.update(cx, |this, cx| step_decrease(this, -1, cx));
                    }
                }),
        )
        .child(
            div()
                .min_w(tokens.spacing.xxl * 2.2)
                .text_center()
                .when(!enabled, |text| {
                    text.text_color(tokens.colors.muted_foreground)
                })
                .child(value),
        )
        .child(
            Button::new(increase_id)
                .label("+")
                .disabled(!enabled)
                .on_click(move |_, _, cx| {
                    if let Some(popup) = increase.upgrade() {
                        popup.update(cx, |this, cx| step_increase(this, 1, cx));
                    }
                }),
        )
        .into_any_element()
}

impl Render for SettingsPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let snapshot = self.session.snapshot();
        let popup = cx.weak_entity();

        let row = |title: &'static str,
                   detail: &'static str,
                   control: AnyElement|
         -> AnyElement {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(tokens.spacing.lg)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.xxs)
                        .min_w_0()
                        .child(div().child(title))
                        .when(!detail.is_empty(), |text| {
                            text.child(
                                div()
                                    .text_size(tokens.typography.xs.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(detail),
                            )
                        }),
                )
                .child(div().flex_shrink_0().child(control))
                .into_any_element()
        };
        let section = |title: &'static str| {
            div()
                .pt(tokens.spacing.sm)
                .text_size(tokens.typography.sm.size)
                .text_color(tokens.colors.muted_foreground)
                .child(title)
        };

        let view_selected = match snapshot.view_mode {
            ViewMode::List => 0,
            ViewMode::Grid => 1,
        };
        let preview_selected = PreviewMode::ALL
            .iter()
            .position(|mode| *mode == snapshot.preview_mode)
            .unwrap_or(1);
        let preview_enabled = snapshot.preview_mode.is_enabled();

        div()
            .id("settings-popup")
            .track_focus(&self.focus_handle)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(tokens.spacing.md)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.md.size)
            .child(
                row(
                    "View",
                    "Layout used for folders.",
                    settings_toggle_group(
                        "settings-view-mode",
                        &["List", "Grid"],
                        view_selected,
                        popup.clone(),
                        |next, index| {
                            next.view_mode = if index == 0 {
                                ViewMode::List
                            } else {
                                ViewMode::Grid
                            };
                        },
                    )
                    .into_any_element(),
                ),
            )
            .child(row(
                match snapshot.view_mode {
                    ViewMode::List => "List icon size",
                    ViewMode::Grid => "Grid icon size",
                },
                "Scale the icons in the file view.",
                settings_stepper(
                    "settings-scale-decrease",
                    "settings-scale-increase",
                    self.scale_label.clone(),
                    true,
                    Stepper::Scale,
                    popup.clone(),
                    &tokens,
                ),
            ))
            .child(row(
                "Show icons",
                "Show file and folder icons.",
                settings_switch(
                    "settings-show-icons",
                    "Show icons",
                    snapshot.show_icons,
                    popup.clone(),
                    |next, checked| next.show_icons = checked,
                )
                .into_any_element(),
            ))
            .child(row(
                "Show thumbnails",
                "Use image and document previews instead of generic icons.",
                settings_switch(
                    "settings-show-thumbnails",
                    "Show thumbnails",
                    snapshot.show_thumbnails,
                    popup.clone(),
                    |next, checked| next.show_thumbnails = checked,
                )
                .into_any_element(),
            ))
            .child(row(
                "Show hidden files",
                "Include dotfiles and hidden entries in listings.",
                settings_switch(
                    "settings-show-hidden",
                    "Show hidden files",
                    snapshot.show_hidden,
                    popup.clone(),
                    |next, checked| next.show_hidden = checked,
                )
                .into_any_element(),
            ))
            .child(row(
                "Always show breadcrumbs",
                "Keep the full path visible in the location bar.",
                settings_switch(
                    "settings-always-show-breadcrumbs",
                    "Always show breadcrumbs",
                    snapshot.always_show_breadcrumbs,
                    popup.clone(),
                    |next, checked| next.always_show_breadcrumbs = checked,
                )
                .into_any_element(),
            ))
            .child(row(
                "Remember paths",
                "Reopen the last folder and restore back and forward history.",
                settings_switch(
                    "settings-remember-paths",
                    "Remember paths",
                    snapshot.remember_paths,
                    popup.clone(),
                    |next, checked| next.remember_paths = checked,
                )
                .into_any_element(),
            ))
            .child(section("Sidebar"))
            .child(row(
                "Sidebar width",
                "Width of the navigation sidebar.",
                settings_stepper(
                    "settings-sidebar-decrease",
                    "settings-sidebar-increase",
                    self.sidebar_label.clone(),
                    true,
                    Stepper::Sidebar,
                    popup.clone(),
                    &tokens,
                ),
            ))
            .child(section("Preview"))
            .child(row(
                "Preview sidebar",
                "When the file preview panel is shown.",
                settings_toggle_group(
                    "settings-preview-mode",
                    &["Disabled", "On demand", "Always"],
                    preview_selected,
                    popup.clone(),
                    |next, index| next.preview_mode = PreviewMode::ALL[index],
                )
                .into_any_element(),
            ))
            .child(row(
                "Preview width",
                "Width of the preview sidebar.",
                settings_stepper(
                    "settings-preview-decrease",
                    "settings-preview-increase",
                    self.preview_label.clone(),
                    preview_enabled,
                    Stepper::Preview,
                    popup,
                    &tokens,
                ),
            ))
            .focus_trap("settings-popup", &self.focus_handle)
    }
}
