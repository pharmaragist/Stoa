use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, img, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{IconName, Sizable as _, Size, h_flex};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::open_with::App as OpenWithApp;
use crate::system_icons;

type PickCallback = Rc<dyn Fn(&OpenWithApp, &mut Window, &mut App) + 'static>;
type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

pub struct AppPicker {
    title: SharedString,
    subtitle: SharedString,
    apps: Vec<OpenWithApp>,
    visible: Vec<OpenWithApp>,
    selected: usize,
    scroll_handle: ScrollHandle,
    input: Entity<InputState>,
    focus_handle: FocusHandle,
    on_pick: Option<PickCallback>,
    on_close: Option<CloseCallback>,
    closed: bool,
    _subscription: Subscription,
}

impl AppPicker {
    pub fn new(
        title: &'static str,
        apps: Vec<OpenWithApp>,
        mime: String,
        window: &mut Window,
        cx: &mut App,
        on_pick: impl Fn(&OpenWithApp, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        let picker = cx.new(|cx| {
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
                title: SharedString::new_static(title),
                subtitle: SharedString::from(mime),
                apps,
                visible,
                selected: 0,
                scroll_handle: ScrollHandle::new(),
                input,
                focus_handle: cx.focus_handle(),
                on_pick: Some(Rc::new(on_pick)),
                on_close: Some(Rc::new(on_close)),
                closed: false,
                _subscription: subscription,
            }
        });
        let input = picker.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        picker
    }

    fn choose(&mut self, app: &OpenWithApp, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let Some(on_pick) = self.on_pick.take() {
            on_pick(app, window, cx);
        }
        self.notify_close(window, cx);
    }

    fn choose_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.visible.get(self.selected).cloned() else {
            return;
        };
        self.choose(&app, window, cx);
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, len as isize - 1) as usize;
        if next != self.selected {
            self.selected = next;
            self.scroll_handle.scroll_to_item(next);
            cx.notify();
        }
    }

    fn refresh_visible(&mut self, cx: &App) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        self.visible = self
            .apps
            .iter()
            .filter(|app| query.is_empty() || app.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        self.selected = 0;
        self.scroll_handle.scroll_to_item(0);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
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
        let tokens = crate::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let hover = tokens.colors.muted.alpha(0.65);
        let active_bg = tokens.colors.selection;
        let empty = self.visible.is_empty();
        let count = self.visible.len();
        let selected = self.selected;

        let rows = self.visible.iter().enumerate().map(|(index, app)| {
            let choice = app.clone();
            let right_click_choice = app.clone();
            let icon = app.icon.as_deref().map(system_icons::icon_resource);
            let show_sep = index + 1 < count;
            let is_selected = index == selected;
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    h_flex()
                        .id(("app-picker-row", index))
                        .w_full()
                        .items_center()
                        .gap(spacing.md)
                        .px(spacing.md)
                        .py(spacing.md)
                        .rounded(tokens.radius.lg)
                        .cursor_pointer()
                        .when(is_selected, |this| this.bg(active_bg))
                        .when(!is_selected, |this| this.hover(move |s| s.bg(hover)))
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
                                    .w(px(40.))
                                    .h(px(40.))
                                    .flex_none(),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(tokens.typography.lg.size)
                                .line_height(tokens.typography.lg.line_height)
                                .font_weight(FontWeight::MEDIUM)
                                .child(app.name.clone()),
                        ),
                )
                .when(show_sep, |this| {
                    this.child(
                        div()
                            .h(spacing.hairline)
                            .ml(px(40.) + spacing.md + spacing.sm)
                            .mr(spacing.sm)
                            .bg(tokens.colors.border.opacity(0.65)),
                    )
                })
        });

        div()
            .id("app-picker")
            .size_full()
            .min_h_0()
            .min_w_0()
            .p(spacing.lg)
            .flex()
            .flex_col()
            .gap(spacing.md)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CancelDialogAction, window, cx| {
                this.close(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConfirmDialogAction, window, cx| {
                this.choose_selected(window, cx);
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "down" => {
                        cx.stop_propagation();
                        this.move_selection(1, cx);
                    }
                    "up" => {
                        cx.stop_propagation();
                        this.move_selection(-1, cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }
                    "enter" => {
                        cx.stop_propagation();
                        this.choose_selected(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(spacing.sm)
                    .child(
                        Button::new("app-picker-back")
                            .icon(IconName::ArrowLeft)
                            .ghost()
                            .with_size(Size::Medium)
                            .rounded_full()
                            .tooltip("Back")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(tokens.typography.xl.size)
                                    .line_height(tokens.typography.xl.line_height)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(tokens.typography.md.size)
                                    .line_height(tokens.typography.md.line_height)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(self.subtitle.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .pb(spacing.xs)
                    .border_b(spacing.hairline)
                    .border_color(tokens.colors.border)
                    .child(
                        Input::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .with_size(Size::Large)
                            .px_0()
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .id("app-picker-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .flex()
                    .flex_col()
                    .when(empty, |list| {
                        list.child(crate::chrome::placeholder(
                            &tokens,
                            gpui_kit_assets::IconName::Search,
                            "No matching applications",
                            "Try a different search term.",
                        ))
                    })
                    .children(rows),
            )
    }
}
