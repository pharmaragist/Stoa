//! Preview sidebar.
//!
//! The panel renders a small tabbed inspector (General, Permissions, Details).
//! Filesystem metadata is collected on the background executor and guarded by
//! a selection generation, so the foreground and render paths only read cached
//! display strings and never stat, format, or decode.

use std::cell::Cell;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyWindowHandle, Bounds, ClickEvent, ClipboardItem, Context, Entity, EventEmitter,
    FontWeight, ImageSource, IntoElement, MouseButton, MouseDownEvent, ObjectFit, Pixels, Render,
    RenderImage, SharedString, WeakEntity, Window, canvas, div, img, px, relative,
};
use gpui_component::ActiveTheme as _;
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, Size};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::ScrollableElement as _;
use stoa_core::api::Entry;

use crate::app_picker::AppPicker;
use crate::archive_view::ArchiveView;
use crate::chrome::{
    SidebarPillState, defer_with_window, render_pill_tabs, render_section_heading,
    render_usage_bar,
};
use crate::converter_view::ConverterView;
use crate::disk_cleanup::{CleanupScope, DiskCleanupView};
use crate::global_search::GlobalSearchView;
use crate::keybindings_view::KeybindingsView;
use crate::settings_view::SettingsView;
use crate::tools_view::{ToolTab, ToolsView};
use crate::dialogs::{open_alert_dialog, open_confirm_dialog, open_ownership_dialog};
use crate::display::mime_essence;
use crate::file_info::{self, FileInfo};
use crate::media_player::{MediaPlayer, PlayerSnapshot, format_timestamp};
use crate::permissions::{
    self, ApplyError, ModeState, PermissionChange, PermissionChangeKind, mode_bits,
};
use crate::preview_tools::{FileChecksums, compute_checksums};
use crate::settings::{PreviewMode, SettingsSnapshot, SettingsStore};
use crate::thumbnail::{ThumbnailCache, ThumbnailInfo, ThumbnailKey, supports_mime};

const TEXT_PREVIEW_LIMIT: u64 = 4096;

#[derive(Clone, Debug)]
pub enum PreviewEvent {
    Open(PathBuf),
    OpenWith(PathBuf),
    Rename(PathBuf),
    DiskCleanup(Option<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewTab {
    General,
    Permissions,
    Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PreviewSection {
    Information,
    SizeAndDates,
    Storage,
    Access,
    Special,
    Ownership,
    Identity,
    LocationAndSize,
    PermissionsAndOwner,
    Dates,
    Checksums,
}

const PREVIEW_TAB_LABELS: &[&str] = &["General", "Permissions", "Details"];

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
    storage_used: Option<f32>,
    storage_summary: Option<SharedString>,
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
        let (storage_used, storage_summary) = match (info.total_bytes, info.available_bytes) {
            (Some(total), Some(available)) if total > 0 => {
                let used = (1.0 - available as f32 / total as f32).clamp(0.0, 1.0);
                let summary = SharedString::from(format!(
                    "{} free of {}",
                    crate::display::format_size(available),
                    crate::display::format_size(total)
                ));
                (Some(used), Some(summary))
            }
            _ => (None, None),
        };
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
            storage_used,
            storage_summary,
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
    tab_pill: SidebarPillState,
    collapsed: HashSet<PreviewSection>,
    info: Option<PreviewInfo>,
    recursive: bool,
    applying: bool,
    thumb_key: Option<ThumbnailKey>,
    text: Option<SharedString>,
    media_is_video: Option<bool>,
    media_player: Option<MediaPlayer>,
    media_frame: Option<Arc<RenderImage>>,
    media_snapshot: PlayerSnapshot,
    media_pos_label: SharedString,
    media_dur_label: SharedString,
    media_pos_sec: u64,
    media_dur_sec: u64,
    media_poll_active: bool,
    media_error: Option<SharedString>,
    seek_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    checksums: Option<FileChecksums>,
    checksums_loading: bool,
    checksum_verify_status: Option<SharedString>,
    app_picker: Option<Entity<AppPicker>>,
    archive_view: Option<Entity<ArchiveView>>,
    search_view: Option<Entity<GlobalSearchView>>,
    cleanup_view: Option<Entity<DiskCleanupView>>,
    settings_view: Option<Entity<SettingsView>>,
    keybindings_view: Option<Entity<KeybindingsView>>,
    converter_view: Option<Entity<ConverterView>>,
    tools_view: Option<Entity<ToolsView>>,
    generation: u64,
    load_cancel: Arc<AtomicBool>,
    loaded_for_current: bool,
    thumbnails: Entity<ThumbnailCache>,
}

impl PreviewView {
    pub fn new(
        thumbnails: Entity<ThumbnailCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&thumbnails, |this, _, _, cx| {
            if this.visible() && this.thumb_key.is_some() {
                cx.notify();
            }
        })
        .detach();
        Self {
            mode: PreviewMode::OnDemand,
            width_steps: crate::settings::SettingsSnapshot::default().preview_width,
            open: false,
            show_folder_thumbnails: false,
            window: window.window_handle(),
            entry: None,
            tab: PreviewTab::General,
            tab_pill: SidebarPillState::new(0),
            collapsed: HashSet::from([PreviewSection::Special]),
            info: None,
            recursive: false,
            applying: false,
            thumb_key: None,
            text: None,
            media_is_video: None,
            media_player: None,
            media_frame: None,
            media_snapshot: PlayerSnapshot::default(),
            media_pos_label: SharedString::new_static("0:00"),
            media_dur_label: SharedString::new_static("0:00"),
            media_pos_sec: 0,
            media_dur_sec: 0,
            media_poll_active: false,
            media_error: None,
            seek_bounds: Rc::new(Cell::new(None)),
            checksums: None,
            checksums_loading: false,
            checksum_verify_status: None,
            app_picker: None,
            archive_view: None,
            search_view: None,
            cleanup_view: None,
            settings_view: None,
            keybindings_view: None,
            converter_view: None,
            tools_view: None,
            generation: 0,
            load_cancel: Arc::new(AtomicBool::new(false)),
            loaded_for_current: false,
            thumbnails,
        }
    }

    fn cancel_pending_load(&mut self) -> Arc<AtomicBool> {
        self.load_cancel.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        self.load_cancel = next.clone();
        next
    }

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.visible() || self.loaded_for_current {
            return;
        }
        let Some(entry) = self.entry.clone() else {
            return;
        };
        self.loaded_for_current = true;
        let mime = mime_essence(&entry.path);
        self.spawn_load_info(&entry, cx);
        self.request_preview(&entry, SharedString::from(mime), cx);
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
        let was_visible = self.visible();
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
        if !self.visible() {
            self.cancel_pending_load();
            self.stop_media(cx);
        } else if !was_visible {
            self.ensure_loaded(cx);
        }
        cx.notify();
    }

