use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use anyhow::{Context as _, anyhow, bail};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AsyncApp, Context, IntoElement, ParentElement, Render, RenderOnce, SharedString, Styled,
    WeakEntity, Window, div,
};
use gpui_component::status_bar::StatusBar;
use gpui_component::{ActiveTheme as _, h_flex};
use stoa_core::api::{Backend, Entry};

pub use crate::display::format_binary_size as format_bytes;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub selected_count: usize,
    pub selected_bytes: u64,
    pub free_bytes: Option<u64>,
    pub error: Option<String>,
    pub free_space_error: Option<String>,
}

impl StatusSnapshot {
    pub fn from_entries<'a>(
        entries: impl IntoIterator<Item = &'a Entry>,
        free_bytes: Option<u64>,
        error: Option<String>,
    ) -> Self {
        let (selected_count, selected_bytes) = selection_totals(entries);
        Self {
            selected_count,
            selected_bytes,
            free_bytes,
            error: stored_error(error),
            free_space_error: None,
        }
    }

    pub fn selection_text(&self) -> String {
        if self.selected_count == 0 {
            return "No selection".to_owned();
        }
        format!(
            "{} selected · {}",
            self.selected_count,
            format_bytes(self.selected_bytes)
        )
    }

    pub fn free_text(&self) -> String {
        match self.free_bytes {
            Some(bytes) => format!("{} free", format_bytes(bytes)),
            None => "Free space unavailable".to_owned(),
        }
    }

    pub fn error_text(&self) -> Option<String> {
        match (&self.error, &self.free_space_error) {
            (Some(error), Some(free_error)) => Some(format!("{error} · free space: {free_error}")),
            (Some(error), None) => Some(error.clone()),
            (None, Some(free_error)) => Some(format!("free space: {free_error}")),
            (None, None) => None,
        }
    }
}

fn selection_totals<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> (usize, u64) {
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in entries {
        count = count.saturating_add(1);
        bytes = bytes.saturating_add(entry.size);
    }
    (count, bytes)
}

fn display_error(error: &str) -> String {
    if error.chars().any(char::is_control) {
        error
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect()
    } else {
        error.to_owned()
    }
}

fn stored_error(error: Option<String>) -> Option<String> {
    error
        .map(|error| display_error(&error))
        .filter(|error| !error.trim().is_empty())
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
    error_text: Option<SharedString>,
    directory: Option<PathBuf>,
    free_space: Arc<dyn FreeSpaceProvider>,
    selection_generation: u64,
    directory_generation: u64,
    probing: bool,
    pending_probe: Option<PathBuf>,
}

impl StatusView {
    pub fn new(_backend: Arc<dyn Backend>, free_space: Arc<dyn FreeSpaceProvider>) -> Self {
        let snapshot = StatusSnapshot::default();
        let selection_text = SharedString::from(snapshot.selection_text());
        let free_text = SharedString::from(snapshot.free_text());
        let error_text = snapshot.error_text().map(SharedString::from);
        Self {
            snapshot,
            selection_text,
            free_text,
            error_text,
            directory: None,
            free_space,
            selection_generation: 0,
            directory_generation: 0,
            probing: false,
            pending_probe: None,
        }
    }

    fn refresh_texts(&mut self) {
        self.selection_text = SharedString::from(self.snapshot.selection_text());
        self.free_text = SharedString::from(self.snapshot.free_text());
        self.error_text = self.snapshot.error_text().map(SharedString::from);
    }

    pub fn snapshot(&self) -> &StatusSnapshot {
        &self.snapshot
    }

    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub fn set_selection(&mut self, selected: &[Entry], cx: &mut Context<Self>) {
        let (count, bytes) = selection_totals(selected.iter());
        if self.snapshot.selected_count == count && self.snapshot.selected_bytes == bytes {
            return;
        }
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.snapshot.selected_count = count;
        self.snapshot.selected_bytes = bytes;
        self.refresh_texts();
        cx.notify();
    }

    pub fn set_directory(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.directory_generation = self.directory_generation.wrapping_add(1);
        if self.directory.as_deref() == Some(path)
            && self.snapshot.selected_count == 0
            && self.snapshot.selected_bytes == 0
            && self.snapshot.free_bytes.is_none()
            && self.snapshot.free_space_error.is_none()
        {
            return;
        }
        self.directory = Some(path.to_path_buf());
        self.snapshot.selected_count = 0;
        self.snapshot.selected_bytes = 0;
        self.snapshot.free_bytes = None;
        self.snapshot.free_space_error = None;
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
                                let changed = this.snapshot.free_bytes != Some(bytes)
                                    || this.snapshot.free_space_error.is_some();
                                this.snapshot.free_bytes = Some(bytes);
                                this.snapshot.free_space_error = None;
                                changed
                            }
                            Err(error) => {
                                let error = stored_error(Some(error.to_string()));
                                let changed = this.snapshot.free_bytes.is_some()
                                    || this.snapshot.free_space_error != error;
                                this.snapshot.free_bytes = None;
                                this.snapshot.free_space_error = error;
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

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let error = stored_error(error);
        if self.snapshot.error == error {
            return;
        }
        self.snapshot.error = error;
        self.refresh_texts();
        cx.notify();
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.set_error(None, cx);
    }

    pub fn report_error(&mut self, error: &impl std::fmt::Display, cx: &mut Context<Self>) {
        self.set_error(Some(error_message(error)), cx);
    }
}

impl Render for StatusView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        StatusBarElement {
            selection_text: self.selection_text.clone(),
            free_text: self.free_text.clone(),
            error_text: self.error_text.clone(),
        }
    }
}

#[derive(IntoElement)]
pub struct StatusBarElement {
    selection_text: SharedString,
    free_text: SharedString,
    error_text: Option<SharedString>,
}

impl RenderOnce for StatusBarElement {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        StatusBar::new()
            .border_0()
            .text_size(tokens.typography.xs.size)
            .left(self.selection_text)
            .child(h_flex().when_some(self.error_text, |this, error| {
                this.child(
                    div()
                        .text_ellipsis()
                        .text_color(cx.theme().danger_foreground)
                        .child(error),
                )
            }))
            .right(self.free_text)
    }
}
