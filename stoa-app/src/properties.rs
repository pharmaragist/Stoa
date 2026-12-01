use std::cell::Cell;
use std::fmt::{self, Display};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity,
    Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::dialog::DialogFooter;
use stoa_core::api::{Entry, EntryKind};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::dialogs::DIALOG_CONTEXT;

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

pub use crate::display::{
    display_name_owned as display_name, display_path, format_modified, format_size, mime_essence,
    type_label,
};

pub fn display_entry_name(entry: &Entry) -> String {
    display_name(&entry.name)
}

pub fn kind_label(source: impl KindSource) -> String {
    crate::display::kind_label(source.kind()).to_owned()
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
    pub fn new(entries: Vec<Entry>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::build(entries, window, cx, None)
    }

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
        let weak: WeakEntity<Self> = popup.downgrade();
        let first_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            let content = weak.upgrade();
            if first_focus.replace(false) && content.is_some() {
                focus.focus(window, cx);
            }
            let cancel_content = weak.clone();
            let confirm_content = weak.clone();
            let cancel_footer = weak.clone();
            let confirm_footer = weak.clone();
            let close = weak.clone();

            let mut content_div = div()
                .id("properties-dialog-content")
                .track_focus(&focus)
                .key_context(DIALOG_CONTEXT)
                .on_action(move |_: &CancelDialogAction, window, cx| {
                    let _ = cancel_content.update(cx, |this, cx| this.close(window, cx));
                })
                .on_action(move |_: &ConfirmDialogAction, window, cx| {
                    let _ = confirm_content.update(cx, |this, cx| this.close(window, cx));
                });
            if let Some(popup) = content {
                content_div = content_div.child(popup);
            }

            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title("Properties")
                .child(content_div)
                .footer(
                    div()
                        .id("properties-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(move |_: &CancelDialogAction, window, cx| {
                            let _ = cancel_footer.update(cx, |this, cx| this.close(window, cx));
                        })
                        .on_action(move |_: &ConfirmDialogAction, window, cx| {
                            let _ = confirm_footer.update(cx, |this, cx| this.close(window, cx));
                        })
                        .child(DialogFooter::new().child(
                            Button::new("properties-close").label("Close").on_click(
                                move |_: &ClickEvent, window, cx| {
                                    let _ = close.update(cx, |this, cx| this.close(window, cx));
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

    pub fn set_close_callback(
        &mut self,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.closed {
            return;
        }
        self.on_close = Some(Rc::new(on_close));
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.request_close(window, cx);
        window.close_dialog(cx);
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        cx.notify();
        if let Some(on_close) = self.on_close.take() {
            on_close(window, cx);
        }
    }
}

impl Focusable for PropertiesPopup {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PropertiesPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();

        let section = |text: &'static str| {
            div()
                .pb(tokens.spacing.xs)
                .border_b_1()
                .border_color(tokens.colors.border)
                .text_size(tokens.typography.xs.size)
                .text_color(tokens.colors.muted_foreground)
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
                .gap(tokens.spacing.md)
                .py(tokens.spacing.xs)
                .child(
                    div()
                        .w(tokens.spacing.xxl * 4.5)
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
                .child(section("Selection"))
                .child(
                    div()
                        .py(tokens.spacing.xs)
                        .text_color(tokens.colors.muted_foreground)
                        .child("No items selected"),
                ),
            1 => {
                let entry = &self.entries[0];
                let location = entry
                    .path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(display_path)
                    .unwrap_or_else(|| display_path(&entry.path));
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .child(section("General"))
                    .child(row("Name", display_entry_name(entry), false))
                    .child(row("Type", type_label(entry), false))
                    .child(row("MIME", mime_essence(&entry.path).to_owned(), false))
                    .child(row("Location", location, true))
                    .child(row("Size", format_size(entry.size), false))
                    .child(row("Modified", format_modified(entry.modified), false))
            }
            _ => {
                let summary = aggregate(&self.entries);
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .child(section("Selection"))
                    .child(row("Items", summary.count.to_string(), false))
                    .child(row("Total size", format_size(summary.total_size), false))
                    .child(row("Types", summary.kinds_text(), false))
            }
        };

        div()
            .id("properties-popup")
            .min_w(tokens.spacing.xxl * 14.)
            .max_w(tokens.spacing.xxl * 18.)
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .p(tokens.spacing.md)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .child(body)
    }
}
