use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};

use gpui::{
    Animation, AnimationExt as _, App, AsyncApp, Context, ElementId, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, RenderOnce, SharedString, Styled, Task, WeakEntity,
    Window, div,
};
use gpui_component::ActiveTheme as _;
use stoa_core::api::{Backend, Entry};

use crate::display::format_binary_size;

const IDLE_HIDE_DELAY: Duration = Duration::from_secs(3);
const FADE_OUT_DURATION: Duration = Duration::from_millis(320);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub selected_count: usize,
    pub selected_folders: usize,
    pub selected_files: usize,
    pub selected_bytes: u64,
    pub free_bytes: Option<u64>,
}

impl StatusSnapshot {
    pub fn selection_text(&self) -> String {
        if self.selected_count == 0 {
            return String::new();
        }
        let mut parts = Vec::with_capacity(2);
        if self.selected_folders > 0 {
            let noun = if self.selected_folders == 1 {
                "folder"
            } else {
                "folders"
            };
            parts.push(format!("{} {noun}", self.selected_folders));
        }
        if self.selected_files > 0 {
            let noun = if self.selected_files == 1 {
                "file"
            } else {
                "files"
            };
            parts.push(format!("{} {noun}", self.selected_files));
        }
        let summary = parts.join(", ");
        if self.selected_bytes > 0 || self.selected_files > 0 {
            format!("{summary} ({})", format_binary_size(self.selected_bytes))
        } else {
            summary
        }
    }

    pub fn free_text(&self) -> String {
        match self.free_bytes {
            Some(bytes) => format!("{} free", format_binary_size(bytes)),
            None => "Free space unavailable".to_owned(),
        }
    }
}

fn selection_totals<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
) -> (usize, usize, usize, u64, Vec<PathBuf>) {
    let mut count = 0usize;
    let mut folders = 0usize;
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut dirs = Vec::new();
    for entry in entries {
        count = count.saturating_add(1);
        if entry.is_dir() {
            folders = folders.saturating_add(1);
            dirs.push(entry.path.clone());
        } else {
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(entry.size);
        }
    }
    (count, folders, files, bytes, dirs)
}

fn error_message(error: &impl std::fmt::Display) -> String {
    catch_unwind(AssertUnwindSafe(|| error.to_string()))
        .unwrap_or_else(|_| "error message unavailable".to_owned())
}

pub trait FreeSpaceProvider: Send + Sync {
    fn free_bytes(&self, path: &Path) -> anyhow::Result<u64>;
}

fn validate_free_space_path(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;

    if path.as_os_str().is_empty() {
        bail!("free space path is empty");
    }
    if path.as_os_str().as_bytes().contains(&b'\0') {
        bail!("free space path contains a NUL byte");
    }
    Ok(())
}

fn probe_free_space(provider: &dyn FreeSpaceProvider, path: &Path) -> anyhow::Result<u64> {
    validate_free_space_path(path)?;
    catch_unwind(AssertUnwindSafe(|| provider.free_bytes(path)))
        .unwrap_or_else(|_| Err(anyhow!("free space probe panicked")))
}

#[derive(Default)]
pub struct SystemFreeSpace;

