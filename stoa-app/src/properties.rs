//! Lightweight properties popup for single and multiple selected entries.

use std::cell::Cell;
use std::ffi::OsStr;
use std::fmt::{self, Display};
use std::path::Path;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::dialog::DialogFooter;
use stoa_core::api::{Entry, EntryKind};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::dialogs::DIALOG_CONTEXT;

/// Events emitted by the popup. A subscriber can clear its entity handle and
/// restore focus to the file list when this arrives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PropertiesEvent {
    Close,
}

/// Aggregate view over a selection. Kinds are compared by [`EntryKind`], not
/// by MIME type, so two differently named files are still one kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionSummary {
    pub count: usize,
    pub total_size: u64,
    pub kinds: Vec<EntryKind>,
}

impl SelectionSummary {
    pub fn mixed(&self) -> bool {
        self.kinds.len() > 1
    }

    pub fn kinds_text(&self) -> String {
        match self.kinds.len() {
            0 => "None".to_owned(),
            1 => kind_label(self.kinds[0]),
            _ => "Mixed types".to_owned(),
        }
    }
}

impl Display for SelectionSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} · {} · {}",
            self.count,
            if self.count == 1 { "item" } else { "items" },
            format_size(self.total_size),
            self.kinds_text()
        )
    }
}

/// Anything that can supply an [`EntryKind`], so callers may pass a kind, an
/// `Entry`, or a reference to either.
pub trait KindSource {
    fn kind(&self) -> EntryKind;
}

impl KindSource for EntryKind {
    fn kind(&self) -> EntryKind {
        *self
    }
}

impl KindSource for &EntryKind {
    fn kind(&self) -> EntryKind {
        **self
    }
}

impl KindSource for Entry {
    fn kind(&self) -> EntryKind {
        self.kind
    }
}

impl KindSource for &Entry {
    fn kind(&self) -> EntryKind {
        self.kind
    }
}

/// Lossy display form of an `OsStr`; the underlying value is never changed.
pub fn display_name(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

pub fn display_entry_name(entry: &Entry) -> String {
    display_name(&entry.name)
}

/// Lossy display form of an exact path. Operations should keep using the
/// original `PathBuf`; only this string is lossy.
pub fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// UTC timestamp formatted for display. Out-of-range values are reported as
/// `Unknown` rather than silently wrapped.
pub fn format_modified(timestamp: i64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return "Unknown".to_owned();
    };
    let utc = datetime.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        utc.year(),
        utc.month() as u8,
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}

pub fn format_size(bytes: u64) -> String {
    humansize::format_size(bytes, humansize::DECIMAL)
}

/// Canonical kind label. Use [`type_label`] when the file's MIME type should
/// be shown for regular files.
pub fn kind_label(source: impl KindSource) -> String {
    match source.kind() {
        EntryKind::File => "File".to_owned(),
        EntryKind::Directory => "Folder".to_owned(),
        EntryKind::Symlink => "Symbolic link".to_owned(),
        EntryKind::Other => "Other".to_owned(),
    }
}

/// Type label matching the file list: folders, links and other kinds get a
/// plain name; regular files show their MIME essence.
pub fn type_label(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::File => mime_guess::from_path(&entry.path)
            .first_or_octet_stream()
            .essence_str()
            .to_owned(),
        other => kind_label(other),
    }
}

pub fn aggregate(entries: &[Entry]) -> SelectionSummary {
    let mut kinds = Vec::new();
    let mut total_size = 0u64;
    for entry in entries {
        total_size = total_size.saturating_add(entry.size);
        if !kinds.contains(&entry.kind) {
            kinds.push(entry.kind);
        }
    }
    SelectionSummary {
        count: entries.len(),
        total_size,
        kinds,
    }
}

/// One-line summary: count, total size, and kind (or `Mixed types`).
pub fn aggregate_summary(entries: impl AsRef<[Entry]>) -> String {
    aggregate(entries.as_ref()).to_string()
}

