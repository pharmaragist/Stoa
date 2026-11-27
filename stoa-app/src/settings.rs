use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity,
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

const DEFAULT_ICON_SIZE_SCALE: f32 = 1.0;
const MIN_ICON_SIZE_SCALE: f32 = 0.75;
const MAX_ICON_SIZE_SCALE: f32 = 1.5;
const SCALE_STEP: f32 = 0.05;

fn clamp_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_ICON_SIZE_SCALE, MAX_ICON_SIZE_SCALE)
    } else {
        DEFAULT_ICON_SIZE_SCALE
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

/// Persisted, user-visible settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsSnapshot {
    pub show_icons: bool,
    pub show_thumbnails: bool,
    pub icon_size_scale: f32,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_thumbnails: false,
            icon_size_scale: DEFAULT_ICON_SIZE_SCALE,
        }
    }
}

impl SettingsSnapshot {
    fn clamped(mut self) -> Self {
        self.icon_size_scale = clamp_scale(self.icon_size_scale);
        self
    }
}

/// A cloneable handle to the settings file at `~/.config/stoa/settings.toml`.
#[derive(Clone)]
pub struct SettingsStore {
    path: PathBuf,
    values: Rc<RefCell<SettingsSnapshot>>,
}

impl SettingsStore {
    /// Returns the config path used by [`Self::load`].
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("stoa")
            .join("settings.toml")
    }

    /// Loads settings from the default path, falling back to defaults on any error.
    pub fn load() -> Self {
        Self::load_from(Self::default_path())
    }

    fn load_from(path: PathBuf) -> Self {
        let values = fs::read_to_string(&path)
            .ok()
            .and_then(|content| toml::from_str::<SettingsSnapshot>(&content).ok())
            .unwrap_or_default()
            .clamped();
        Self {
            path,
            values: Rc::new(RefCell::new(values)),
        }
    }

    #[cfg(test)]
    fn with_path(path: impl Into<PathBuf>) -> Self {
        Self::load_from(path.into())
    }

    /// Returns the current in-memory snapshot.
    pub fn snapshot(&self) -> SettingsSnapshot {
        *self.values.borrow()
    }

    /// Replaces the in-memory snapshot, clamping the icon scale to its allowed range.
    pub fn update(&self, next: SettingsSnapshot) {
        *self.values.borrow_mut() = next.clamped();
    }

    /// Persists the current snapshot as TOML by writing a sibling temp file and renaming it.
    pub fn save(&self) -> io::Result<()> {
        let encoded = toml::to_string_pretty(&*self.values.borrow())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = temp_path(&self.path);
        fs::write(&temp, encoded)?;
        if let Err(error) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(())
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
        next.icon_size_scale = value;
        self.update(next);
    }
}

/// Emitted after a settings control changes the in-memory snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingsEvent {
    Changed(SettingsSnapshot),
    Closed,
}

type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// A settings popup rendered inside a gpui-component dialog.
pub struct SettingsPopup {
    settings: SettingsStore,
    focus_handle: FocusHandle,
    on_close: Option<CloseCallback>,
    closed: bool,
}

impl SettingsPopup {
    /// Creates the popup entity and opens it as a dialog.
    pub fn new(settings: SettingsStore, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::build(settings, window, cx, None)
    }