impl FreeSpaceProvider for SystemFreeSpace {
    fn free_bytes(&self, path: &Path) -> anyhow::Result<u64> {
        validate_free_space_path(path)?;
        let output = Command::new("df")
            .arg("--block-size=1")
            .arg("--output=avail")
            .arg(path)
            .output()
            .context("df could not start")?;
        if !output.status.success() {
            bail!("df failed: {}", error_message(&output.status));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let field = stdout
            .lines()
            .nth(1)
            .and_then(|line| line.split_whitespace().next())
            .ok_or_else(|| anyhow!("df returned no available count"))?;
        field
            .parse::<u64>()
            .map_err(|error| anyhow!("invalid df output: {}", error_message(&error)))
    }
}

pub struct StatusView {
    snapshot: StatusSnapshot,
    selection_text: SharedString,
    free_text: SharedString,
    directory: Option<PathBuf>,
    free_space: Arc<dyn FreeSpaceProvider>,
    selection_generation: u64,
    directory_generation: u64,
    fade_generation: u64,
    dir_cancel: Arc<AtomicBool>,
    enabled: bool,
    visible: bool,
    fading: bool,
    idle_task: Option<Task<()>>,
    probing: bool,
    pending_probe: Option<PathBuf>,
}

impl StatusView {
    pub fn new(_backend: Arc<dyn Backend>, free_space: Arc<dyn FreeSpaceProvider>) -> Self {
        let snapshot = StatusSnapshot::default();
        let selection_text = SharedString::from(snapshot.selection_text());
        let free_text = SharedString::from(snapshot.free_text());
        Self {
            snapshot,
            selection_text,
            free_text,
            directory: None,
            free_space,
            selection_generation: 0,
            directory_generation: 0,
            fade_generation: 0,
            dir_cancel: Arc::new(AtomicBool::new(false)),
            enabled: true,
            visible: false,
            fading: false,
            idle_task: None,
            probing: false,
            pending_probe: None,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.dir_cancel.store(true, Ordering::Relaxed);
            self.selection_generation = self.selection_generation.wrapping_add(1);
            self.hide_now();
            cx.notify();
        }
    }

    fn show_and_schedule_fade(&mut self, cx: &mut Context<Self>) {
        self.fade_generation = self.fade_generation.wrapping_add(1);
        let generation = self.fade_generation;
        self.visible = true;
        self.fading = false;
        self.idle_task = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            cx.background_executor().timer(IDLE_HIDE_DELAY).await;
            let should_fade = this
                .update(&mut cx, |this, cx| {
                    if this.fade_generation != generation {
                        return false;
                    }
                    let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
                    if reduced {
                        this.visible = false;
                        this.fading = false;
                        cx.notify();
                        return false;
                    }
                    this.fading = true;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !should_fade {
                return;
            }
            cx.background_executor().timer(FADE_OUT_DURATION).await;
            let _ = this.update(&mut cx, |this, cx| {
                if this.fade_generation != generation {
                    return;
                }
                this.visible = false;
                this.fading = false;
                cx.notify();
            });
        }));
    }

    fn hide_now(&mut self) {
        self.fade_generation = self.fade_generation.wrapping_add(1);
        self.idle_task = None;
        self.visible = false;
        self.fading = false;
    }

    fn refresh_texts(&mut self) {
        self.selection_text = SharedString::from(self.snapshot.selection_text());
        self.free_text = SharedString::from(self.snapshot.free_text());
    }