type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

pub struct PropertiesPopup {
    entries: Vec<Entry>,
    focus_handle: FocusHandle,
    on_close: Option<CloseCallback>,
    closed: bool,
}

impl PropertiesPopup {
    /// Creates the entity and opens it as a gpui-component dialog. The caller
    /// may subscribe to [`PropertiesEvent`] and keep the returned entity alive.
    pub fn new(entries: Vec<Entry>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::build(entries, window, cx, None)
    }

    /// Same as [`Self::new`], with a callback invoked once on close/cancel.
    pub fn with_close_callback(
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut App,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        Self::build(entries, window, cx, Some(Rc::new(on_close)))
    }

    fn build(
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut App,
        on_close: Option<CloseCallback>,
    ) -> Entity<Self> {
        let popup = cx.new(|cx| Self {
            entries,
            focus_handle: cx.focus_handle(),
            on_close,
            closed: false,
        });
        let focus = popup.read(cx).focus_handle.clone();
        let popup_focus = popup.clone();
        let first_focus = Cell::new(true);
        let content = popup.clone();
        let footer = popup.clone();
        let cancel_content = popup.clone();
        let confirm_content = popup.clone();
        let cancel_footer = popup.clone();
        let confirm_footer = popup.clone();

        window.open_dialog(cx, move |dialog, window, cx| {
            if first_focus.replace(false) {
                popup_focus.focus_handle(cx).focus(window, cx);
            }
            let cancel_content = cancel_content.clone();
            let confirm_content = confirm_content.clone();
            let cancel_footer = cancel_footer.clone();
            let confirm_footer = confirm_footer.clone();
            let close = footer.clone();
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title("Properties")
                .child(
                    div()
                        .id("properties-dialog-content")
                        .track_focus(&focus)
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
                        .id("properties-dialog-footer")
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
                            Button::new("properties-close").label("Close").on_click(
                                move |_: &ClickEvent, window, cx| {
                                    close.update(cx, |this, cx| this.request_close(window, cx));
                                    window.close_dialog(cx);
                                },
                            ),
                        )),
                )
        });
        popup
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Installs or replaces the close callback after the dialog was opened.
    pub fn set_close_callback(
        &mut self,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.on_close = Some(Rc::new(on_close));
        cx.notify();
    }

    /// Emits [`PropertiesEvent::Close`] once and closes the dialog layer.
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
        cx.emit(PropertiesEvent::Close);
        cx.notify();
    }
}

impl EventEmitter<PropertiesEvent> for PropertiesPopup {}

impl Focusable for PropertiesPopup {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PropertiesPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();