    /// On-demand toggle (Space). Does nothing in the fixed modes.
    pub fn toggle(&mut self, cx: &mut Context<Self>) -> Option<&'static str> {
        match self.mode {
            PreviewMode::OnDemand => {
                self.open = !self.open;
                if self.open {
                    self.ensure_loaded(cx);
                } else {
                    self.cancel_pending_load();
                    self.stop_media(cx);
                }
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
                    self.ensure_loaded(cx);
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
        self.cleanup_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        self.tools_view = None;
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
        self.cleanup_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        self.tools_view = None;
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
        self.cleanup_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        self.tools_view = None;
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

    pub fn show_disk_cleanup(
        &mut self,
        current_dir: PathBuf,
        initial_scope: CleanupScope,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_reveal: impl Fn(PathBuf, &mut Window, &mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        self.search_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        self.tools_view = None;
        let weak = cx.entity().downgrade();
        let view = DiskCleanupView::new(
            current_dir,
            initial_scope,
            window,
            cx,
            on_reveal,
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.cleanup_view = None;
                    cx.notify();
                });
                on_close(cx);
            },
        );
        self.cleanup_view = Some(view);
        cx.notify();
    }

    pub fn show_settings(
        &mut self,
        settings: SettingsStore,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_change: impl Fn(SettingsSnapshot, &mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        self.search_view = None;
        self.cleanup_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        self.tools_view = None;
        if let Some(existing) = self.settings_view.clone() {
            existing.update(cx, |view, cx| {
                view.sync_external(window, cx);
                view.focus_panel(window, cx);
            });
            cx.notify();
            return;
        }
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            SettingsView::new(settings, window, cx, on_change, move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.settings_view = None;
                    cx.notify();
                });
                on_close(cx);
            })
        });
        view.update(cx, |settings_view, cx| settings_view.focus_panel(window, cx));
        self.settings_view = Some(view);
        cx.notify();
    }

    pub fn sync_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.settings_view.clone() {
            view.update(cx, |settings_view, cx| settings_view.sync_external(window, cx));
        }
    }

    pub fn show_keybindings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        self.search_view = None;
        self.cleanup_view = None;
        self.settings_view = None;
        self.converter_view = None;
        if let Some(existing) = self.keybindings_view.clone() {
            existing.update(cx, |view, cx| view.focus_search(window, cx));
            cx.notify();
            return;
        }
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            KeybindingsView::new(window, cx, move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.keybindings_view = None;
                    cx.notify();
                });
                on_close(cx);
            })
        });
        view.update(cx, |kb_view, cx| kb_view.focus_search(window, cx));
        self.keybindings_view = Some(view);
        cx.notify();
    }

    pub fn show_converter(
        &mut self,
        sources: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_done: impl Fn(&mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        self.search_view = None;
        self.cleanup_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            ConverterView::new(sources, window, cx, on_done, move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.converter_view = None;
                    cx.notify();
                });
                on_close(cx);
            })
        });
        view.update(cx, |conv_view, cx| conv_view.focus_panel(window, cx));
        self.converter_view = Some(view);
        cx.notify();
    }

    pub fn show_tools(
        &mut self,
        tab: ToolTab,
        current_dir: PathBuf,
        selected_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_done: impl Fn(&mut gpui::App) + 'static,
        on_close: impl Fn(&mut gpui::App) + 'static,
    ) {
        self.show(cx);
        self.app_picker = None;
        self.archive_view = None;
        self.search_view = None;
        self.cleanup_view = None;
        self.settings_view = None;
        self.keybindings_view = None;
        self.converter_view = None;
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            ToolsView::new(tab, current_dir, selected_paths, window, cx, on_done, move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.tools_view = None;
                    cx.notify();
                });
                on_close(cx);
            })
        });
        view.update(cx, |tools_view, cx| tools_view.focus_panel(window, cx));
        self.tools_view = Some(view);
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
        self.cancel_pending_load();
        self.entry = single;
        self.loaded_for_current = false;
        self.tab = PreviewTab::General;
        self.tab_pill.select(0);
        self.info = None;
        self.recursive = false;
        self.applying = false;
        self.thumb_key = None;
        self.checksums = None;
        self.checksums_loading = false;
        self.checksum_verify_status = None;
        self.text = None;
        self.media_is_video = None;
        self.stop_media(cx);
        self.app_picker = None;
        self.archive_view = None;
        if !self.visible() {
            return;
        }
        if self.entry.is_none() {
            cx.notify();
            return;
        }
        self.ensure_loaded(cx);
        cx.notify();
    }

    fn spawn_load_info(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let generation = self.generation;
        let cancel = self.load_cancel.clone();
        let entry = entry.clone();
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { file_info::collect_cancellable(&entry, &cancel) })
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

    fn stop_media(&mut self, cx: &mut Context<Self>) {
        self.media_player = None;
        self.media_poll_active = false;
        self.media_snapshot = PlayerSnapshot::default();
        self.media_pos_label = SharedString::new_static("0:00");
        self.media_dur_label = SharedString::new_static("0:00");
        self.media_pos_sec = 0;
        self.media_dur_sec = 0;
        self.media_error = None;
        self.seek_bounds.set(None);
        if let Some(prev) = self.media_frame.take() {
            let _ = self.window.update(cx, |_, window, _| {
                let _ = window.drop_image(prev);
            });
        }
    }

    fn start_or_toggle_media(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.media_player {
            player.toggle_pause();
            self.ensure_media_poll(cx);
            return;
        }
        let (Some(entry), Some(is_video)) = (self.entry.as_ref(), self.media_is_video) else {
            return;
        };
        let path = entry.path.clone();
        match MediaPlayer::start(path, is_video, false) {
            Ok(player) => {
                self.media_error = None;
                self.media_player = Some(player);
                self.ensure_media_poll(cx);
                cx.notify();
            }
            Err(err) => {
                self.media_error = Some(SharedString::from(err));
                cx.notify();
            }
        }
    }

    fn ensure_media_poll(&mut self, cx: &mut Context<Self>) {
        if self.media_poll_active || self.media_player.is_none() {
            return;
        }
        self.media_poll_active = true;
        let is_video = self.media_player.as_ref().is_some_and(MediaPlayer::is_video);
        let interval = Duration::from_millis(if is_video { 33 } else { 150 });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        let Some(player) = &this.media_player else {
                            this.media_poll_active = false;
                            return false;
                        };
                        let (snap, frame) = player.poll();
                        let mut changed = false;
                        if let Some((w, h, bytes)) = frame
                            && let Some(rgba) = image::RgbaImage::from_raw(w, h, bytes)
                        {
                            let next = Arc::new(RenderImage::new([image::Frame::new(rgba)]));
                            if let Some(prev) = this.media_frame.replace(next) {
                                let _ = this.window.update(cx, |_, window, _| {
                                    let _ = window.drop_image(prev);
                                });
                            }
                            changed = true;
                        }
                        let pos_sec = snap.position.max(0.0).floor() as u64;
                        let dur_sec = snap.duration.max(0.0).floor() as u64;
                        if pos_sec != this.media_pos_sec {
                            this.media_pos_sec = pos_sec;
                            this.media_pos_label = SharedString::from(format_timestamp(snap.position));
                            changed = true;
                        }
                        if dur_sec != this.media_dur_sec {
                            this.media_dur_sec = dur_sec;
                            this.media_dur_label = SharedString::from(format_timestamp(snap.duration));
                            changed = true;
                        }
                        if snap.playing != this.media_snapshot.playing
                            || snap.muted != this.media_snapshot.muted
                            || snap.ended != this.media_snapshot.ended
                            || snap.error != this.media_snapshot.error
                        {
                            if let Some(err) = snap.error.as_ref() {
                                this.media_error = Some(SharedString::from(err.clone()));
                            }
                            changed = true;
                        }
                        let keep = snap.error.is_none();
                        this.media_snapshot = snap;
                        if changed {
                            cx.notify();
                        }
                        if !keep {
                            this.media_poll_active = false;
                        }
                        keep
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn request_preview(&mut self, entry: &Entry, mime: SharedString, cx: &mut Context<Self>) {
        self.media_is_video = if mime.starts_with("video/") {
            Some(true)
        } else if mime.starts_with("audio/") {
            Some(false)
        } else {
            None
        };
        if self.media_is_video == Some(false) && self.media_player.is_none() {
            match MediaPlayer::start(entry.path.clone(), false, true) {
                Ok(player) => {
                    self.media_error = None;
                    self.media_player = Some(player);
                    self.ensure_media_poll(cx);
                }
                Err(err) => {
                    self.media_error = Some(SharedString::from(err));
                }
            }
        }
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

    fn start_checksums(&mut self, cx: &mut Context<Self>) {
        if self.checksums_loading {
            return;
        }
        let Some(entry) = self.entry.clone() else {
            return;
        };
        if entry.is_dir() {
            return;
        }
        let generation = self.generation;
        self.checksums_loading = true;
        self.checksum_verify_status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { compute_checksums(&entry.path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.checksums_loading = false;
                match result {
                    Ok(cs) => this.checksums = Some(cs),
                    Err(err) => this.checksum_verify_status = Some(SharedString::from(err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_clipboard_checksum(&mut self, cx: &mut Context<Self>) {
        let Some(cs) = self.checksums.as_ref() else {
            return;
        };
        let clip_text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        if clip_text.trim().is_empty() {
            self.checksum_verify_status = Some(SharedString::new_static("Clipboard is empty"));
        } else if let Some(algo) = cs.verify(&clip_text) {
            self.checksum_verify_status = Some(SharedString::from(format!("✓ Matches {algo}")));
        } else {
            self.checksum_verify_status = Some(SharedString::new_static("✗ Does not match"));
        }
        cx.notify();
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

    fn section_heading(
        &self,
        id: &'static str,
        section: PreviewSection,
        label: &'static str,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.collapsed.contains(&section);
        let weak = cx.entity().downgrade();
        render_section_heading(id, label, collapsed, tokens, move |_, _, cx| {
            if let Some(view) = weak.upgrade() {
                view.update(cx, |this, cx| {
                    if !this.collapsed.remove(&section) {
                        this.collapsed.insert(section);
                    }
                    cx.notify();
                });
            }
        })
    }

    fn render_tabs(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        reduced: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.entity().downgrade();
        render_pill_tabs(
            "preview-tabs",
            PREVIEW_TAB_LABELS,
            &self.tab_pill,
            tokens,
            reduced,
            move |index, _, _, cx| {
                let next = match index {
                    0 => PreviewTab::General,
                    1 => PreviewTab::Permissions,
                    _ => PreviewTab::Details,
                };
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        if this.tab_pill.select(index) || this.tab != next {
                            this.tab = next;
                            cx.notify();
                        }
                    });
                }
            },
        )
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
            .pt(spacing.md)
            .pb(spacing.xl)
            .flex()
            .flex_col()
            .gap(spacing.xs)
    }

    fn loading_label(tokens: &gpui_component::SemanticThemeTokens) -> AnyElement {
        div()
            .mx(tokens.spacing.md)
            .px(tokens.spacing.lg)
            .py(tokens.spacing.md)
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
        let hover = tokens.colors.muted.alpha(0.5);
        div()
            .mx(tokens.spacing.md)
            .px(tokens.spacing.lg)
            .py(tokens.spacing.sm)
            .rounded(tokens.radius.full)
            .hover(move |s| s.bg(hover))
            .flex()
            .items_start()
            .justify_between()
            .gap(tokens.spacing.lg)
            .min_w_0()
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
                    .font_weight(tokens.typography.md.weight)
                    .text_color(tokens.colors.foreground)
                    .text_right()
                    .whitespace_normal()
                    .child(value),
            )
            .into_any_element()
    }

    fn render_media_controls(
        &self,
        is_video: bool,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let spacing = &tokens.spacing;
        let active = self.media_player.is_some();
        let show_bar = active || !is_video;
        let playing = active && self.media_snapshot.playing;
        let muted = active && self.media_snapshot.muted;
        let pct = self.media_snapshot.progress_fraction();
        let seek_bounds = self.seek_bounds.clone();
        let duration = self.media_snapshot.duration;
        let (play_icon, play_tooltip) = if playing {
            (gpui_kit_assets::IconName::Pause, "Pause")
        } else if active && self.media_snapshot.ended {
            (gpui_kit_assets::IconName::RotateCcw, "Replay")
        } else if is_video {
            (gpui_kit_assets::IconName::Play, "Play video")
        } else {
            (gpui_kit_assets::IconName::Play, "Play audio")
        };

        let mut bar = div()
            .mx(spacing.md)
            .mb(spacing.md)
            .px(spacing.md)
            .py(spacing.sm)
            .rounded(tokens.radius.lg)
            .bg(tokens.colors.muted.alpha(0.35))
            .flex()
            .flex_col()
            .gap(spacing.sm);

        if show_bar {
            bar = bar
                .child(
                    div()
                        .id("preview-media-seek")
                        .relative()
                        .w_full()
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(bounds) = seek_bounds.get()
                                    && bounds.size.width > Pixels::ZERO
                                    && duration > 0.0
                                {
                                    let x = (event.position.x - bounds.origin.x).as_f32();
                                    let w = bounds.size.width.as_f32();
                                    let frac = (x / w).clamp(0.0, 1.0) as f64;
                                    if let Some(player) = &this.media_player {
                                        player.seek_absolute(duration * frac);
                                    }
                                    this.media_snapshot.position = duration * frac;
                                    this.media_pos_sec = (duration * frac).floor() as u64;
                                    this.media_pos_label =
                                        SharedString::from(format_timestamp(duration * frac));
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(6.))
                                .rounded_full()
                                .bg(tokens.colors.muted_foreground.alpha(0.28))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(pct))
                                        .rounded_full()
                                        .bg(tokens.colors.primary),
                                ),
                        )
                        .child(
                            canvas(
                                {
                                    let bounds_cell = self.seek_bounds.clone();
                                    move |bounds, _, _| {
                                        bounds_cell.set(Some(bounds));
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(tokens.typography.xs.size)
                        .text_color(tokens.colors.muted_foreground)
                        .child(self.media_pos_label.clone())
                        .child(self.media_dur_label.clone()),
                );
        }

        let mut controls = div()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(spacing.sm);

        if show_bar {
            controls = controls.child(
                Button::new("preview-media-back")
                    .ghost()
                    .rounded_full()
                    .with_size(Size::Small)
                    .w(px(34.))
                    .h(px(34.))
                    .tooltip("Back 5s")
                    .disabled(!active)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                        if let Some(player) = &this.media_player {
                            player.seek_relative(-5.0);
                        }
                    }))
                    .child(
                        gpui_component::Icon::empty()
                            .path(gpui_kit_assets::IconName::Rewind.path())
                            .w(px(16.))
                            .h(px(16.)),
                    ),
            );
        }

        controls = controls.child(
            Button::new("preview-media-play")
                .primary()
                .rounded_full()
                .with_size(Size::Small)
                .w(px(40.))
                .h(px(40.))
                .tooltip(play_tooltip)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.start_or_toggle_media(cx);
                }))
                .child(
                    gpui_component::Icon::empty()
                        .path(play_icon.path())
                        .w(px(18.))
                        .h(px(18.)),
                ),
        );

        if show_bar {
            let (mute_icon, mute_tooltip) = if muted {
                (gpui_kit_assets::IconName::VolumeX, "Unmute")
            } else {
                (gpui_kit_assets::IconName::Volume2, "Mute")
            };
            controls = controls
                .child(
                    Button::new("preview-media-fwd")
                        .ghost()
                        .rounded_full()
                        .with_size(Size::Small)
                        .w(px(34.))
                        .h(px(34.))
                        .tooltip("Forward 5s")
                        .disabled(!active)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                            if let Some(player) = &this.media_player {
                                player.seek_relative(5.0);
                            }
                        }))
                        .child(
                            gpui_component::Icon::empty()
                                .path(gpui_kit_assets::IconName::FastForward.path())
                                .w(px(16.))
                                .h(px(16.)),
                        ),
                )
                .child(
                    Button::new("preview-media-mute")
                        .ghost()
                        .rounded_full()
                        .with_size(Size::Small)
                        .w(px(34.))
                        .h(px(34.))
                        .tooltip(mute_tooltip)
                        .disabled(!active)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                            if let Some(player) = &this.media_player {
                                player.toggle_mute();
                            }
                        }))
                        .child(
                            gpui_component::Icon::empty()
                                .path(mute_icon.path())
                                .w(px(16.))
                                .h(px(16.)),
                        ),
                );
        }

        bar = bar.child(controls);

        if let Some(err) = self.media_error.clone() {
            bar = bar.child(
                div()
                    .text_size(tokens.typography.xs.size)
                    .text_color(tokens.colors.destructive)
                    .whitespace_normal()
                    .child(err),
            );
        }

        bar.into_any_element()
    }

    fn preview_body(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let spacing = &tokens.spacing;
        if let Some(is_video) = self.media_is_video {
            let thumbnail = self
                .thumb_key
                .as_ref()
                .and_then(|key| self.thumbnails.read(cx).resource(key));
            let visual: AnyElement = if is_video && let Some(frame) = self.media_frame.clone() {
                img(ImageSource::Render(frame))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else if let Some(source) = thumbnail {
                img(ImageSource::Resource(source))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                gpui_component::Icon::empty()
                    .path(if is_video {
                        gpui_kit_assets::IconName::Film.path()
                    } else {
                        gpui_kit_assets::IconName::Music.path()
                    })
                    .w(px(36.))
                    .h(px(36.))
                    .text_color(tokens.colors.muted_foreground)
                    .into_any_element()
            };
            let frame_height = if is_video { px(220.) } else { px(140.) };
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mx(spacing.md)
                            .mb(spacing.sm)
                            .h(frame_height)
                            .min_h_0()
                            .rounded(tokens.radius.lg)
                            .overflow_hidden()
                            .bg(tokens.colors.background)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(visual),
                    )
                    .child(self.render_media_controls(is_video, tokens, cx))
                    .into_any_element(),
            );
        }
        let thumbnail = self
            .thumb_key
            .as_ref()
            .and_then(|key| self.thumbnails.read(cx).resource(key));
        if let Some(source) = thumbnail {
            return Some(
                div()
                    .mx(spacing.md)
                    .mb(spacing.md)
                    .h(px(220.))
                    .min_h_0()
                    .rounded(tokens.radius.lg)
                    .overflow_hidden()
                    .bg(tokens.colors.background)
                    .flex()
                    .items_center()
                    .justify_center()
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
                    .mx(spacing.md)
                    .mb(spacing.md)
                    .h(px(220.))
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(spacing.lg)
                    .rounded(tokens.radius.lg)
                    .bg(tokens.colors.background)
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
            .mx(spacing.md)
            .px(spacing.sm)
            .py(spacing.sm)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(spacing.sm)
            .child(
                Button::new("preview-action-open")
                    .primary()
                    .rounded_full()
                    .icon(
                        gpui_component::Icon::default()
                            .path(gpui_kit_assets::IconName::FolderOpen.path()),
                    )
                    .label(open_label)
                    .with_size(Size::Medium)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::Open(open_path.clone()));
                    })),
            )
            .when(is_archive, |bar| {
                bar.child(
                    Button::new("preview-action-archive")
                        .ghost()
                        .rounded_full()
                        .icon(
                            gpui_component::Icon::default()
                                .path(gpui_kit_assets::IconName::FolderPlus.path()),
                        )
                        .label("Extract…")
                        .with_size(Size::Medium)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.show_archive(archive_path.clone(), window, cx, |_| {});
                        })),
                )
            })
            .when(!entry.is_dir(), |bar| {
                bar.child(
                    Button::new("preview-action-open-with")
                        .ghost()
                        .rounded_full()
                        .label("Open with…")
                        .with_size(Size::Medium)
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.emit(PreviewEvent::OpenWith(open_with_path.clone()));
                        })),
                )
            })
            .child(
                Button::new("preview-action-rename")
                    .ghost()
                    .rounded_full()
                    .label("Rename")
                    .with_size(Size::Medium)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::Rename(rename_path.clone()));
                    })),
            )
            .child(
                Button::new("preview-action-copy-path")
                    .ghost()
                    .rounded_full()
                    .icon(
                        gpui_component::Icon::default()
                            .path(gpui_kit_assets::IconName::Copy.path()),
                    )
                    .label("Copy path")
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
        if let Some(info) = self.info.as_ref() {
            column = column.child(
                div()
                    .mx(tokens.spacing.md)
                    .px(tokens.spacing.lg)
                    .pb(tokens.spacing.md)
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .child(
                        div()
                            .text_size(tokens.typography.xl.size)
                            .line_height(tokens.typography.xl.line_height)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.colors.foreground)
                            .whitespace_normal()
                            .child(info.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(tokens.typography.md.size)
                            .line_height(tokens.typography.md.line_height)
                            .text_color(tokens.colors.muted_foreground)
                            .child(info.type_label.clone()),
                    ),
            );
        }
        if let Some(body) = self.preview_body(tokens, cx) {
            column = column.child(body);
        }
        if let Some(entry) = self.entry.as_ref() {
            column = column.child(self.render_actions(entry, tokens, cx));
        }
        if let Some(info) = self.info.as_ref() {
            let info_collapsed = self.collapsed.contains(&PreviewSection::Information);
            let dates_collapsed = self.collapsed.contains(&PreviewSection::SizeAndDates);
            let storage_collapsed = self.collapsed.contains(&PreviewSection::Storage);

            column = column
                .child(div().pt(tokens.spacing.md).child(self.section_heading(
                    "preview-heading-information",
                    PreviewSection::Information,
                    "Information",
                    tokens,
                    cx,
                )))
                .when(!info_collapsed, |col| {
                    col.child(Self::row("Type", info.type_label.clone(), tokens))
                        .child(Self::row("Open with", info.open_with.clone(), tokens))
                        .child(Self::row("Location", info.location.clone(), tokens))
                        .when_some(info.link_target.clone(), |col, target| {
                            col.child(Self::row("Link to", target, tokens))
                        })
                })
                .child(div().pt(tokens.spacing.lg).child(self.section_heading(
                    "preview-heading-size-dates",
                    PreviewSection::SizeAndDates,
                    "Size & Dates",
                    tokens,
                    cx,
                )))
                .when(!dates_collapsed, |col| {
                    col.child(Self::row("Size", info.size.clone(), tokens))
                        .child(Self::row("On disk", info.size_on_disk.clone(), tokens))
                        .child(Self::row("Created", info.created.clone(), tokens))
                        .child(Self::row("Modified", info.modified.clone(), tokens))
                        .child(Self::row("Accessed", info.accessed.clone(), tokens))
                })
                .child(div().pt(tokens.spacing.lg).child(self.section_heading(
                    "preview-heading-storage",
                    PreviewSection::Storage,
                    "Storage",
                    tokens,
                    cx,
                )))
                .when(!storage_collapsed, |col| {
                    col.when_some(info.storage_used.zip(info.storage_summary.clone()), |col, (used, summary)| {
                        col.child(
                            div()
                                .mx(tokens.spacing.md)
                                .px(tokens.spacing.lg)
                                .py(tokens.spacing.md)
                                .flex()
                                .flex_col()
                                .gap(tokens.spacing.sm)
                                .child(render_usage_bar(used, tokens))
                                .child(
                                    div()
                                        .text_size(tokens.typography.sm.size)
                                        .line_height(tokens.typography.sm.line_height)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child(summary),
                                ),
                        )
                    })
                    .child(Self::row("File system", info.file_system.clone(), tokens))
                    .child(Self::row("Mounted on", info.mounted_on.clone(), tokens))
                    .child(Self::row("Mounted from", info.mounted_from.clone(), tokens))
                    .when(info.storage_summary.is_none(), |col| {
                        col.child(Self::row("Free space", info.free_space.clone(), tokens))
                    })
                    .child({
                        let cleanup_target = self.entry.as_ref().map(|entry| {
                            if entry.is_dir() {
                                entry.path.clone()
                            } else {
                                entry
                                    .path
                                    .parent()
                                    .map(Path::to_path_buf)
                                    .unwrap_or_else(|| entry.path.clone())
                            }
                        });
                        div()
                            .mx(tokens.spacing.md)
                            .px(tokens.spacing.md)
                            .pt(tokens.spacing.xs)
                            .child(
                                Button::new("preview-storage-disk-cleanup")
                                    .ghost()
                                    .rounded_full()
                                    .icon(
                                        gpui_component::Icon::default()
                                            .path(gpui_kit_assets::IconName::Broom.path()),
                                    )
                                    .label("Disk Cleanup")
                                    .with_size(Size::Medium)
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                        cx.emit(PreviewEvent::DiskCleanup(cleanup_target.clone()));
                                    })),
                            )
                    })
                });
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
        let hover = tokens.colors.muted.alpha(0.5);

        let header = |label: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .text_center()
                .text_size(tokens.typography.sm.size)
                .line_height(tokens.typography.sm.line_height)
                .font_weight(FontWeight::MEDIUM)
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
                .mx(spacing.md)
                .px(spacing.lg)
                .py(spacing.sm)
                .rounded(tokens.radius.full)
                .hover(move |s| s.bg(hover))
                .flex()
                .items_center()
                .gap(spacing.md)
                .min_w_0()
                .child(
                    div()
                        .w(px(72.))
                        .flex_shrink_0()
                        .text_size(tokens.typography.md.size)
                        .line_height(tokens.typography.md.line_height)
                        .font_weight(tokens.typography.md.weight)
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

        let access_collapsed = self.collapsed.contains(&PreviewSection::Access);
        let special_collapsed = self.collapsed.contains(&PreviewSection::Special);
        let ownership_collapsed = self.collapsed.contains(&PreviewSection::Ownership);

        column = column
            .child(self.section_heading(
                "preview-heading-access",
                PreviewSection::Access,
                "Access",
                tokens,
                cx,
            ))
            .when(!access_collapsed, |col| {
                col.child(
                    div()
                        .mx(spacing.md)
                        .px(spacing.lg)
                        .py(spacing.sm)
                        .flex()
                        .items_center()
                        .gap(spacing.md)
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
                ))
                .when(info.is_dir, |col| {
                    col.child(
                        div()
                            .mx(spacing.md)
                            .px(spacing.lg)
                            .py(spacing.md)
                            .flex()
                            .flex_col()
                            .gap(spacing.xs)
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
            })
            .child(div().pt(spacing.lg).child(self.section_heading(
                "preview-heading-special",
                PreviewSection::Special,
                "Special",
                tokens,
                cx,
            )))
            .when(!special_collapsed, |col| {
                col.child(
                    div()
                        .mx(spacing.md)
                        .px(spacing.lg)
                        .py(spacing.sm)
                        .flex()
                        .flex_col()
                        .gap(spacing.md)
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
                        )),
                )
            })
            .child(div().pt(spacing.lg).child(self.section_heading(
                "preview-heading-ownership",
                PreviewSection::Ownership,
                "Ownership",
                tokens,
                cx,
            )))
            .when(!ownership_collapsed, |col| {
                col.child(Self::row("User", info.user_name.clone(), tokens))
                    .child(Self::row("Group", info.group_name.clone(), tokens))
                    .child(
                        div()
                            .mx(spacing.md)
                            .px(spacing.lg)
                            .py(spacing.md)
                            .flex()
                            .flex_col()
                            .gap(spacing.md)
                            .child(
                                div().child(
                                    Button::new("preview-change-ownership")
                                        .label("Change ownership…")
                                        .ghost()
                                        .rounded_full()
                                        .with_size(Size::Medium)
                                        .disabled(self.applying || !editable)
                                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                            this.open_ownership(window, cx);
                                        })),
                                ),
                            )
                            .child(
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
                    )
            });
        if self.applying {
            column = column.child(
                div()
                    .mx(spacing.sm)
                    .px(spacing.lg)
                    .py(spacing.xs)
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = Self::tab_scroll("preview-details", tokens);
        if let Some(info) = self.info.as_ref() {
            let identity_collapsed = self.collapsed.contains(&PreviewSection::Identity);
            let loc_collapsed = self.collapsed.contains(&PreviewSection::LocationAndSize);
            let perms_collapsed = self.collapsed.contains(&PreviewSection::PermissionsAndOwner);
            let dates_collapsed = self.collapsed.contains(&PreviewSection::Dates);

            column = column
                .child(self.section_heading(
                    "preview-heading-identity",
                    PreviewSection::Identity,
                    "Identity",
                    tokens,
                    cx,
                ))
                .when(!identity_collapsed, |col| {
                    col.child(Self::row("Name", info.name.clone(), tokens))
                        .child(Self::row("Type", info.kind.clone(), tokens))
                        .when_some(info.mime.clone(), |col, mime| {
                            col.child(Self::row("MIME type", mime, tokens))
                        })
                        .when_some(info.link_target.clone(), |col, target| {
                            col.child(Self::row("Link to", target, tokens))
                        })
                        .when_some(info.item_count.clone(), |col, count| {
                            col.child(Self::row("Contents", count, tokens))
                        })
                })
                .child(div().pt(tokens.spacing.lg).child(self.section_heading(
                    "preview-heading-location-size",
                    PreviewSection::LocationAndSize,
                    "Location & Size",
                    tokens,
                    cx,
                )))
                .when(!loc_collapsed, |col| {
                    col.child(Self::row("Location", info.location.clone(), tokens))
                        .child(Self::row("Full path", info.path.clone(), tokens))
                        .child(Self::row("Size", info.size.clone(), tokens))
                        .child(Self::row("On disk", info.size_on_disk.clone(), tokens))
                })
                .child(div().pt(tokens.spacing.lg).child(self.section_heading(
                    "preview-heading-permissions-owner",
                    PreviewSection::PermissionsAndOwner,
                    "Permissions & Owner",
                    tokens,
                    cx,
                )))
                .when(!perms_collapsed, |col| {
                    col.child(Self::row("Permissions", info.permissions.clone(), tokens))
                        .child(Self::row("Owner", info.user_name.clone(), tokens))
                        .child(Self::row("Group", info.group_name.clone(), tokens))
                })
                .child(div().pt(tokens.spacing.lg).child(self.section_heading(
                    "preview-heading-dates",
                    PreviewSection::Dates,
                    "Dates",
                    tokens,
                    cx,
                )))
                .when(!dates_collapsed, |col| {
                    col.child(Self::row("Created", info.created.clone(), tokens))
                        .child(Self::row("Modified", info.modified.clone(), tokens))
                        .child(Self::row("Accessed", info.accessed.clone(), tokens))
                })
                .when(!info.is_dir, |col| {
                    let cs_collapsed = self.collapsed.contains(&PreviewSection::Checksums);
                    let weak = cx.entity().downgrade();
                    let weak_verify = weak.clone();
                    col.child(div().pt(tokens.spacing.lg).child(self.section_heading(
                        "preview-heading-checksums",
                        PreviewSection::Checksums,
                        "Checksums",
                        tokens,
                        cx,
                    )))
                    .when(!cs_collapsed, |col| {
                        let col = if let Some(cs) = self.checksums.as_ref() {
                            let b3 = SharedString::from(cs.blake3.clone());
                            let md5 = SharedString::from(cs.md5.clone());
                            let sha = cs.sha256.clone().map(SharedString::from);
                            col.child(Self::row("BLAKE3", b3, tokens))
                                .child(Self::row("MD5", md5, tokens))
                                .when_some(sha, |c, s| c.child(Self::row("SHA-256", s, tokens)))
                                .child(
                                    div()
                                        .pt(tokens.spacing.xs)
                                        .flex()
                                        .items_center()
                                        .gap(tokens.spacing.xs)
                                        .child(
                                            Button::new("cs-verify")
                                                .ghost()
                                                .with_size(Size::XSmall)
                                                .label("Verify Clipboard")
                                                .on_click(move |_, _, cx| {
                                                    let _ = weak_verify.update(cx, |this, cx| {
                                                        this.verify_clipboard_checksum(cx);
                                                    });
                                                }),
                                        )
                                        .when_some(
                                            self.checksum_verify_status.clone(),
                                            |row, msg| {
                                                row.child(
                                                    div()
                                                        .text_size(tokens.typography.xs.size)
                                                        .text_color(tokens.colors.muted_foreground)
                                                        .child(msg),
                                                )
                                            },
                                        ),
                                )
                        } else {
                            col.child(
                                div().pt(tokens.spacing.xs).child(
                                    Button::new("cs-compute")
                                        .ghost()
                                        .with_size(Size::XSmall)
                                        .disabled(self.checksums_loading)
                                        .label(if self.checksums_loading {
                                            "Computing…"
                                        } else {
                                            "Compute BLAKE3 / MD5 / SHA-256"
                                        })
                                        .on_click(move |_, _, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.start_checksums(cx);
                                            });
                                        }),
                                ),
                            )
                        };
                        col
                    })
                });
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
        if let Some(tools) = self.tools_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(tools)
            } else {
                let offset = gpui_base::spring(
                    "preview-tools-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-tools-fade",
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
                    .child(tools)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .child(content)
                .into_any_element();
        }
        if let Some(converter) = self.converter_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(converter)
            } else {
                let offset = gpui_base::spring(
                    "preview-converter-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-converter-fade",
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
                    .child(converter)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .child(content)
                .into_any_element();
        }
        if let Some(keybindings) = self.keybindings_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(keybindings)
            } else {
                let offset = gpui_base::spring(
                    "preview-keybindings-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-keybindings-fade",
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
                    .child(keybindings)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
        if let Some(settings) = self.settings_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(settings)
            } else {
                let offset = gpui_base::spring(
                    "preview-settings-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-settings-fade",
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
                    .child(settings)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
        if let Some(cleanup) = self.cleanup_view.clone() {
            let content = if reduced {
                div().size_full().min_h_0().flex().flex_col().child(cleanup)
            } else {
                let offset = gpui_base::spring(
                    "preview-cleanup-slide",
                    0.0_f32,
                    spring_policy,
                    window,
                    cx,
                );
                let opacity = gpui_base::spring(
                    "preview-cleanup-fade",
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
                    .child(cleanup)
            };
            return div()
                .id("preview-panel")
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element();
        }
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
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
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
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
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
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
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
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(crate::chrome::placeholder(
                            &tokens,
                            gpui_kit_assets::IconName::ListTodo,
                            "Nothing selected",
                            "Select a file to see its preview.",
                        ))
                        .child(
                            div().pb(tokens.spacing.xl).child(
                                Button::new("preview-empty-disk-cleanup")
                                    .ghost()
                                    .rounded_full()
                                    .icon(
                                        gpui_component::Icon::default()
                                            .path(gpui_kit_assets::IconName::Broom.path()),
                                    )
                                    .label("Disk Cleanup")
                                    .with_size(Size::Medium)
                                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                        cx.emit(PreviewEvent::DiskCleanup(None));
                                    })),
                            ),
                        ),
                )
                .into_any_element();
        };
        let tabs = self.render_tabs(&tokens, reduced, cx);
        let content = match self.tab {
            PreviewTab::General => self.render_general(&tokens, cx),
            PreviewTab::Permissions => self.render_permissions(&tokens, cx),
            PreviewTab::Details => self.render_details(&tokens, cx),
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
            .pt(tokens.spacing.md)
            .gap(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .border_l(tokens.spacing.hairline)
            .border_color(tokens.colors.border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tabs)
            .child(body)
            .into_any_element()
    }
}
