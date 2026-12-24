//! Preview sidebar.
//!
//! The panel renders a small tabbed inspector (General, Permissions, Details).
//! Filesystem metadata is collected on the background executor and guarded by
//! a selection generation, so the foreground and render paths only read cached
//! display strings and never stat, format, or decode.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyWindowHandle, ClipboardItem, ClickEvent, Context, Entity, EventEmitter,
    FontWeight, ImageSource, IntoElement, MouseButton, ObjectFit, Render, SharedString,
    WeakEntity, Window, div, img, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, Size};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::tab::{Tab, TabBar};
use stoa_core::api::Entry;

use crate::app_picker::AppPicker;
use crate::archive_view::ArchiveView;
use crate::chrome::defer_with_window;
use crate::global_search::GlobalSearchView;
use crate::dialogs::{open_alert_dialog, open_confirm_dialog, open_ownership_dialog};
use crate::display::mime_essence;
use crate::file_info::{self, FileInfo};
use crate::permissions::{
    self, ApplyError, ModeState, PermissionChange, PermissionChangeKind, mode_bits,
};
use crate::settings::PreviewMode;
use crate::thumbnail::{ThumbnailCache, ThumbnailInfo, ThumbnailKey, supports_mime};

const TEXT_PREVIEW_LIMIT: u64 = 4096;