        let heading = |text: &'static str| {
            div()
                .text_size(tokens.typography.md.size)
                .text_color(tokens.colors.foreground)
                .child(text)
        };
        let row = |label: &'static str, value: String, wrap: bool| {
            let value = if wrap {
                div().flex_1().whitespace_normal().child(value)
            } else {
                div().flex_1().truncate().child(value)
            };
            div()
                .flex()
                .items_start()
                .gap(tokens.spacing.sm)
                .py(tokens.spacing.xxs)
                .child(
                    div()
                        .w(tokens.spacing.xxl * 5)
                        .flex_shrink_0()
                        .text_color(tokens.colors.muted_foreground)
                        .child(label),
                )
                .child(value)
        };

        let body = match self.entries.len() {
            0 => div()
                .flex()
                .flex_col()
                .gap(tokens.spacing.xs)
                .child(heading("No selection"))
                .child(
                    div()
                        .text_color(tokens.colors.muted_foreground)
                        .child("No items selected"),
                ),
            1 => {
                let entry = &self.entries[0];
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .child(heading("Item details"))
                    .child(row("Name", display_entry_name(entry), false))
                    .child(row("Path", display_path(&entry.path), true))
                    .child(row("Kind", type_label(entry), false))
                    .child(row("Size", format_size(entry.size), false))
                    .child(row("Modified", format_modified(entry.modified), false))
                    .child(row("ID", entry.id.to_string(), false))
            }
            _ => {
                let summary = aggregate(&self.entries);
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .child(heading("Selection summary"))
                    .child(row("Items", summary.count.to_string(), false))
                    .child(row("Total size", format_size(summary.total_size), false))
                    .child(row("Kinds", summary.kinds_text(), false))
                    .child(row("Summary", aggregate_summary(&self.entries), true))
            }
        };

        div()
            .id("properties-popup")
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .p(tokens.spacing.md)
            .bg(tokens.colors.background)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::*;

    fn entry(id: u64, name: &str, kind: EntryKind, size: u64, modified: i64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind,
            size,
            modified,
        }
    }

    #[test]
    fn modified_is_formatted_as_utc() {
        assert_eq!(format_modified(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_modified(-1), "1969-12-31 23:59:59 UTC");
        assert_eq!(format_modified(i64::MAX), "Unknown");
    }

    #[test]
    #[cfg(unix)]
    fn non_utf8_display_is_lossy_without_mutating_paths() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let raw_path = b"/tmp/\xffnot-utf8.txt";
        let path = PathBuf::from(OsString::from_vec(raw_path.to_vec()));
        let exact = path.clone();
        let shown = display_path(&path);
        assert!(shown.contains('\u{fffd}'));
        assert!(shown.ends_with("not-utf8.txt"));
        assert_eq!(path.as_os_str().as_bytes(), &raw_path[..]);
        assert_eq!(path, exact);

        let item = Entry {
            name: OsString::from_vec(b"bad-\xff.txt".to_vec()),
            path,
            ..entry(7, "placeholder", EntryKind::File, 1, 0)
        };
        let name = display_entry_name(&item);
        assert!(name.contains('\u{fffd}'));
        assert!(name.ends_with(".txt"));
        assert_eq!(item.name.as_bytes(), &b"bad-\xff.txt"[..]);
    }

    #[test]
    fn kind_labels_cover_all_variants() {
        assert_eq!(kind_label(EntryKind::File), "File");
        assert_eq!(kind_label(EntryKind::Directory), "Folder");
        assert_eq!(kind_label(EntryKind::Symlink), "Symbolic link");
        assert_eq!(kind_label(EntryKind::Other), "Other");
        let folder = entry(1, "docs", EntryKind::Directory, 0, 0);
        assert_eq!(kind_label(&folder), "Folder");
        let text = entry(2, "a.txt", EntryKind::File, 1, 0);
        assert_eq!(type_label(&text), "text/plain");
    }

    #[test]
    fn aggregate_handles_zero_one_and_many() {
        assert_eq!(
            aggregate(&[]),
            SelectionSummary {
                count: 0,
                total_size: 0,
                kinds: Vec::new(),
            }
        );
        assert_eq!(aggregate_summary(&[]), "0 items · 0 B · None");

        let one = vec![entry(1, "a.txt", EntryKind::File, 10, 0)];
        assert_eq!(aggregate(&one).count, 1);
        assert_eq!(aggregate(&one).total_size, 10);
        assert!(aggregate_summary(&one).starts_with("1 item · "));
        assert!(aggregate_summary(one.clone()).contains("File"));

        let many = vec![
            entry(1, "a.txt", EntryKind::File, 10, 0),
            entry(2, "folder", EntryKind::Directory, 20, 0),
            entry(3, "link", EntryKind::Symlink, 30, 0),
        ];
        let summary = aggregate(&many);
        assert_eq!(summary.count, 3);
        assert_eq!(summary.total_size, 60);
        assert!(summary.mixed());
        assert_eq!(summary.kinds_text(), "Mixed types");
        assert!(aggregate_summary(&many).contains("Mixed types"));
    }
}
