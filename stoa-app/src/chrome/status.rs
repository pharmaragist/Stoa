use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement, Render, RenderOnce,
    SharedString, Styled, WeakEntity, Window, div,
};
use gpui_component::status_bar::StatusBar;
use gpui_component::{ActiveTheme as _, h_flex};
use humansize::{BINARY, format_size};
use stoa_core::api::{Backend, Entry, ListOptions};

use crate::list::Selection;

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
            (Some(error), Some(free_error)) => {
                Some(format!("{error} · free space: {free_error}"))
            }
            (Some(error), None) => Some(error.clone()),
            (None, Some(free_error)) => Some(format!("free space: {free_error}")),
            (None, None) => None,
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    format_size(bytes, BINARY)
}

pub trait FreeSpaceProvider: Send + Sync {
    fn free_bytes(&self, path: &Path) -> Result<u64, String>;
}

#[derive(Default)]
pub struct SystemFreeSpace;

impl FreeSpaceProvider for SystemFreeSpace {
    fn free_bytes(&self, path: &Path) -> Result<u64, String> {
        let output = Command::new("df")
            .arg("--block-size=1")
            .arg("--output=avail")
            .arg(path)
            .output()
            .map_err(|error| format!("df could not start: {error}"))?;
        if !output.status.success() {
            return Err(format!("df failed: {}", output.status));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let field = stdout
            .lines()
            .nth(1)
            .and_then(|line| line.split_whitespace().next())
            .ok_or_else(|| "df returned no available count".to_owned())?;
        field
            .parse::<u64>()
            .map_err(|error| format!("invalid df output: {error}"))
    }
}

pub struct StatusView {
    backend: Arc<dyn Backend>,
    snapshot: StatusSnapshot,
    directory: Option<PathBuf>,
    free_space: Arc<dyn FreeSpaceProvider>,
}

impl StatusView {
    pub fn new(backend: Arc<dyn Backend>, free_space: Arc<dyn FreeSpaceProvider>) -> Self {
        Self {
            backend,
            snapshot: StatusSnapshot::default(),
            directory: None,
            free_space,
        }
    }

    pub fn mount(
        backend: Arc<dyn Backend>,
        free_space: Arc<dyn FreeSpaceProvider>,
        directory: &Path,
        selection: &Selection,
        entries: &[Entry],
        cx: &mut App,
    ) -> Entity<Self> {
        let directory = directory.to_path_buf();
        cx.new(move |cx| {
            let mut view = Self::new(backend, free_space);
            view.set_selection(selection, entries, cx);
            view.set_directory(&directory, cx);
            view
        })
    }

    pub fn snapshot(&self) -> &StatusSnapshot {
        &self.snapshot
    }

    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub fn set_selection(
        &mut self,
        selection: &Selection,
        entries: &[Entry],
        cx: &mut Context<Self>,
    ) {
        let selected = selection.selected_entries(entries);
        self.snapshot.selected_count = selected.len();
        self.snapshot.selected_bytes = selected.iter().map(|entry| entry.size).sum();
        cx.notify();
    }

    pub fn refresh_selection(&mut self, selection: &Selection, cx: &mut Context<Self>) {
        let Some(directory) = self.directory.clone() else {
            self.snapshot.selected_count = 0;
            self.snapshot.selected_bytes = 0;
            cx.notify();
            return;
        };
        match self.backend.list(&directory, &ListOptions::default()) {
            Ok(entries) => {
                let selected = selection.selected_entries(&entries);
                self.snapshot.selected_count = selected.len();
                self.snapshot.selected_bytes = selected.iter().map(|entry| entry.size).sum();
            }
            Err(error) => {
                self.snapshot.selected_count = 0;
                self.snapshot.selected_bytes = 0;
                self.snapshot.error = Some(format!("selection unavailable: {error}"));
            }
        }
        cx.notify();
    }

    pub fn set_directory(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.directory = Some(path.to_path_buf());
        self.snapshot.free_bytes = None;
        self.snapshot.free_space_error = None;
        cx.notify();
        let provider = self.free_space.clone();
        let path = path.to_path_buf();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            let active_path = path.clone();
            async move {
                let free_space = cx
                    .background_executor()
                    .spawn(async move { provider.free_bytes(&path) })
                    .await;
                let _ = this.update(&mut cx, |this, cx| {
                    if this.directory.as_deref() == Some(active_path.as_path()) {
                        match free_space {
                            Ok(bytes) => {
                                this.snapshot.free_bytes = Some(bytes);
                                this.snapshot.free_space_error = None;
                            }
                            Err(error) => {
                                this.snapshot.free_bytes = None;
                                this.snapshot.free_space_error = Some(error);
                            }
                        }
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
        let error = self.snapshot.error_text();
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
        fn free_bytes(&self, _path: &Path) -> Result<u64, String> {
            Ok(self.0)
        }
    }

    struct FailingFreeSpace;

    impl FreeSpaceProvider for FailingFreeSpace {
        fn free_bytes(&self, _path: &Path) -> Result<u64, String> {
            Err("df unavailable".to_owned())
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
        assert_eq!(provider.free_bytes(Path::new("/")), Ok(2048));
    }

    #[test]
    fn selection_state_supplies_count_and_size() {
        let entries = vec![entry("a", 1024), entry("b", 512)];
        let mut selection = Selection::default();
        selection.select_all(&entries);
        let snapshot =
            StatusSnapshot::from_entries(&selection.selected_entries(&entries), None, None);

        assert_eq!(snapshot.selected_count, 2);
        assert_eq!(snapshot.selected_bytes, 1536);
        assert_eq!(snapshot.selection_text(), "2 selected · 1.50 KiB");
    }

    #[test]
    fn free_space_failure_is_explicit_and_non_fatal() {
        let mut snapshot = StatusSnapshot::from_entries(&[entry("a", 1024)], Some(2048), None);
        snapshot.free_space_error = Some("df unavailable".to_owned());

        assert_eq!(snapshot.selection_text(), "1 selected · 1 KiB");
        assert_eq!(snapshot.free_text(), "2 KiB free");
        assert_eq!(
            snapshot.error_text().as_deref(),
            Some("free space: df unavailable")
        );
        assert_eq!(
            FailingFreeSpace.free_bytes(Path::new("/")),
            Err("df unavailable".to_owned())
        );
    }
}
