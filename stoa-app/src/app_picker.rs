use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, ImageSource,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div, img, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogFooter;
use gpui_component::h_flex;
use gpui_component::input::{Input, InputEvent, InputState};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::chrome::{dialog_surface, dialog_text, dialog_title};
use crate::dialogs::DIALOG_CONTEXT;
use crate::open_with::App as OpenWithApp;
use crate::system_icons;
use crate::theme::StoaTheme as _;

type PickCallback = Rc<dyn Fn(&OpenWithApp, &mut Window, &mut App) + 'static>;
type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

pub struct AppPicker {
    apps: Vec<OpenWithApp>,
    visible: Vec<OpenWithApp>,
    input: Entity<InputState>,
    subtitle: SharedString,
    focus_handle: FocusHandle,
    on_pick: Option<PickCallback>,
    on_close: Option<CloseCallback>,
    closed: bool,
    _subscription: Subscription,
}

impl AppPicker {
    pub fn new(
        apps: Vec<OpenWithApp>,
        mime: String,
        window: &mut Window,
        cx: &mut App,
        on_pick: impl Fn(&OpenWithApp, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        let popup = cx.new(|cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(SharedString::from("Search applications…"))
            });
            let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_visible(cx);
                    cx.notify();
                }
            });
            let visible = apps.clone();
            Self {
                apps,
                visible,
                input,
                subtitle: SharedString::from(format!("Open {mime} with")),
                focus_handle: cx.focus_handle(),
                on_pick: Some(Rc::new(on_pick)),
                on_close: Some(Rc::new(on_close)),
                closed: false,
                _subscription: subscription,
            }
        });
        let focus = popup.read(cx).focus_handle.clone();
        let input = popup.read(cx).input.clone();
        let weak: WeakEntity<Self> = popup.downgrade();
        let first_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            let content = weak.upgrade();
            if first_focus.replace(false) && content.is_some() {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let cancel_content = weak.clone();
            let confirm_content = weak.clone();
            let enter_content = weak.clone();
            let cancel_footer = weak.clone();
            let close = weak.clone();

            let mut content_div = div()
                .id("app-picker-content")
                .w_full()
                .min_w_0()
                .track_focus(&focus)
                .key_context(DIALOG_CONTEXT)
                .on_action(move |_: &CancelDialogAction, window, cx| {
                    let _ = cancel_content.update(cx, |this, cx| this.close(window, cx));
                })
                .on_action(move |_: &ConfirmDialogAction, window, cx| {
                    let _ = confirm_content.update(cx, |this, cx| this.choose_first(window, cx));
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" {
                        cx.stop_propagation();
                        let _ = enter_content.update(cx, |this, cx| this.choose_first(window, cx));
                    }
                });
            if let Some(popup) = content {
                content_div = content_div.child(popup);
            }

            dialog_surface(
                dialog
                    .keyboard(false)
                    .overlay_closable(false)
                    .title(dialog_title("Choose application", cx))
                    .child(content_div)
                    .footer(
                        div()
                            .id("app-picker-footer")
                            .key_context(DIALOG_CONTEXT)
                            .on_action(move |_: &CancelDialogAction, window, cx| {
                                let _ = cancel_footer.update(cx, |this, cx| this.close(window, cx));
                            })
                            .child(DialogFooter::new().child(
                                dialog_text("app-picker-cancel", "Cancel", cx).on_click(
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

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn choose(&mut self, app: &OpenWithApp, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        window.close_dialog(cx);
        if let Some(on_pick) = self.on_pick.take() {
            on_pick(app, window, cx);
        }
        self.notify_close(window, cx);
    }

    fn choose_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Empty results are a guard, not a dismissal: keep the picker open so
        // the user can adjust the query instead of losing the dialog.
        let Some(app) = self.visible.first().cloned() else {
            return;
        };
        self.choose(&app, window, cx);
    }

    /// Filters once per typed change, not once per frame.
    fn refresh_visible(&mut self, cx: &App) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        self.visible = self
            .apps
            .iter()
            .filter(|app| query.is_empty() || app.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        window.close_dialog(cx);
        self.notify_close(window, cx);
    }

    fn notify_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(on_close) = self.on_close.take() {
            on_close(window, cx);
        }
    }
}

impl Focusable for AppPicker {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AppPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let hover = cx.stoa_theme().colors().surface_container_highest();
        let empty = self.visible.is_empty();

        let rows = self.visible.iter().enumerate().map(|(index, app)| {
            let app = app.clone();
            let choice = app.clone();
            let right_click_choice = app.clone();
            let icon = app.icon.as_deref().map(system_icons::icon_resource);
            h_flex()
                .id(("app-picker-row", index))
                .items_center()
                .gap(tokens.spacing.sm)
                .px(tokens.spacing.sm)
                .py(tokens.spacing.sm)
                .rounded(tokens.radius.md)
                .cursor_pointer()
                .hover(move |this| this.bg(hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.choose(&choice, window, cx);
                }))
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_secondary() {
                        this.choose(&right_click_choice, window, cx);
                    }
                }))
                .when_some(icon, |this, icon| {
                    this.child(
                        img(ImageSource::Resource(icon))
                            .w(px(20.))
                            .h(px(20.))
                            .flex_none(),
                    )
                })
                .child(div().flex_1().truncate().child(app.name.clone()))
        });

        div()
            .id("app-picker")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(tokens.spacing.xs)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size)
            .child(
                div()
                    .pb(tokens.spacing.xs)
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(tokens.typography.xs.size)
                    .text_color(tokens.colors.muted_foreground)
                    .child(self.subtitle.clone()),
            )
            .child(
                div()
                    .rounded(tokens.radius.md)
                    .border(tokens.spacing.hairline)
                    .border_color(tokens.colors.border)
                    .px(tokens.spacing.sm)
                    .child(
                        Input::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .id("app-picker-list")
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.xs)
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .when(empty, |list| {
                        list.child(
                            div()
                                .id("app-picker-empty")
                                .py(tokens.spacing.lg)
                                .text_center()
                                .text_color(tokens.colors.muted_foreground)
                                .child("No matching applications"),
                        )
                    })
                    .children(rows),
            )
    }
}
