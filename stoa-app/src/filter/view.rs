use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window,
    div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use stoa_core::api::{Entry, ListOptions};

use crate::actions::{ApplyFilter, ClearFilter, StartFilter};
use crate::theme::theme_element_id;
use super::{FilterBackend, FilterController, FilterEvent, SelectionSnapshot};

pub struct FilterBar {
    controller: FilterController,
    input: Entity<InputState>,
    backend: Arc<dyn FilterBackend>,
    pending: Option<Task<()>>,
    list_focus: Option<FocusHandle>,
    selection: Option<SelectionSnapshot>,
    editing: bool,
    error: Option<SharedString>,
    _subscription: Subscription,
}

impl FilterBar {
    pub fn new(
        path: PathBuf,
        options: ListOptions,
        backend: Arc<dyn FilterBackend>,
        interval: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let query = this.input.read(cx).value().to_string();
                this.on_query_changed(query, cx);
            }
        });
        Self {
            controller: FilterController::new(path, options, interval),
            input,
            backend,
            pending: None,
            list_focus: None,
            selection: None,
            editing: false,
            error: None,
            _subscription: subscription,
        }
    }

    pub fn results(&self) -> &[Entry] {
        self.controller.results()
    }

    pub fn query(&self) -> &str {
        self.controller.query()
    }

    pub fn is_active(&self) -> bool {
        self.controller.is_active()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn set_selection_snapshot(&mut self, selection: SelectionSnapshot) {
        self.selection = Some(selection);
    }

    pub fn set_entries(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        self.controller.set_entries(entries);
        cx.notify();
    }

    pub fn set_directory(
        &mut self,
        path: PathBuf,
        options: ListOptions,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending = None;
        self.selection = None;
        self.editing = false;
        self.error = None;
        self.controller.set_directory(path, options, entries);
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        cx.notify();
    }

    pub fn begin(
        &mut self,
        selection: SelectionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection = Some(selection.clone());
        self.editing = true;
        self.error = None;
        self.controller.begin(selection);
        let query = self.input.read(cx).value().to_string();
        if !query.is_empty() {
            self.on_query_changed(query, cx);
        }
        cx.emit(FilterEvent::Started);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.focus_list(window, cx);
        cx.notify();
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.editing = false;
        self.error = None;
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        let Some(selection) = self.controller.clear() else {
            self.focus_list(window, cx);
            cx.notify();
            return;
        };
        self.selection = Some(selection.clone());
        self.focus_list(window, cx);
        cx.emit(FilterEvent::Cleared { selection });
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        if self.is_active() {
            self.editing = true;
            self.input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        let selection = self.selection.clone().unwrap_or_default();
        self.begin(selection, window, cx);
    }

    fn focus_list(&self, window: &mut Window, cx: &mut App) {
        if let Some(handle) = &self.list_focus {
            window.focus(handle, cx);
        }
    }

    fn on_query_changed(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(request) = self
            .controller
            .set_query(query, cx.background_executor().now())
        else {
            return;
        };
        self.error = None;
        cx.emit(FilterEvent::Changed {
            query: request.query.clone(),
        });
        let generation = request.generation;
        let query = request.query;
        let path = request.path;
        let options = request.options;
        let delay = request.delay;
        let backend = self.backend.clone();
        let filter_query = query.clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let result = cx
                .background_executor()
                .spawn(async move { backend.filter(&path, &filter_query, &options) })
                .await;
            let outcome = this.update(cx, |this, cx| {
                if generation != this.controller.generation() || query != this.controller.query() {
                    return;
                }
                match result {
                    Ok(entries) => {
                        if !this
                            .controller
                            .apply_remote(generation, &query, Ok(entries))
                        {
                            return;
                        }
                        this.error = None;
                    }
                    Err(error) => {
                        this.error = Some(SharedString::from(format!(
                            "Filter {:?} failed: {}",
                            query, error
                        )));
                    }
                }
                cx.notify();
            });
            if let Err(error) = outcome {
                tracing::warn!("filter update for {:?} was dropped: {}", query, error);
            }
        }));
    }
}

impl EventEmitter<FilterEvent> for FilterBar {}

impl Render for FilterBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let mut root = div()
            .id(theme_element_id("filter-bar"))
            .flex()
            .flex_col()
            .on_action(cx.listener(|this: &mut Self, _: &StartFilter, window, cx| {
                this.start(window, cx);
            }));

        if self.editing {
            root = root
                .key_context("search")
                .bg(tokens.colors.surface)
                .text_color(tokens.colors.foreground)
                .text_size(tokens.typography.sm.size)
                .px(tokens.spacing.xs)
                .py(tokens.spacing.xxs)
                .on_action(cx.listener(|this: &mut Self, _: &Escape, window, cx| {
                    this.clear(window, cx);
                }))
                .on_action(cx.listener(|this: &mut Self, _: &ClearFilter, window, cx| {
                    this.clear(window, cx);
                }))
                .on_action(cx.listener(|this: &mut Self, _: &ApplyFilter, window, cx| {
                    this.accept(window, cx);
                }))
                .child(
                    div()
                        .id(theme_element_id("filter-input"))
                        .child(Input::new(&self.input)),
                );
        } else {
            root = root.key_context("list");
        }

        if let Some(error) = &self.error {
            root = root.child(
                div()
                    .id(theme_element_id("filter-error"))
                    .py(tokens.spacing.xxs)
                    .text_color(tokens.colors.destructive)
                    .text_size(tokens.typography.xs.size)
                    .child(error.clone()),
            );
        }

        root
    }
}