    pub fn snapshot(&self) -> &StatusSnapshot {
        &self.snapshot
    }

    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub fn set_selection(&mut self, selected: &[Entry], cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let (count, folders, files, file_bytes, dirs) = selection_totals(selected.iter());
        if dirs.is_empty()
            && self.snapshot.selected_count == count
            && self.snapshot.selected_folders == folders
            && self.snapshot.selected_files == files
            && self.snapshot.selected_bytes == file_bytes
        {
            return;
        }
        self.dir_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.dir_cancel = cancel.clone();
        self.selection_generation = self.selection_generation.wrapping_add(1);
        let generation = self.selection_generation;
        self.snapshot.selected_count = count;
        self.snapshot.selected_folders = folders;
        self.snapshot.selected_files = files;
        self.snapshot.selected_bytes = file_bytes;
        self.refresh_texts();
        if count > 0 {
            self.show_and_schedule_fade(cx);
        } else {
            self.hide_now();
        }
        cx.notify();

        if dirs.is_empty() {
            return;
        }
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let dir_bytes = cx
                    .background_executor()
                    .spawn(async move {
                        let mut acc = 0u64;
                        for dir in &dirs {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let stats = crate::file_info::dir_stats_cancellable(
                                dir,
                                &cancel,
                                crate::file_info::MAX_DIR_STATS_ENTRIES,
                            );
                            acc = acc.saturating_add(stats.bytes);
                        }
                        acc
                    })
                    .await;
                let _ = this.update(&mut cx, |this, cx| {
                    if this.selection_generation != generation {
                        return;
                    }
                    let total = file_bytes.saturating_add(dir_bytes);
                    if this.snapshot.selected_bytes != total {
                        this.snapshot.selected_bytes = total;
                        this.refresh_texts();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn set_directory(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.dir_cancel.store(true, Ordering::Relaxed);
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.directory_generation = self.directory_generation.wrapping_add(1);
        if self.directory.as_deref() == Some(path)
            && self.snapshot.selected_count == 0
            && self.snapshot.selected_bytes == 0
            && self.snapshot.free_bytes.is_none()
        {
            return;
        }
        self.directory = Some(path.to_path_buf());
        self.snapshot.selected_count = 0;
        self.snapshot.selected_folders = 0;
        self.snapshot.selected_files = 0;
        self.snapshot.selected_bytes = 0;
        self.snapshot.free_bytes = None;
        self.hide_now();
        self.refresh_texts();
        cx.notify();
        self.pending_probe = Some(path.to_path_buf());
        self.start_pending_probe(cx);
    }

    fn start_pending_probe(&mut self, cx: &mut Context<Self>) {
        if self.probing {
            return;
        }
        let Some(path) = self.pending_probe.take() else {
            return;
        };
        self.probing = true;
        let provider = self.free_space.clone();
        let generation = self.directory_generation;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            let active_path = path.clone();
            async move {
                let free_space = cx
                    .background_executor()
                    .spawn(async move { probe_free_space(provider.as_ref(), &path) })
                    .await;
                let _ = this.update(&mut cx, |this, cx| {
                    this.probing = false;
                    if this.directory_generation == generation
                        && this.directory.as_deref() == Some(active_path.as_path())
                    {
                        let changed = match free_space {
                            Ok(bytes) => {
                                let changed = this.snapshot.free_bytes != Some(bytes);
                                this.snapshot.free_bytes = Some(bytes);
                                changed
                            }
                            Err(_) => {
                                let changed = this.snapshot.free_bytes.is_some();
                                this.snapshot.free_bytes = None;
                                changed
                            }
                        };
                        if changed {
                            this.refresh_texts();
                            cx.notify();
                        }
                    }
                    this.start_pending_probe(cx);
                });
            }
        })
        .detach();
    }
}

impl Render for StatusView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        StatusBarElement {
            selection_text: self.selection_text.clone(),
            visible: self.visible && !self.selection_text.is_empty(),
            fading: self.fading,
            fade_generation: self.fade_generation,
        }
    }
}

#[derive(IntoElement)]
pub struct StatusBarElement {
    selection_text: SharedString,
    visible: bool,
    fading: bool,
    fade_generation: u64,
}

impl RenderOnce for StatusBarElement {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let roles = crate::theme::color_roles(cx);
        let pill = div()
            .id(ElementId::NamedInteger(
                SharedString::new_static("status-stats-pill"),
                self.fade_generation,
            ))
            .px(tokens.spacing.md)
            .py(tokens.spacing.sm)
            .rounded(tokens.radius.md)
            .bg(roles.surface_container_high())
            .shadow_md()
            .text_size(tokens.typography.sm.size)
            .line_height(tokens.typography.sm.line_height)
            .text_color(roles.on_surface())
            .child(self.selection_text);

        if self.fading {
            pill.with_animation(
                ElementId::NamedInteger(
                    SharedString::new_static("status-stats-fade"),
                    self.fade_generation,
                ),
                Animation::new(FADE_OUT_DURATION),
                |el, delta| el.opacity((1.0 - delta).clamp(0.0, 1.0)),
            )
            .into_any_element()
        } else {
            pill.into_any_element()
        }
    }
}
