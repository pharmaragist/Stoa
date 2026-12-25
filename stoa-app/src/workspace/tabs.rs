use super::*;

use gpui::{ClickEvent, IntoElement, div, px};

impl Workspace {
    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        self.open_path_in_new_tab(path, window, cx);
    }

    pub(super) fn open_path_in_new_tab(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot_pane_histories(cx);
        self.tabs.open_path(path);
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    pub(super) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.snapshot_pane_histories(cx);
        if !self.tabs.close_active() {
            return;
        }
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index == self.tabs.active_index() {
            self.focus_list(window, cx);
            return;
        }
        self.snapshot_pane_histories(cx);
        if !self.tabs.select(index) {
            return;
        }
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    pub(super) fn next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(|tabs| tabs.next(), window, cx);
    }

    pub(super) fn previous_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(|tabs| tabs.previous(), window, cx);
    }

    fn cycle_tab(
        &mut self,
        cycle: impl FnOnce(&mut Tabs) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot_pane_histories(cx);
        if !cycle(&mut self.tabs) {
            return;
        }
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    /// Restores both histories and both lists from the newly active tab.
    pub(super) fn activate_active_tab(&mut self, cx: &mut Context<Self>) {
        let primary = self.tabs.active_history().clone();
        let secondary = self.tabs.active_secondary().clone();
        let pane = self.tabs.active().pane();
        self.panes[0]
            .nav
            .update(cx, |nav, cx| nav.restore_history(primary.clone(), cx));
        self.panes[1]
            .nav
            .update(cx, |nav, cx| nav.restore_history(secondary.clone(), cx));
        self.active_pane = pane;
        self.refresh_pane_aliases();
        self.navigate_pane(0, primary.current, cx);
        self.navigate_pane(1, secondary.current, cx);
        self.sync_search_state(cx);
        self.sync_nav_state(cx);
        self.sync_entries(cx);
    }

    /// Keep the active tab's cached path and history in step with navigation.
    pub(super) fn sync_active_tab(&mut self, cx: &App) {
        self.sync_active_pane_history(cx);
    }

    /// Toggle split view for the active tab only. The other tabs keep their
    /// own flag and secondary history.
    pub(super) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.snapshot_pane_histories(cx);
        let split = self.tabs.toggle_split();
        if !split {
            self.set_active_pane(0, cx);
        }
        cx.notify();
    }

    pub(super) fn split_pane(
        &mut self,
        axis: stoa_app::tabs::SplitAxis,
        cx: &mut Context<Self>,
    ) {
        self.snapshot_pane_histories(cx);
        let active = self.active_pane;
        let other = if active == 0 { 1 } else { 0 };
        if self.tabs.split_active_pane(axis, other) {
            self.set_active_pane(other, cx);
            cx.notify();
        }
    }

    pub(super) fn close_active_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.tabs.close_active_pane(self.active_pane) {
            self.set_active_pane(next, cx);
            cx.notify();
        }
    }

    pub(super) fn focus_pane_direction(
        &mut self,
        direction: stoa_app::tabs::PaneDirection,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.tabs.active_pane_neighbor(direction) {
            if self.set_active_pane(target, cx) {
                cx.notify();
            }
        }
    }

    pub(super) fn resize_active_pane(
        &mut self,
        direction: stoa_app::tabs::PaneDirection,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.resize_active_pane(direction, 500) {
            cx.notify();
        }
    }

    pub(super) fn toggle_zoom_pane(&mut self, cx: &mut Context<Self>) {
        self.tabs.toggle_zoom_active_pane();
        cx.notify();
    }

    /// A single-tab workspace needs no strip: tabs only appear once a second
    /// folder is opened. Each tab is its folder name; hair-thin vertical rules
    /// separate them, with no underline rails or trailing controls.
    pub(super) fn render_tab_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tokens = stoa_app::theme::semantic_tokens(cx);
        let tabs = self.tabs.tabs();
        if tabs.len() <= 1 {
            return div().into_any_element();
        }

        let mut strip = div()
            .id("stoa-tab-strip")
            .h(px(36.))
            .mb(tokens.spacing.sm)
            .flex()
            .items_center()
            .gap(tokens.spacing.sm)
            .px(tokens.spacing.lg)
            .overflow_x_hidden();

        for (index, tab) in tabs.iter().enumerate() {
            if index > 0 {
                strip = strip.child(
                    div()
                        .w(tokens.spacing.hairline)
                        .h(px(14.))
                        .flex_none()
                        .bg(tokens.colors.border),
                );
            }
            let color = if index == self.tabs.active_index() {
                tokens.colors.foreground
            } else {
                tokens.colors.muted_foreground
            };
            strip = strip.child(
                div()
                    .id(("stoa-tab", index))
                    .flex()
                    .items_center()
                    .h_full()
                    .px(tokens.spacing.lg)
                    .cursor_pointer()
                    .text_color(color)
                    .hover(|style| style.text_color(tokens.colors.foreground))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.select_tab(index, window, cx);
                    }))
                    .child(tab.title().clone()),
            );
        }

        strip.into_any_element()
    }
}