#[derive(Clone, Debug)]
pub enum PreviewEvent {
    Open(PathBuf),
    OpenWith(PathBuf),
    Rename(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewTab {
    General,
    Permissions,
    Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PermToggle {
    OwnerRead,
    OwnerWrite,
    OwnerExec,
    GroupRead,
    GroupWrite,
    GroupExec,
    OtherRead,
    OtherWrite,
    OtherExec,
    SetUid,
    SetGid,
    Sticky,
    Recursive,
}

impl PermToggle {
    fn apply(self, mode: &mut ModeState, checked: bool) {
        match self {
            Self::OwnerRead => mode.owner_read = checked,
            Self::OwnerWrite => mode.owner_write = checked,
            Self::OwnerExec => mode.owner_exec = checked,
            Self::GroupRead => mode.group_read = checked,
            Self::GroupWrite => mode.group_write = checked,
            Self::GroupExec => mode.group_exec = checked,
            Self::OtherRead => mode.other_read = checked,
            Self::OtherWrite => mode.other_write = checked,
            Self::OtherExec => mode.other_exec = checked,
            Self::SetUid => mode.setuid = checked,
            Self::SetGid => mode.setgid = checked,
            Self::Sticky => mode.sticky = checked,
            Self::Recursive => {}
        }
    }
}

/// Display strings derived from the selected entry once metadata arrives.
struct PreviewInfo {
    name: SharedString,
    path: SharedString,
    kind: SharedString,
    mime: Option<SharedString>,
    type_label: SharedString,
    open_with: SharedString,
    location: SharedString,
    link_target: Option<SharedString>,
    size: SharedString,
    size_on_disk: SharedString,
    created: SharedString,
    modified: SharedString,
    accessed: SharedString,
    file_system: SharedString,
    mounted_on: SharedString,
    mounted_from: SharedString,
    free_space: SharedString,
    user_name: SharedString,
    group_name: SharedString,
    permissions: SharedString,
    item_count: Option<SharedString>,
    mode: Option<u32>,
    uid: Option<u32>,
    is_dir: bool,
    is_symlink: bool,
}

fn dash(value: Option<String>) -> SharedString {
    value
        .filter(|text| !text.is_empty())
        .map(SharedString::from)
        .unwrap_or_else(|| SharedString::new_static("—"))
}

impl From<FileInfo> for PreviewInfo {
    fn from(info: FileInfo) -> Self {
        let kind = SharedString::from(info.kind.clone());
        let type_label = if info.is_dir {
            kind.clone()
        } else if !info.mime.is_empty() {
            SharedString::from(format!("{} ({})", info.kind, info.mime))
        } else {
            kind.clone()
        };
        let permissions = info
            .mode
            .map(|mode| {
                SharedString::from(format!(
                    "{:04o} ({})",
                    mode & 0o7777,
                    file_info::mode_string(mode)
                ))
            })
            .unwrap_or_else(|| SharedString::new_static("—"));
        Self {
            name: SharedString::from(info.name),
            path: SharedString::from(info.path),
            kind,
            mime: (!info.mime.is_empty()).then(|| SharedString::from(info.mime)),
            type_label,
            open_with: dash(info.open_with),
            location: SharedString::from(info.location),
            link_target: info.link_target.map(SharedString::from),
            size: dash(info.size),
            size_on_disk: dash(info.size_on_disk),
            created: SharedString::from(info.created),
            modified: SharedString::from(info.modified),
            accessed: SharedString::from(info.accessed),
            file_system: dash(info.file_system),
            mounted_on: dash(info.mounted_on),
            mounted_from: dash(info.mounted_from),
            free_space: dash(info.free_space),
            user_name: dash(info.user_name),
            group_name: dash(info.group_name),
            permissions,
            item_count: info.item_count.map(SharedString::from),
            mode: info.mode,
            uid: info.uid,
            is_dir: info.is_dir,
            is_symlink: info.is_symlink,
        }
    }
}

fn change_description(change: &PermissionChange) -> String {
    let mut text = match &change.kind {
        PermissionChangeKind::Mode(mode) => format!(
            "Permissions: {:o} ({})",
            mode,
            file_info::mode_string(*mode)
        ),
        PermissionChangeKind::Owner { uid, gid } => {
            let uid = uid.map(|id| id.to_string()).unwrap_or_else(|| "unchanged".to_owned());
            let gid = gid.map(|id| id.to_string()).unwrap_or_else(|| "unchanged".to_owned());
            format!("Owner: user {uid}, group {gid}")
        }
    };
    if change.recursive {
        text.push_str("\nApplied to all subfolders and their contents.");
    }
    text
}

fn permission_checkbox(
    id: &'static str,
    label: &'static str,
    checked: bool,
    disabled: bool,
    toggle: PermToggle,
    this: WeakEntity<PreviewView>,
) -> Checkbox {
    Checkbox::new(id)
        .label(label)
        .checked(checked)
        .disabled(disabled)
        .on_click(move |checked, window, cx| {
            if let Some(preview) = this.upgrade() {
                preview.update(cx, |this, cx| {
                    this.toggle_permission(toggle, *checked, window, cx)
                });
            }
        })
}

/// Compact permission cell used under the Read / Write / Execute headers.
fn permission_box(
    id: &'static str,
    name: &'static str,
    checked: bool,
    disabled: bool,
    toggle: PermToggle,
    this: WeakEntity<PreviewView>,
) -> Checkbox {
    Checkbox::new(id)
        .accessibility_label(name)
        .checked(checked)
        .disabled(disabled)
        .on_click(move |checked, window, cx| {
            if let Some(preview) = this.upgrade() {
                preview.update(cx, |this, cx| {
                    this.toggle_permission(toggle, *checked, window, cx)
                });
            }
        })
}

pub struct PreviewView {
    mode: PreviewMode,
    width_steps: f32,
    open: bool,
    show_folder_thumbnails: bool,
    window: AnyWindowHandle,
    entry: Option<Entry>,
    tab: PreviewTab,
    info: Option<PreviewInfo>,
    advanced_open: bool,
    recursive: bool,
    applying: bool,
    thumb_key: Option<ThumbnailKey>,
    text: Option<SharedString>,
    app_picker: Option<Entity<AppPicker>>,
    archive_view: Option<Entity<ArchiveView>>,
    search_view: Option<Entity<GlobalSearchView>>,
    generation: u64,
    thumbnails: Entity<ThumbnailCache>,
}

impl PreviewView {
    pub fn new(
        thumbnails: Entity<ThumbnailCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&thumbnails, |_, _, _, cx| cx.notify()).detach();
        Self {
            mode: PreviewMode::OnDemand,
            width_steps: crate::settings::SettingsSnapshot::default().preview_width,
            open: false,
            show_folder_thumbnails: false,
            window: window.window_handle(),
            entry: None,
            tab: PreviewTab::General,
            info: None,
            advanced_open: false,
            recursive: false,
            applying: false,
            thumb_key: None,
            text: None,
            app_picker: None,
            archive_view: None,
            search_view: None,
            generation: 0,
            thumbnails,
        }
    }

    pub fn width_steps(&self) -> f32 {
        self.width_steps
    }

    pub fn visible(&self) -> bool {
        match self.mode {
            PreviewMode::Disabled => false,
            PreviewMode::OnDemand => self.open,
            PreviewMode::Always => true,
        }
    }

    /// Applies settings pushed from the store or settings dialog.
    pub fn apply_settings(
        &mut self,
        mode: PreviewMode,
        width_steps: f32,
        show_folder_thumbnails: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self.mode != mode
            || (self.width_steps - width_steps).abs() >= f32::EPSILON
            || self.show_folder_thumbnails != show_folder_thumbnails;
        if !changed {
            return;
        }
        match mode {
            PreviewMode::Disabled => self.open = false,
            PreviewMode::Always => self.open = true,
            PreviewMode::OnDemand => {}
        }
        self.mode = mode;
        self.width_steps = width_steps;
        self.show_folder_thumbnails = show_folder_thumbnails;
        if !show_folder_thumbnails && self.entry.as_ref().is_some_and(Entry::is_dir) {
            self.thumb_key = None;
        }
        cx.notify();
    }

    /// On-demand toggle (Space). Does nothing in the fixed modes.
    pub fn toggle(&mut self, cx: &mut Context<Self>) -> Option<&'static str> {
        match self.mode {
            PreviewMode::OnDemand => {
                self.open = !self.open;
                cx.notify();
                None
            }
            PreviewMode::Disabled => Some("Preview is disabled in settings"),
            PreviewMode::Always => Some("Preview is always shown"),
        }
    }

    /// Ensures the inspector panel is visible (used by `Properties`).
    pub fn show(&mut self, cx: &mut Context<Self>) -> Option<&'static str> {
        match self.mode {
            PreviewMode::OnDemand => {
                if !self.open {
                    self.open = true;
                    cx.notify();
                }
                None
            }
            PreviewMode::Disabled => Some("Preview is disabled in settings"),
            PreviewMode::Always => None,
        }
    }

