use std::cell::Cell;
use std::fmt::{self, Display};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::Sizable as _;
use gpui_component::Size;
use gpui_component::WindowExt as _;
use gpui_component::description_list::{DescriptionItem, DescriptionList};
use gpui_component::dialog::DialogFooter;
use stoa_core::api::{Entry, EntryKind};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::chrome::{dialog_surface, dialog_text, dialog_title};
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

fn property_rows(entries: &[Entry]) -> Vec<(SharedString, SharedString)> {
    match entries.len() {
        0 => vec![("Selection".into(), "No items selected".into())],
        1 => {
            let entry = &entries[0];
            let location = entry
                .path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(display_path)
                .unwrap_or_else(|| display_path(&entry.path));
            let mut rows = vec![
                ("Name".into(), SharedString::from(display_entry_name(entry))),
                ("Type".into(), SharedString::from(type_label(entry))),
                ("MIME".into(), SharedString::from(mime_essence(&entry.path))),
                ("Location".into(), SharedString::from(location)),
                ("Size".into(), SharedString::from(format_size(entry.size))),
                (
                    "Modified".into(),
                    SharedString::from(format_modified(entry.modified)),
                ),
                (
                    "Created".into(),
                    SharedString::from(format_modified(entry.created)),
                ),
                (
                    "Accessed".into(),
                    SharedString::from(format_modified(entry.accessed)),
                ),
            ];
            if let Some(target) = entry.link_target {
                rows.push((
                    "Link target".into(),
                    SharedString::from(crate::display::kind_label(target)),
                ));
            }
            rows
        }
        _ => {
            let summary = aggregate(entries);
            vec![
                ("Items".into(), SharedString::from(summary.count.to_string())),
                (
                    "Total size".into(),
                    SharedString::from(format_size(summary.total_size)),
                ),
                ("Types".into(), SharedString::from(summary.kinds_text())),
            ]
        }
    }
}

pub struct PropertiesPopup {
    entries: Vec<Entry>,
    rows: Vec<(SharedString, SharedString)>,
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
            rows: property_rows(&entries),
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
                .w_full()
                .min_w_0()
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

            dialog_surface(
                dialog
                    .keyboard(false)
                    .overlay_closable(false)
                    .title(dialog_title("Properties", cx))
                    .child(content_div)
                    .footer(
                        div()
                            .id("properties-dialog-footer")
                            .key_context(DIALOG_CONTEXT)
                            .on_action(move |_: &CancelDialogAction, window, cx| {
                                let _ = cancel_footer.update(cx, |this, cx| this.close(window, cx));
                            })
                            .on_action(move |_: &ConfirmDialogAction, window, cx| {
                                let _ =
                                    confirm_footer.update(cx, |this, cx| this.close(window, cx));
                            })
                            .child(DialogFooter::new().child(
                                dialog_text("properties-close", "Close", cx).on_click(
                                    move |_: &ClickEvent, window, cx| {
                                        let _ = close.update(cx, |this, cx| this.close(window, cx));
                                    },
                                ),
                            )),
                    ),
                cx,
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
        let items = self
            .rows
            .iter()
            .map(|(label, value)| DescriptionItem::new(label.clone()).value(value.clone()));

        div()
            .id("properties-popup")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.md.size)
            .child(
                DescriptionList::horizontal()
                    .columns(1)
                    .bordered(false)
                    .label_width(px(140.))
                    .with_size(Size::Small)
                    .children(items),
            )
    }
}
