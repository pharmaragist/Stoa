use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AsyncApp, Context, IntoElement, ParentElement, Render, RenderOnce, SharedString, Styled,
    WeakEntity, Window, div,
};
use gpui_component::status_bar::StatusBar;
use gpui_component::{ActiveTheme as _, h_flex};
use humansize::{BINARY, format_size};
use stoa_core::api::Entry;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub selected_count: usize,
    pub selected_bytes: u64,
    pub free_bytes: Option<u64>,
    pub error: Option<String>,
}

impl StatusSnapshot {
    pub fn from_entries<'a>(
        entries: impl IntoIterator<Item = &'a Entry>,
        free_bytes: Option<u64>,
        error: Option<String>,
    ) -> Self {
        let mut selected_count = 0;
        let mut selected_bytes = 0;
        for entry in entries {
            selected_count += 1;
            selected_bytes += entry.size;
        }
        Self {
            selected_count,
            selected_bytes,
            free_bytes,
            error,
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
}

pub fn format_bytes(bytes: u64) -> String {
    format_size(bytes, BINARY)
}

pub trait FreeSpaceProvider: Send + Sync {
    fn free_bytes(&self, path: &Path) -> Option<u64>;
}

#[derive(Default)]
pub struct SystemFreeSpace;

impl FreeSpaceProvider for SystemFreeSpace {
    fn free_bytes(&self, path: &Path) -> Option<u64> {
        let output = Command::new("df")
            .arg("--block-size=1")
            .arg("--output=avail")
            .arg(path)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    }
}

pub struct StatusView {
    snapshot: StatusSnapshot,
    directory: Option<PathBuf>,
    free_space: Arc<dyn FreeSpaceProvider>,
}

impl StatusView {
    pub fn new(free_space: Arc<dyn FreeSpaceProvider>) -> Self {
        Self {
            snapshot: StatusSnapshot::default(),
            directory: None,
            free_space,
        }
    }

    pub fn snapshot(&self) -> &StatusSnapshot {
        &self.snapshot
    }

    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub fn set_selection(&mut self, entries: &[Entry], cx: &mut Context<Self>) {
        self.snapshot.selected_count = entries.len();
        self.snapshot.selected_bytes = entries.iter().map(|entry| entry.size).sum();
        cx.notify();
    }

    pub fn set_directory(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.directory = Some(path.to_path_buf());
        self.snapshot.free_bytes = None;
        cx.notify();
        let provider = self.free_space.clone();
        let path = path.to_path_buf();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            let active_path = path.clone();
            async move {
                let free_bytes = cx
                    .background_executor()
                    .spawn(async move { provider.free_bytes(&path) })
                    .await;
                let _ = this.update(&mut cx, |this, cx| {
                    if this.directory.as_deref() == Some(active_path.as_path()) {
                        this.snapshot.free_bytes = free_bytes;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.snapshot.error = error;
        cx.notify();
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.set_error(None, cx);
    }

    pub fn report_error(&mut self, error: &impl std::fmt::Display, cx: &mut Context<Self>) {
        self.set_error(Some(error.to_string()), cx);
    }
}

impl Render for StatusView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        StatusBarElement {
            snapshot: self.snapshot.clone(),
        }
    }
}

#[derive(IntoElement)]
pub struct StatusBarElement {
    snapshot: StatusSnapshot,
}

impl RenderOnce for StatusBarElement {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let error = self.snapshot.error.clone();
        StatusBar::new()
            .left(self.snapshot.selection_text())
            .child(h_flex().when_some(error, |this, error| {
                this.child(
                    div()
                        .text_ellipsis()
                        .text_color(cx.theme().danger_foreground)
                        .child(SharedString::from(error)),
                )
            }))
            .right(self.snapshot.free_text())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use stoa_core::FakeBackend;
    use stoa_core::api::{Backend as _, Entry, EntryKind, ListOptions};

    use super::*;

    struct FixedFreeSpace(u64);

    impl FreeSpaceProvider for FixedFreeSpace {
        fn free_bytes(&self, _path: &Path) -> Option<u64> {
            Some(self.0)
        }
    }

    fn entry(name: &str, size: u64) -> Entry {
        Entry {
            id: 0,
            name: OsString::from(name),
            path: PathBuf::from("/").join(name),
            kind: EntryKind::File,
            size,
            modified: 0,
        }
    }

    #[test]
    fn formats_binary_sizes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1024), "1 KiB");
        assert_eq!(format_bytes(1536), "1.50 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1 MiB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3 GiB");
    }

    #[test]
    fn status_sums_entries_from_the_backend() {
        let backend = FakeBackend::new();
        backend.seed(vec![entry("a", 1024), entry("b", 512)]);
        let entries = backend
            .list(Path::new("/"), &ListOptions::default())
            .expect("list seeded entries");

        let snapshot = StatusSnapshot::from_entries(
            &entries,
            Some(4 * 1024 * 1024 * 1024),
            Some("copy failed: permission denied".to_owned()),
        );

        assert_eq!(snapshot.selected_count, 2);
        assert_eq!(snapshot.selected_bytes, 1536);
        assert_eq!(snapshot.selection_text(), "2 selected · 1.50 KiB");
        assert_eq!(snapshot.free_text(), "4 GiB free");
        assert_eq!(
            snapshot.error.as_deref(),
            Some("copy failed: permission denied")
        );
    }

    #[test]
    fn status_handles_empty_selection_and_missing_free_space() {
        let snapshot = StatusSnapshot::default();
        assert_eq!(snapshot.selection_text(), "No selection");
        assert_eq!(snapshot.free_text(), "Free space unavailable");

        let provider = FixedFreeSpace(2048);
        assert_eq!(provider.free_bytes(Path::new("/")), Some(2048));
    }
}