    pub fn show_app_picker(
        &mut self,
        title: &'static str,
        apps: Vec<crate::open_with::App>,
        mime: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&crate::open_with::App, &mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        let weak = cx.entity().downgrade();
        let picker = AppPicker::new(
            title,
            apps,
            mime,
            window,
            cx,
            move |app, _, cx| on_pick(app, cx),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.app_picker = None;
                    cx.notify();
                });
                on_close(cx);
            },
        );
        self.archive_view = None;
        self.search_view = None;
        self.app_picker = Some(picker);
        cx.notify();
    }

    pub fn show_archive(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        let weak = cx.entity().downgrade();
        let view = ArchiveView::new(path, window, cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.archive_view = None;
                cx.notify();
            });
            on_close(cx);
        });
        self.search_view = None;
        self.archive_view = Some(view);
        cx.notify();
    }

    pub fn show_global_search(
        &mut self,
        current_dir: PathBuf,
        options: crate::global_search::SearchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_open: impl Fn(PathBuf, &mut Window, &mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        let weak = cx.entity().downgrade();
        let view = GlobalSearchView::new(current_dir, options, window, cx, on_open, move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.search_view = None;
                cx.notify();
            });
            on_close(cx);
        });
        self.search_view = Some(view);
        cx.notify();
    }

    pub fn set_selection(&mut self, selected: &[Entry], cx: &mut Context<Self>) {
        let single = match selected {
            [entry] => Some(entry.clone()),
            _ => None,
        };
        if single == self.entry {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.entry = single;
        self.tab = PreviewTab::General;
        self.info = None;
        self.advanced_open = false;
        self.recursive = false;
        self.applying = false;
        self.thumb_key = None;
        self.text = None;
        self.app_picker = None;
        self.archive_view = None;
        let Some(entry) = self.entry.clone() else {
            cx.notify();
            return;
        };
        let mime = mime_essence(&entry.path);
        self.spawn_load_info(&entry, cx);
        self.request_preview(&entry, SharedString::from(mime), cx);
        cx.notify();
    }

    fn spawn_load_info(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let generation = self.generation;
        let entry = entry.clone();
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { file_info::collect(&entry) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.info = Some(PreviewInfo::from(info));
                this.applying = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn request_preview(&mut self, entry: &Entry, mime: SharedString, cx: &mut Context<Self>) {
        if supports_mime(&mime) && (self.show_folder_thumbnails || !entry.is_dir()) {
            let key = ThumbnailKey::new(&entry.path);
            let info = ThumbnailInfo {
                key: key.clone(),
                source: Arc::from(entry.path.as_path()),
                mime: mime.clone(),
            };
            self.thumbnails.update(cx, |cache, cx| {
                cache.request(&info.key, &info.source, entry.modified, &info.mime, cx);
            });
            self.thumb_key = Some(key);
            return;
        }
        if entry.is_dir() || !is_text_mime(&mime, &entry.path) {
            return;
        }
        let path = entry.path.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { read_text_preview(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.text = text;
                cx.notify();
            });
        })
        .detach();
    }

    fn needs_elevation(&self) -> bool {
        let euid = permissions::current_euid();
        if euid == 0 {
            return false;
        }
        match self.info.as_ref().and_then(|info| info.uid) {
            Some(uid) => uid != euid,
            None => true,
        }
    }

    fn toggle_permission(
        &mut self,
        toggle: PermToggle,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.applying {
            return;
        }
        if toggle == PermToggle::Recursive {
            if self.recursive != checked {
                self.recursive = checked;
                cx.notify();
            }
            return;
        }
        let Some(entry) = self.entry.clone() else {
            return;
        };
        if self.info.as_ref().is_some_and(|info| info.is_symlink) {
            return;
        }
        let Some(old_mode) = self.info.as_ref().and_then(|info| info.mode) else {
            return;
        };
        let mut state = mode_bits(old_mode);
        toggle.apply(&mut state, checked);
        let new_mode = state.to_mode();
        if new_mode == old_mode {
            return;
        }
        let recursive = self.recursive && entry.is_dir();
        let change = PermissionChange::mode(entry.path, new_mode, recursive);
        if self.needs_elevation() {
            self.prompt_elevation(change, window, cx);
            return;
        }
        // Optimistic UI; revert if the local syscall is denied or fails.
        if let Some(info) = self.info.as_mut() {
            info.mode = Some(new_mode);
        }
        self.applying = true;
        cx.notify();
        let generation = self.generation;
        let handle = self.window;
        let change_for_task = change.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { permissions::apply_local(&change_for_task) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.applying = false;
                match result {
                    Ok(()) => cx.notify(),
                    Err(ApplyError::PermissionDenied) => {
                        if let Some(info) = this.info.as_mut() {
                            info.mode = Some(old_mode);
                        }
                        cx.notify();
                        let weak = cx.entity().downgrade();
                        defer_with_window(cx, handle, weak, move |this, window, cx| {
                            this.prompt_elevation(change, window, cx)
                        });
                    }
                    Err(ApplyError::Failed(message)) => {
                        if let Some(info) = this.info.as_mut() {
                            info.mode = Some(old_mode);
                        }
                        cx.notify();
                        let weak = cx.entity().downgrade();
                        defer_with_window(cx, handle, weak, move |_this, window, cx| {
                            open_alert_dialog(
                                window,
                                cx,
                                SharedString::new_static("Permission change failed"),
                                SharedString::from(message),
                                |_, _| {},
                            );
                        });
                    }
                }
            });
        })
        .detach();
    }

    fn open_ownership(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.applying {
            return;
        }
        let Some(info) = self.info.as_ref() else {
            return;
        };
        if info.is_symlink {
            return;
        }
        let user = info.user_name.clone();
        let group = info.group_name.clone();
        let this = cx.entity().downgrade();
        open_ownership_dialog(
            window,
            cx,
            user,
            group,
            move |user, group, _window, app| {
                let this = this.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |this, cx| {
                        this.begin_ownership(user.clone(), group.clone(), cx)
                    });
                });
            },
            |_, _| {},
        );
    }

    fn begin_ownership(
        &mut self,
        user: SharedString,
        group: SharedString,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entry.clone() else {
            return;
        };
        let handle = self.window;
        if user.trim().is_empty() || group.trim().is_empty() {
            let this = cx.entity().downgrade();
            defer_with_window(cx, handle, this, |_this, window, cx| {
                open_alert_dialog(
                    window,
                    cx,
                    SharedString::new_static("Change ownership"),
                    SharedString::new_static("Enter both a user and a group."),
                    |_, _| {},
                );
            });
            return;
        }
        let generation = self.generation;
        let user_text = user.to_string();
        let group_text = group.to_string();
        self.applying = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (uid, gid) = cx
                .background_executor()
                .spawn(async move {
                    (
                        permissions::resolve_user(&user_text),
                        permissions::resolve_group(&group_text),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.applying = false;
                match (uid, gid) {
                    (Some(uid), Some(gid)) => {
                        let recursive = this.recursive && entry.is_dir();
                        let change = PermissionChange::owner(entry.path.clone(), Some(uid), Some(gid), recursive);
                        let weak = cx.entity().downgrade();
                        defer_with_window(cx, handle, weak, move |this, window, cx| {
                            this.prompt_elevation(change, window, cx)
                        });
                    }
                    _ => {
                        cx.notify();
                        let weak = cx.entity().downgrade();
                        defer_with_window(cx, handle, weak, |_this, window, cx| {
                            open_alert_dialog(
                                window,
                                cx,
                                SharedString::new_static("Change ownership"),
                                SharedString::new_static("Unknown user or group."),
                                |_, _| {},
                            );
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// First of two assurance dialogs for an administratively privileged change.
    fn prompt_elevation(
        &mut self,
        change: PermissionChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = self.window;
        let this = cx.entity().downgrade();
        let change_for_second = change.clone();
        let message = SharedString::from(format!(
            "{}\nChanging these permissions requires administrator privileges.",
            change_description(&change)
        ));
        open_confirm_dialog(
            window,
            cx,
            SharedString::new_static("Administrator privileges required"),
            message,
            SharedString::new_static("Continue"),
            move |_, app| {
                let this = this.clone();
                let change = change_for_second.clone();
                app.defer(move |app| {
                    let _ = handle.update(app, |_, window, app| {
                        let _ = this.update(app, |this, cx| {
                            this.confirm_elevation(change, window, cx)
                        });
                    });
                });
            },
            |_, _| {},
        );
    }

    fn confirm_elevation(
        &mut self,
        change: PermissionChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let change_for_apply = change.clone();
        let message = SharedString::from(format!(
            "{}\nStoa will ask the system for administrator authentication and apply the change as root.",
            change_description(&change)
        ));
        open_confirm_dialog(
            window,
            cx,
            SharedString::new_static("Confirm administrator action"),
            message,
            SharedString::new_static("Authenticate"),
            move |_, app| {
                let this = this.clone();
                let change = change_for_apply.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |this, cx| this.run_elevated(change.clone(), cx));
                });
            },
            |_, _| {},
        );
    }

    fn run_elevated(&mut self, change: PermissionChange, cx: &mut Context<Self>) {
        let Some(entry) = self.entry.clone() else {
            return;
        };
        let generation = self.generation;
        let handle = self.window;
        self.applying = true;
        cx.notify();
        let change_for_task = change.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::elevated::apply_permissions(&change_for_task) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        match change.kind {
                            PermissionChangeKind::Mode(mode) => {
                                if let Some(info) = this.info.as_mut() {
                                    info.mode = Some(mode);
                                }
                                this.applying = false;
                                cx.notify();
                            }
                            PermissionChangeKind::Owner { .. } => {
                                this.spawn_load_info(&entry, cx);
                                cx.notify();
                            }
                        }
                    }
                    Err(message) => {
                        this.applying = false;
                        cx.notify();
                        let weak = cx.entity().downgrade();
                        defer_with_window(cx, handle, weak, move |_this, window, cx| {
                            open_alert_dialog(
                                window,
                                cx,
                                SharedString::new_static("Permission change failed"),
                                SharedString::from(message),
                                |_, _| {},
                            );
                        });
                    }
                }
            });
        })
        .detach();
    }

    fn render_tabs(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = match self.tab {
            PreviewTab::General => 0,
            PreviewTab::Permissions => 1,
            PreviewTab::Details => 2,
        };
        let weak = cx.entity().downgrade();
        TabBar::new("preview-tabs")
            .underline()
            .w_full()
            .px(tokens.spacing.lg)
            .selected_index(selected)
            .on_click(move |index, _, cx| {
                let next = match index {
                    0 => PreviewTab::General,
                    1 => PreviewTab::Permissions,
                    _ => PreviewTab::Details,
                };
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        if this.tab != next {
                            this.tab = next;
                            cx.notify();
                        }
                    });
                }
            })
            .child(Tab::new().label("General").flex_1())
            .child(Tab::new().label("Permissions").flex_1())
            .child(Tab::new().label("Details").flex_1())
            .into_any_element()
    }

    fn tab_scroll(
        id: &'static str,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> gpui_component::scroll::Scrollable<gpui::Stateful<gpui::Div>> {
        let spacing = &tokens.spacing;
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(spacing.lg)
            .flex()
            .flex_col()
            .gap(spacing.lg)
    }

    fn section_group(tokens: &gpui_component::SemanticThemeTokens) -> gpui::Div {
        div().flex().flex_col().gap(tokens.spacing.sm)
    }

    fn section_title(
        label: &'static str,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        div()
            .pb(tokens.spacing.xxs)
            .text_size(tokens.typography.md.size)
            .line_height(tokens.typography.md.line_height)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tokens.colors.foreground)
            .child(label)
            .into_any_element()
    }

    fn loading_label(tokens: &gpui_component::SemanticThemeTokens) -> AnyElement {
        div()
            .text_size(tokens.typography.md.size)
            .line_height(tokens.typography.md.line_height)
            .text_color(tokens.colors.muted_foreground)
            .child("Loading…")
            .into_any_element()
    }

    fn row(
        label: &'static str,
        value: SharedString,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap(tokens.spacing.md)
            .min_w_0()
            .w_full()
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(tokens.typography.md.size)
                    .line_height(tokens.typography.md.line_height)
                    .text_color(tokens.colors.muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(tokens.typography.md.size)
                    .line_height(tokens.typography.md.line_height)
                    .text_color(tokens.colors.foreground)
                    .text_right()
                    .whitespace_normal()
                    .child(value),
            )
            .into_any_element()
    }

    fn divider(tokens: &gpui_component::SemanticThemeTokens) -> AnyElement {
        div()
            .w_full()
            .h(tokens.spacing.hairline)
            .flex_shrink_0()
            .bg(tokens.colors.border.opacity(0.65))
            .into_any_element()
    }

    fn preview_body(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let spacing = &tokens.spacing;
        let thumbnail = self
            .thumb_key
            .as_ref()
            .and_then(|key| self.thumbnails.read(cx).resource(key));
        if let Some(source) = thumbnail {
            return Some(
                div()
                    .w_full()
                    .h(px(190.))
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        img(ImageSource::Resource(source))
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element(),
            );
        }
        if let Some(text) = self.text.clone() {
            return Some(
                div()
                    .id("preview-text")
                    .w_full()
                    .h(px(190.))
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(spacing.sm)
                    .text_size(tokens.typography.mono_md.size)
                    .line_height(tokens.typography.mono_md.line_height)
                    .font_family(tokens.typography.mono.clone())
                    .text_color(tokens.colors.foreground)
                    .whitespace_normal()
                    .child(text)
                    .into_any_element(),
            );
        }
        None
    }

    fn render_actions(
        &self,
        entry: &Entry,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let spacing = &tokens.spacing;
        let path = entry.path.clone();
        let open_label: SharedString = if entry.is_dir() {
            SharedString::new_static("Open folder")
        } else {
            SharedString::new_static("Open")
        };
        let open_path = path.clone();
        let open_with_path = path.clone();
        let archive_path = path.clone();
        let is_archive = !entry.is_dir() && crate::archive::is_archive(&entry.path);
        let rename_path = path.clone();
        let copy_text = path.to_string_lossy().into_owned();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(spacing.sm)
            .child(
                Button::new("preview-action-open")
                    .label(open_label)
                    .ghost()
                    .with_size(Size::Medium)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::Open(open_path.clone()));
                    })),
            )
            .when(is_archive, |bar| {
                bar.child(
                    Button::new("preview-action-archive")
                        .icon(
                            gpui_component::Icon::default()
                                .path(gpui_kit_assets::IconName::FolderPlus.path()),
                        )
                        .label("Extract…")
                        .ghost()
                        .with_size(Size::Medium)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.show_archive(archive_path.clone(), window, cx, |_| {});
                        })),
                )
            })
            .child(
                Button::new("preview-action-open-with")
                    .label("Open with…")
                    .ghost()
                    .with_size(Size::Medium)
                    .disabled(entry.is_dir())
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::OpenWith(open_with_path.clone()));
                    })),
            )
            .child(
                Button::new("preview-action-rename")
                    .label("Rename")
                    .ghost()
                    .with_size(Size::Medium)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::Rename(rename_path.clone()));
                    })),
            )
            .child(
                Button::new("preview-action-copy-path")
                    .label("Copy path")
                    .ghost()
                    .with_size(Size::Medium)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                    })),
            )
            .into_any_element()
    }

    fn render_general(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = Self::tab_scroll("preview-general", tokens);
        if let Some(body) = self.preview_body(tokens, cx) {
            column = column.child(body);
        }
        if let Some(entry) = self.entry.as_ref() {
            column = column.child(self.render_actions(entry, tokens, cx));
        }
        if let Some(info) = self.info.as_ref() {
            column = column
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Name", info.name.clone(), tokens))
                        .child(Self::row("Type", info.type_label.clone(), tokens))
                        .child(Self::row("Open with", info.open_with.clone(), tokens))
                        .child(Self::row("Location", info.location.clone(), tokens))
                        .when_some(info.link_target.clone(), |this, target| {
                            this.child(Self::row("Link to", target, tokens))
                        }),
                )
                .child(Self::divider(tokens))
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Size", info.size.clone(), tokens))
                        .child(Self::row("Size on disk", info.size_on_disk.clone(), tokens))
                        .child(Self::row("Created", info.created.clone(), tokens))
                        .child(Self::row("Modified", info.modified.clone(), tokens))
                        .child(Self::row("Accessed", info.accessed.clone(), tokens)),
                )
                .child(Self::divider(tokens))
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("File system", info.file_system.clone(), tokens))
                        .child(Self::row("Mounted on", info.mounted_on.clone(), tokens))
                        .child(Self::row("Mounted from", info.mounted_from.clone(), tokens))
                        .child(Self::row("Free space", info.free_space.clone(), tokens)),
                );
        } else {
            column = column.child(Self::loading_label(tokens));
        }
        column.into_any_element()
    }

    fn render_permissions(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let spacing = &tokens.spacing;
        let mut column = Self::tab_scroll("preview-permissions", tokens);
        let Some(info) = self.info.as_ref() else {
            return column.child(Self::loading_label(tokens)).into_any_element();
        };
        let mode = info.mode.map(mode_bits).unwrap_or_default();
        let has_mode = info.mode.is_some();
        let editable = !info.is_symlink;
        let disabled = self.applying || !has_mode || !editable;
        let weak = cx.entity().downgrade();

        let header = |label: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .text_center()
                .text_size(tokens.typography.sm.size)
                .line_height(tokens.typography.sm.line_height)
                .text_color(tokens.colors.muted_foreground)
                .child(label)
        };
        let access_row = |label: &'static str,
                          read_id: &'static str,
                          write_id: &'static str,
                          exec_id: &'static str,
                          read_name: &'static str,
                          write_name: &'static str,
                          exec_name: &'static str,
                          read: bool,
                          write: bool,
                          exec: bool,
                          read_toggle: PermToggle,
                          write_toggle: PermToggle,
                          exec_toggle: PermToggle,
                          weak: WeakEntity<PreviewView>| {
            div()
                .flex()
                .items_center()
                .gap(spacing.sm)
                .min_w_0()
                .child(
                    div()
                        .w(px(72.))
                        .flex_shrink_0()
                        .text_size(tokens.typography.md.size)
                        .line_height(tokens.typography.md.line_height)
                        .text_color(tokens.colors.foreground)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(permission_box(
                            read_id,
                            read_name,
                            read,
                            disabled,
                            read_toggle,
                            weak.clone(),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(permission_box(
                            write_id,
                            write_name,
                            write,
                            disabled,
                            write_toggle,
                            weak.clone(),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(permission_box(
                            exec_id,
                            exec_name,
                            exec,
                            disabled,
                            exec_toggle,
                            weak,
                        )),
                )
                .into_any_element()
        };

        column = column
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spacing.sm)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spacing.sm)
                            .child(div().w(px(72.)).flex_shrink_0())
                            .child(header("Read"))
                            .child(header("Write"))
                            .child(header("Execute")),
                    )
                    .child(access_row(
                        "Owner",
                        "perm-owner-read",
                        "perm-owner-write",
                        "perm-owner-exec",
                        "Owner read",
                        "Owner write",
                        "Owner execute",
                        mode.owner_read,
                        mode.owner_write,
                        mode.owner_exec,
                        PermToggle::OwnerRead,
                        PermToggle::OwnerWrite,
                        PermToggle::OwnerExec,
                        weak.clone(),
                    ))
                    .child(access_row(
                        "Group",
                        "perm-group-read",
                        "perm-group-write",
                        "perm-group-exec",
                        "Group read",
                        "Group write",
                        "Group execute",
                        mode.group_read,
                        mode.group_write,
                        mode.group_exec,
                        PermToggle::GroupRead,
                        PermToggle::GroupWrite,
                        PermToggle::GroupExec,
                        weak.clone(),
                    ))
                    .child(access_row(
                        "Others",
                        "perm-other-read",
                        "perm-other-write",
                        "perm-other-exec",
                        "Others read",
                        "Others write",
                        "Others execute",
                        mode.other_read,
                        mode.other_write,
                        mode.other_exec,
                        PermToggle::OtherRead,
                        PermToggle::OtherWrite,
                        PermToggle::OtherExec,
                        weak.clone(),
                    )),
            )
            .when(info.is_dir, |column| {
                column.child(Self::divider(tokens)).child(
                    Self::section_group(tokens)
                        .child(permission_checkbox(
                            "perm-delete-rename",
                            "Delete or rename",
                            mode.sticky,
                            disabled,
                            PermToggle::Sticky,
                            weak.clone(),
                        ))
                        .child(
                            div()
                                .text_size(tokens.typography.sm.size)
                                .line_height(tokens.typography.sm.line_height)
                                .text_color(tokens.colors.muted_foreground)
                                .whitespace_normal()
                                .child("Only the owner can delete or rename items in this folder."),
                        ),
                )
            })
            .child(Self::divider(tokens))
            .child(
                Self::section_group(tokens)
                    .child(
                        div()
                            .id("perm-advanced-toggle")
                            .flex()
                            .items_center()
                            .gap(spacing.xs)
                            .cursor_pointer()
                            .text_size(tokens.typography.sm.size)
                            .line_height(tokens.typography.sm.line_height)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.colors.muted_foreground)
                            .hover(|style| style.text_color(tokens.colors.foreground))
                            .child(if self.advanced_open {
                                "Advanced Permissions ▾"
                            } else {
                                "Advanced Permissions ▸"
                            })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.advanced_open = !this.advanced_open;
                                cx.notify();
                            })),
                    )
                    .when(self.advanced_open, |group| {
                        group
                            .child(permission_checkbox(
                                "perm-setuid",
                                "Set owner ID (setuid)",
                                mode.setuid,
                                disabled,
                                PermToggle::SetUid,
                                weak.clone(),
                            ))
                            .child(permission_checkbox(
                                "perm-setgid",
                                "Set group ID (setgid)",
                                mode.setgid,
                                disabled,
                                PermToggle::SetGid,
                                weak.clone(),
                            ))
                    }),
            )
            .child(Self::divider(tokens))
            .child(
                Self::section_group(tokens)
                    .child(Self::section_title("Ownership", tokens))
                    .child(Self::row("User", info.user_name.clone(), tokens))
                    .child(Self::row("Group", info.group_name.clone(), tokens))
                    .child(
                        div().pt(spacing.xs).child(
                            Button::new("preview-change-ownership")
                                .label("Change ownership…")
                                .ghost()
                                .with_size(Size::Medium)
                                .disabled(self.applying || !editable)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_ownership(window, cx);
                                })),
                        ),
                    )
                    .child(
                        div().pt(spacing.xs).child(
                            Checkbox::new("perm-recursive")
                                .label("Apply changes to all subfolders and their contents")
                                .checked(self.recursive)
                                .disabled(self.applying || !info.is_dir || !editable)
                                .on_click({
                                    let weak = weak.clone();
                                    move |checked, window, cx| {
                                        if let Some(preview) = weak.upgrade() {
                                            preview.update(cx, |this, cx| {
                                                this.toggle_permission(
                                                    PermToggle::Recursive,
                                                    *checked,
                                                    window,
                                                    cx,
                                                )
                                            });
                                        }
                                    }
                                }),
                        ),
                    ),
            );
        if self.applying {
            column = column.child(
                div()
                    .text_size(tokens.typography.sm.size)
                    .line_height(tokens.typography.sm.line_height)
                    .text_color(tokens.colors.muted_foreground)
                    .child("Applying…"),
            );
        }
        column.into_any_element()
    }

    fn render_details(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
    ) -> AnyElement {
        let mut column = Self::tab_scroll("preview-details", tokens);
        if let Some(info) = self.info.as_ref() {
            column = column
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Name", info.name.clone(), tokens))
                        .child(Self::row("Type", info.kind.clone(), tokens))
                        .when_some(info.mime.clone(), |this, mime| {
                            this.child(Self::row("MIME type", mime, tokens))
                        })
                        .when_some(info.link_target.clone(), |this, target| {
                            this.child(Self::row("Link to", target, tokens))
                        })
                        .when_some(info.item_count.clone(), |this, count| {
                            this.child(Self::row("Contents", count, tokens))
                        }),
                )
                .child(Self::divider(tokens))
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Location", info.location.clone(), tokens))
                        .child(Self::row("Full path", info.path.clone(), tokens))
                        .child(Self::row("Size", info.size.clone(), tokens))
                        .child(Self::row("Size on disk", info.size_on_disk.clone(), tokens)),
                )
                .child(Self::divider(tokens))
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Permissions", info.permissions.clone(), tokens))
                        .child(Self::row("Owner", info.user_name.clone(), tokens))
                        .child(Self::row("Group", info.group_name.clone(), tokens)),
                )
                .child(Self::divider(tokens))
                .child(
                    Self::section_group(tokens)
                        .child(Self::row("Created", info.created.clone(), tokens))
                        .child(Self::row("Modified", info.modified.clone(), tokens))
                        .child(Self::row("Accessed", info.accessed.clone(), tokens)),
                );
        } else {
            column = column.child(Self::loading_label(tokens));
        }
        column.into_any_element()
    }
}

