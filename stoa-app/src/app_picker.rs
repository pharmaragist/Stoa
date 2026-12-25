use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, img, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{IconName, h_flex};

use crate::actions::{Cancel as CancelDialogAction, Confirm as ConfirmDialogAction};
use crate::chrome::{render_panel_header, render_panel_search_field};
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
        let hover = tokens.colors.muted.alpha(0.5);
        let active_bg = tokens.colors.selection;
        let empty = self.visible.is_empty();
        let selected = self.selected;

        let rows = self.visible.iter().enumerate().map(|(index, app)| {
            let choice = app.clone();
            let right_click_choice = app.clone();
            let icon = app.icon.as_deref().map(system_icons::icon_resource);
            let is_selected = index == selected;
            h_flex()
                .id(("app-picker-row", index))
                .mx(spacing.md)
                .px(spacing.lg)
                .py(spacing.sm)
                .items_center()
                .gap(spacing.md)
                .rounded(tokens.radius.full)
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
                            .w(px(36.))
                            .h(px(36.))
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
                        .font_weight(tokens.typography.md.weight)
                        .text_color(tokens.colors.foreground)
                        .child(app.name.clone()),
                )
        });

        div()
            .id("app-picker")
            .size_full()
            .min_h_0()
            .min_w_0()
            .pt(spacing.md)
            .flex()
            .flex_col()
            .gap(spacing.md)
            .bg(tokens.colors.surface)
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
            .child(render_panel_header(
                "app-picker-back",
                self.title.clone(),
                Some(self.subtitle.clone()),
                &tokens,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close(window, cx);
                }),
            ))
            .child(render_panel_search_field(
                &self.input,
                Some(IconName::Search),
                &tokens,
            ))
            .child(
                div()
                    .id("app-picker-list")
                    .flex_1()
                    .min_h_0()
                    .pb(spacing.xl)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .flex()
                    .flex_col()
                    .gap(spacing.xs)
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
