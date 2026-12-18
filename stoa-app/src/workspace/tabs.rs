use super::*;

use gpui::{ClickEvent, IntoElement, div, px};

impl Workspace {
    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        let current = self.nav.read(cx).history_state();
        self.tabs.set_active_history(current);
        self.tabs.open_path(path);
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    pub(super) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.nav.read(cx).history_state();
        self.tabs.set_active_history(current);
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
        let current = self.nav.read(cx).history_state();
        self.tabs.set_active_history(current);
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
        let current = self.nav.read(cx).history_state();
        self.tabs.set_active_history(current);
        if !cycle(&mut self.tabs) {
            return;
        }
        self.activate_active_tab(cx);
        self.focus_list(window, cx);
    }

    pub(super) fn activate_active_tab(&mut self, cx: &mut Context<Self>) {
        let history = self.tabs.active_history().clone();
        let path = history.current.clone();
        self.nav
            .update(cx, |nav, cx| nav.restore_history(history, cx));
        self.navigate_to(path, cx);
    }

    /// Keep the active tab's cached path and history in step with navigation.
    pub(super) fn sync_active_tab(&mut self, cx: &App) {
        let history = self.nav.read(cx).history_state();
        self.tabs.set_active_history(history);
    }

    /// A single-tab workspace needs no strip: tabs only appear once a second
    /// folder is opened. Each tab is its folder name; hair-thin vertical rules
    /// separate them, with no underline rails or trailing controls.
    pub(super) fn render_tab_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tokens = cx.theme().semantic_tokens();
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