fn is_text_mime(mime: &str, path: &Path) -> bool {
    if mime.starts_with("text/") {
        return true;
    }
    let supported = [
        "application/json",
        "application/xml",
        "application/toml",
        "application/x-shellscript",
        "application/x-yaml",
        "application/javascript",
        "application/x-desktop",
    ];
    if supported.contains(&mime) {
        return true;
    }
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "toml" | "md" | "txt" | "json" | "yaml" | "yml" | "sh" | "py" | "js" | "ts"
                | "css" | "html" | "ini" | "conf" | "log" | "desktop"
        )
    )
}

/// Reads at most [`TEXT_PREVIEW_LIMIT`] bytes off the foreground. Invalid UTF-8
/// is replaced instead of rejecting the whole preview.
fn read_text_preview(path: &Path) -> Option<SharedString> {
    let file = std::fs::File::open(path).ok()?;
    let mut buffer = Vec::new();
    file.take(TEXT_PREVIEW_LIMIT).read_to_end(&mut buffer).ok()?;
    if buffer.is_empty() {
        return Some(SharedString::default());
    }
    Some(SharedString::from(
        String::from_utf8_lossy(&buffer).into_owned(),
    ))
}

impl EventEmitter<PreviewEvent> for PreviewView {}

impl Render for PreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let spring_policy = cx.theme().motion_tokens().spring_move;
        let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
        if let Some(search) = self.search_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(search)
            } else {
                let offset = gpui_base::spring(
                    "preview-search-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-search-fade",
                    1.0_f32,
                    spring_policy,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                div()
                    .size_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .opacity(opacity)
                    .relative()
                    .left(px(offset))
                    .child(search)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
        if let Some(archive) = self.archive_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(archive)
            } else {
                let offset = gpui_base::spring(
                    "preview-archive-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-archive-fade",
                    1.0_f32,
                    spring_policy,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                div()
                    .size_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .opacity(opacity)
                    .relative()
                    .left(px(offset))
                    .child(archive)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
        if let Some(picker) = self.app_picker.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(picker)
            } else {
                let offset = gpui_base::spring(
                    "preview-picker-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-picker-fade",
                    1.0_f32,
                    spring_policy,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                div()
                    .size_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .opacity(opacity)
                    .relative()
                    .left(px(offset))
                    .child(picker)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
        let Some(_entry) = self.entry.as_ref().map(Clone::clone) else {
            return div()
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .child(crate::chrome::placeholder(
                    &tokens,
                    gpui_kit_assets::IconName::ListTodo,
                    "Nothing selected",
                    "Select a file to see its preview.",
                ))
                .into_any_element();
        };
        let tabs = self.render_tabs(&tokens, cx);
        let content = match self.tab {
            PreviewTab::General => self.render_general(&tokens, cx),
            PreviewTab::Permissions => self.render_permissions(&tokens, cx),
            PreviewTab::Details => self.render_details(&tokens),
        };
        let body = if reduced {
            div().flex_1().min_h_0().flex().flex_col().child(content)
        } else {
            let tab_key = match self.tab {
                PreviewTab::General => "preview-tab-general",
                PreviewTab::Permissions => "preview-tab-permissions",
                PreviewTab::Details => "preview-tab-details",
            };
            let fade = gpui_base::spring(
                (tab_key, "fade"),
                1.0_f32,
                spring_policy,
                window,
                cx,
            )
            .clamp(0.0, 1.0);
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .opacity(fade)
                .child(content)
        };
        div()
            .id("preview-panel")
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_l(tokens.spacing.hairline)
            .border_color(tokens.colors.border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tabs)
            .child(body)
            .into_any_element()
    }
}