    /// Same as [`Self::new`], with a callback invoked once on close/cancel.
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
        let focus_handle = cx.focus_handle();
        let this = cx.new(|_| Self {
            settings,
            focus_handle: focus_handle.clone(),
            on_close,
            closed: false,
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
                            cancel_content.update(cx, |this, cx| this.request_close(window, cx));
                            window.close_dialog(cx);
                        })
                        .on_action(move |_: &ConfirmDialogAction, window, cx| {
                            confirm_content.update(cx, |this, cx| this.request_close(window, cx));
                            window.close_dialog(cx);
                        })
                        .child(content.clone()),
                )
                .footer(
                    div()
                        .id("settings-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(move |_: &CancelDialogAction, window, cx| {
                            cancel_footer.update(cx, |this, cx| this.request_close(window, cx));
                            window.close_dialog(cx);
                        })
                        .on_action(move |_: &ConfirmDialogAction, window, cx| {
                            confirm_footer.update(cx, |this, cx| this.request_close(window, cx));
                            window.close_dialog(cx);
                        })
                        .child(DialogFooter::new().child(
                            Button::new("settings-done").label("Done").on_click(
                                move |_, window, cx| {
                                    done.update(cx, |this, cx| this.request_close(window, cx));
                                    window.close_dialog(cx);
                                },
                            ),
                        )),
                )
        });

        this
    }

    fn commit(
        settings: &SettingsStore,
        popup: &WeakEntity<Self>,
        next: SettingsSnapshot,
        cx: &mut App,
    ) {
        settings.update(next);
        if let Err(error) = settings.save() {
            tracing::warn!("failed to save settings: {error}");
        }
        let snapshot = settings.snapshot();
        if let Some(popup) = popup.upgrade() {
            popup.update(cx, |_, cx| {
                cx.emit(SettingsEvent::Changed(snapshot));
                cx.notify();
            });
        }
    }

    /// Emits [`SettingsEvent::Closed`] once and closes the dialog layer.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(window, cx);
        window.close_dialog(cx);
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let Some(on_close) = self.on_close.clone() {
            on_close(window, cx);
        }
        cx.emit(SettingsEvent::Closed);
        cx.notify();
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
        let snapshot = self.settings.snapshot();
        let popup = cx.weak_entity();

        let icons = self.settings.clone();
        let icons_popup = popup.clone();
        let thumbnails = self.settings.clone();
        let thumbnails_popup = popup.clone();
        let decrease = self.settings.clone();
        let decrease_popup = popup.clone();
        let increase = self.settings.clone();
        let increase_popup = popup.clone();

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
                        let mut next = icons.snapshot();
                        next.show_icons = *checked;
                        Self::commit(&icons, &icons_popup, next, cx);
                    }),
            )
            .child(
                Checkbox::new("settings-show-thumbnails")
                    .label("Show thumbnails")
                    .checked(snapshot.show_thumbnails)
                    .on_click(move |checked, _, cx| {
                        let mut next = thumbnails.snapshot();
                        next.show_thumbnails = *checked;
                        Self::commit(&thumbnails, &thumbnails_popup, next, cx);
                    }),
            )
            .child(
                div()
                    .id("settings-icon-scale")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens.spacing.md)
                    .child("Icon size")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(tokens.spacing.sm)
                            .child(Button::new("settings-scale-decrease").label("-").on_click(
                                move |_, _, cx| {
                                    let mut next = decrease.snapshot();
                                    next.icon_size_scale -= SCALE_STEP;
                                    Self::commit(&decrease, &decrease_popup, next, cx);
                                },
                            ))
                            .child(
                                div()
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(format!("{:.2}x", snapshot.icon_size_scale)),
                            )
                            .child(Button::new("settings-scale-increase").label("+").on_click(
                                move |_, _, cx| {
                                    let mut next = increase.snapshot();
                                    next.icon_size_scale += SCALE_STEP;
                                    Self::commit(&increase, &increase_popup, next, cx);
                                },
                            )),
                    ),
            )
            .focus_trap("settings-popup", &self.focus_handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_are_stable() {
        let dir = TempDir::new().unwrap();
        let store = SettingsStore::with_path(dir.path().join("settings.toml"));
        assert_eq!(
            store.snapshot(),
            SettingsSnapshot {
                show_icons: true,
                show_thumbnails: false,
                icon_size_scale: 1.0,
            }
        );
    }

    #[test]
    fn malformed_toml_falls_back_to_defaults() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.toml");
        fs::write(&path, "show_icons = [\n").unwrap();
        assert_eq!(
            SettingsStore::with_path(path).snapshot(),
            SettingsSnapshot::default()
        );
    }

    #[test]
    fn icon_scale_is_clamped() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.toml");
        let store = SettingsStore::with_path(path.clone());

        store.set_icon_size_scale(9.0);
        assert_eq!(store.snapshot().icon_size_scale, MAX_ICON_SIZE_SCALE);

        store.set_icon_size_scale(0.1);
        assert_eq!(store.snapshot().icon_size_scale, MIN_ICON_SIZE_SCALE);

        store.set_icon_size_scale(f32::NAN);
        assert_eq!(store.snapshot().icon_size_scale, DEFAULT_ICON_SIZE_SCALE);

        fs::write(&path, "icon_size_scale = 7.0\n").unwrap();
        assert_eq!(
            SettingsStore::with_path(path).snapshot().icon_size_scale,
            MAX_ICON_SIZE_SCALE
        );
    }

    #[test]
    fn save_writes_temp_then_renames() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested").join("settings.toml");
        let temp = temp_path(&path);
        fs::create_dir_all(temp.parent().unwrap()).unwrap();
        fs::write(&temp, "stale").unwrap();

        let store = SettingsStore::with_path(path.clone());
        store.update(SettingsSnapshot {
            show_icons: false,
            show_thumbnails: true,
            icon_size_scale: 1.25,
        });
        store.save().unwrap();

        assert!(!temp.exists());
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(
            toml::from_str::<SettingsSnapshot>(&saved).unwrap(),
            store.snapshot()
        );
    }

    #[test]
    fn settings_round_trip() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.toml");
        let expected = SettingsSnapshot {
            show_icons: false,
            show_thumbnails: true,
            icon_size_scale: 0.9,
        };

        let store = SettingsStore::with_path(path.clone());
        store.update(expected);
        store.save().unwrap();

        assert_eq!(SettingsStore::with_path(path).snapshot(), expected);
    }
}
