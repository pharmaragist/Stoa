use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, Size};
use stoa_core::api::{Entry, ListOptions};

use super::controller::normalize_selection;
use super::{FilterBackend, FilterController, FilterEvent, SelectionSnapshot};
use crate::actions::{ApplyFilter, ClearFilter, StartFilter};
use crate::theme::theme_element_id;

pub struct FilterBar {
    controller: FilterController,
    input: Entity<InputState>,
    backend: Arc<dyn FilterBackend>,
    pending: Option<Task<()>>,
    list_focus: Option<FocusHandle>,
    selection: Option<SelectionSnapshot>,
    applied_entries: Option<Arc<Vec<Entry>>>,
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search folder…"));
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
            applied_entries: None,
            editing: false,
            error: None,
            _subscription: subscription,
        }
    }

    pub fn results(&self) -> &[Entry] {
        self.controller.results()
    }

    pub fn results_shared(&self) -> Arc<Vec<Entry>> {
        self.controller.results_shared()
    }

    pub fn query(&self) -> &str {
        self.controller.query()
    }

    pub fn generation(&self) -> u64 {
        self.controller.generation()
    }

    pub fn is_active(&self) -> bool {
        self.controller.is_active()
    }

    pub fn is_visible(&self) -> bool {
        self.editing || self.is_active() || self.error.is_some()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_list_focus(&mut self, handle: FocusHandle) {
        self.list_focus = Some(handle);
    }

    pub fn context(&self) -> (&Path, &ListOptions) {
        (self.controller.path(), self.controller.options())
    }

    pub fn set_selection_snapshot(&mut self, selection: SelectionSnapshot) {
        self.selection = Some(selection);
    }

    pub fn set_entries(&mut self, entries: Arc<Vec<Entry>>, cx: &mut Context<Self>) {
        if self
            .applied_entries
            .as_ref()
            .is_some_and(|applied| Arc::ptr_eq(applied, &entries))
        {
            return;
        }
        self.applied_entries = Some(entries.clone());
        let previous = self.selection.take();
        let normalized = previous
            .as_ref()
            .map(|selection| normalize_selection(selection.clone(), &entries));
        let selection_changed = previous != normalized;
        self.selection = normalized;
        let entries_changed = self.controller.set_entries(entries);
        if selection_changed || entries_changed {
            cx.notify();
        }
    }

    pub fn set_context(&mut self, path: PathBuf, options: ListOptions, cx: &mut Context<Self>) {
        if self.controller.set_context(path, options) {
            self.applied_entries = None;
            cx.notify();
        }
    }

    pub fn reset_context(&mut self, path: PathBuf, options: ListOptions, cx: &mut Context<Self>) {
        self.pending = None;
        self.selection = None;
        self.applied_entries = None;
        self.editing = false;
        self.error = None;
        self.controller.set_directory(path, options, Vec::new());
        cx.notify();
    }

    pub fn clear_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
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

    /// Opens the filter from a typed character, the way a file manager starts
    /// a search when the list has focus. Further typing lands in the input;
    /// typing again after an accepted search extends the existing query.
    pub fn type_search(
        &mut self,
        ch: char,
        selection: SelectionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut query = if self.is_active() {
            self.input.read(cx).value().to_string()
        } else {
            String::new()
        };
        query.push(ch);
        self.input
            .update(cx, |input, cx| input.set_value(query.clone(), window, cx));
        self.editing = true;
        self.error = None;
        if !self.controller.is_active() {
            self.selection = Some(selection.clone());
            self.controller.begin(selection);
            cx.emit(FilterEvent::Started);
        }
        self.on_query_changed(query, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An empty query is not a search: treat Enter as cancelling the filter
        // instead of leaving an invisible active filter behind.
        if self.input.read(cx).value().trim().is_empty() {
            self.clear(window, cx);
            return;
        }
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
        let (path, options) = self.controller.context();
        cx.emit(FilterEvent::Cleared {
            selection,
            path: path.to_path_buf(),
            options: options.clone(),
        });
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
        let generation = request.generation;
        let query = request.query;
        let path = request.path;
        let options = request.options;
        let delay = request.delay;
        cx.emit(FilterEvent::Changed {
            generation,
            query: query.clone(),
            path: path.clone(),
            options: options.clone(),
        });
        let backend = self.backend.clone();
        let filter_query = query.clone();
        let filter_path = path.clone();
        let filter_options = options.clone();
        let guard_path = path.clone();
        let guard_options = options.clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let result = cx
                .background_executor()
                .spawn(async move { backend.filter(&filter_path, &filter_query, &filter_options) })
                .await;
            let outcome = this.update(cx, |this, cx| {
                if !this.controller.accepts_remote(generation, &query)
                    || !this.controller.in_context(&guard_path, &guard_options)
                {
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
                        this.controller.consume_request();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let visible = self.is_visible();

        let root = div()
            .id(theme_element_id("filter-bar"))
            .w_full()
            .flex()
            .justify_end()
            .on_action(cx.listener(|this: &mut Self, _: &StartFilter, window, cx| {
                this.start(window, cx);
            }));

        if !visible {
            return root.key_context("list");
        }

        let match_count = self.controller.results().len();
        let has_query = !self.input.read(cx).value().is_empty();
        let max_popup_w = (window.viewport_size().width - px(32.))
            .max(px(240.))
            .min(px(360.));

        let mut popup = div()
            .id(theme_element_id("filter-popup"))
            .w(max_popup_w)
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                    .w_full()
                    .h(px(50.))
                    .pl(px(18.))
                    .pr(px(10.))
                    .rounded(px(24.))
                    .bg(tokens.colors.surface)
                    .text_color(tokens.colors.foreground)
                    .shadow_md()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Icon::new(IconName::Search)
                            .with_size(Size::Medium)
                            .flex_shrink_0()
                            .text_color(if self.editing {
                                tokens.colors.accent
                            } else {
                                tokens.colors.muted_foreground
                            }),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .with_size(Size::Medium)
                                .px_0()
                                .w_full(),
                        ),
                    )
                    .when(has_query, |pill| {
                        pill.child(
                            div()
                                .flex_shrink_0()
                                .h(px(26.))
                                .px(px(10.))
                                .rounded(px(12.))
                                .bg(tokens.colors.muted.alpha(0.55))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(tokens.colors.muted_foreground)
                                .child(format!("{match_count}")),
                        )
                    })
                    .child(
                        div()
                            .id(theme_element_id("filter-close"))
                            .w(px(32.))
                            .h(px(32.))
                            .rounded(px(14.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(tokens.colors.muted_foreground)
                            .hover(|s| {
                                s.bg(tokens.colors.muted.alpha(0.75))
                                    .text_color(tokens.colors.foreground)
                            })
                            .active(|s| s.bg(tokens.colors.muted))
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.clear(window, cx);
                            }))
                            .child(Icon::new(IconName::Close).with_size(Size::Small)),
                    ),
            );

        if let Some(error) = &self.error {
            popup = popup.child(
                div()
                    .id(theme_element_id("filter-error"))
                    .w_full()
                    .px(px(18.))
                    .py(px(10.))
                    .rounded(px(18.))
                    .bg(tokens.colors.surface)
                    .shadow_md()
                    .text_color(tokens.colors.destructive)
                    .text_size(tokens.typography.xs.size)
                    .child(error.clone()),
            );
        }

        root.key_context(if self.editing { "search" } else { "list" })
            .child(popup)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind};

    use super::{SelectionSnapshot, normalize_selection};

    fn entry(id: u64) -> Entry {
        let name = id.to_string();
        Entry {
            id,
            name: OsString::from(name.as_str()),
            path: PathBuf::from(name.as_str()),
            kind: EntryKind::File,
            link_target: None,
            size: 0,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    #[test]
    fn refreshed_entries_drop_stale_selection_ids() {
        let entries = [entry(1), entry(3)];
        let snapshot = SelectionSnapshot {
            selected: vec![1, 2, 3, 2],
            focused: Some(2),
        };

        let normalized = normalize_selection(snapshot, &entries);

        assert_eq!(normalized.selected, [1, 3]);
        assert_eq!(normalized.focused, None);
    }

    #[test]
    fn normalized_selection_keeps_a_present_focus() {
        let entries = [entry(1), entry(3)];
        let snapshot = SelectionSnapshot {
            selected: vec![3, 1, 3],
            focused: Some(1),
        };

        let normalized = normalize_selection(snapshot, &entries);

        assert_eq!(normalized.selected, [3, 1]);
        assert_eq!(normalized.focused, Some(1));
    }
}
