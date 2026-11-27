use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Subscription, Task, Window, div,
};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use stoa_core::api::{Entry, ListOptions};

use super::{ClearFilter, FilterBackend, FilterController, FilterEvent, SelectionSnapshot};

pub struct FilterBar {
    controller: FilterController,
    input: Entity<InputState>,
    backend: Arc<dyn FilterBackend>,
    pending: Option<Task<()>>,
    list_focus: Option<FocusHandle>,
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

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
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
        self.controller.begin(selection);
        let query = self.input.read(cx).value().to_string();
        if !query.is_empty() {
            self.on_query_changed(query, cx);
        }
        cx.emit(FilterEvent::Started);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.controller.clear() else {
            return;
        };
        self.pending = None;
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.focus_list(window, cx);
        cx.emit(FilterEvent::Cleared { selection });
        cx.notify();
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
            let _ = this.update(cx, |this, cx| {
                this.controller.apply_remote(generation, &query, result);
                cx.notify();
            });
        }));
    }
}

impl EventEmitter<FilterEvent> for FilterBar {}

impl Render for FilterBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_active() {
            return div();
        }

        div()
            .key_context("search")
            .on_action(cx.listener(|this: &mut Self, _: &Escape, window, cx| {
                this.clear(window, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &ClearFilter, window, cx| {
                this.clear(window, cx);
            }))
            .child(Input::new(&self.input))
    }
}
