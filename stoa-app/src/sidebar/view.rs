use std::path::{Path, PathBuf};

use gpui::{
    ClickEvent, Context, Div, ElementId, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use gpui_component::{ActiveTheme as _, SemanticThemeTokens};

use super::model::{
    SidebarEvent, SidebarRow, activate_event, default_pins_path, drives, load_pins, places,
    save_pins, unpin_event,
};

pub struct SidebarView {
    places: Vec<SidebarRow>,
    drives: Vec<SidebarRow>,
    pins: Vec<PathBuf>,
    current: Option<PathBuf>,
    config_path: PathBuf,
}

impl SidebarView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config_path = default_pins_path();
        let mut this = Self {
            places: places(),
            drives: Vec::new(),
            pins: load_pins(&config_path),
            current: None,
            config_path,
        };
        this.refresh_drives(cx);
        this
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    pub fn pins(&self) -> &[PathBuf] {
        &self.pins
    }

    pub fn set_current(&mut self, path: impl Into<PathBuf>, cx: &mut Context<Self>) {
        self.current = Some(path.into());
        cx.notify();
    }

    pub fn refresh_drives(&mut self, cx: &mut Context<Self>) {
        self.drives = drives();
        cx.notify();
    }

    pub fn pin(&mut self, path: impl Into<PathBuf>, cx: &mut Context<Self>) {
        let path = path.into();
        if self.pins.iter().any(|pinned| pinned == &path) {
            return;
        }
        self.pins.push(path);
        self.persist();
        cx.notify();
    }

    pub fn unpin(&mut self, path: &Path, cx: &mut Context<Self>) {
        let before = self.pins.len();
        self.pins.retain(|pinned| pinned.as_path() != path);
        if self.pins.len() == before {
            return;
        }
        self.persist();
        cx.notify();
    }

    pub fn toggle_pin(&mut self, path: impl Into<PathBuf>, cx: &mut Context<Self>) {
        let path = path.into();
        if self.pins.iter().any(|pinned| pinned == &path) {
            self.unpin(&path, cx);
        } else {
            self.pin(path, cx);
        }
    }

    fn persist(&self) {
        save_pins(&self.config_path, &self.pins);
    }

    fn emit_activation(&mut self, row: &SidebarRow, cx: &mut Context<Self>) {
        cx.emit(activate_event(row));
    }

    fn emit_unpin(&mut self, row: &SidebarRow, cx: &mut Context<Self>) {
        if let Some(event) = unpin_event(row) {
            cx.emit(event);
        }
    }

    fn row_id(section: &'static str, index: usize, part: &'static str) -> ElementId {
        ElementId::Name(SharedString::from(format!(
            "sidebar-{section}-{index}-{part}"
        )))
    }

    fn heading(label: &'static str, tokens: &SemanticThemeTokens) -> impl IntoElement {
        div()
            .pb(tokens.spacing.xxs)
            .border_b(tokens.spacing.xxs)
            .border_color(tokens.colors.border)
            .text_size(tokens.typography.xs.size)
            .font_weight(tokens.typography.xs.weight)
            .text_color(tokens.colors.muted_foreground)
            .child(SharedString::new_static(label))
    }

    fn empty(label: &'static str, tokens: &SemanticThemeTokens) -> impl IntoElement {
        div()
            .px(tokens.spacing.sm)
            .py(tokens.spacing.xs)
            .text_size(tokens.typography.xs.size)
            .text_color(tokens.colors.muted_foreground)
            .child(SharedString::new_static(label))
    }

    fn row(
        &self,
        section: &'static str,
        index: usize,
        row: SidebarRow,
        tokens: &SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self
            .current
            .as_deref()
            .is_some_and(|path| row.path() == Some(path));
        let (background, foreground) = if selected {
            (tokens.colors.secondary, tokens.colors.secondary_foreground)
        } else {
            (tokens.colors.background, tokens.colors.foreground)
        };
        let height = if row.detail().is_some() {
            tokens.typography.sm.line_height + tokens.typography.xs.line_height + tokens.spacing.xs
        } else {
            tokens.typography.sm.line_height + tokens.spacing.xs
        };

        let navigate = row.clone();
        let aux = row.clone();
        let mut label = div()
            .id(Self::row_id(section, index, "label"))
            .flex()
            .flex_1()
            .min_w(tokens.spacing.xxl)
            .flex_col()
            .justify_center()
            .truncate()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.emit_activation(&navigate, cx);
            }))
            .child(SharedString::from(row.label()));
        if let Some(detail) = row.detail() {
            label = label.child(
                div()
                    .text_size(tokens.typography.xs.size)
                    .text_color(tokens.colors.muted_foreground)
                    .truncate()
                    .child(SharedString::from(detail.to_owned())),
            );
        }

        let mut container = div()
            .id(Self::row_id(section, index, "row"))
            .w_full()
            .h(height)
            .flex()
            .items_center()
            .gap(tokens.spacing.xs)
            .px(tokens.spacing.sm)
            .rounded(tokens.radius.sm)
            .bg(background)
            .text_color(foreground)
            .text_size(tokens.typography.sm.size)
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.is_secondary() {
                    this.emit_unpin(&aux, cx);
                }
            }))
            .child(label);

        if matches!(row, SidebarRow::Pin { .. }) {
            let unpin = row.clone();
            container = container.child(
                div()
                    .id(Self::row_id(section, index, "unpin"))
                    .rounded(tokens.radius.sm)
                    .px(tokens.spacing.xs)
                    .text_size(tokens.typography.xs.size)
                    .text_color(tokens.colors.muted_foreground)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.emit_unpin(&unpin, cx);
                    }))
                    .child(SharedString::new_static("Unpin")),
            );
        }
        container
    }
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl Render for SidebarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let mut body = div()
            .id("sidebar")
            .size_full()
            .flex()
            .flex_col()
            .gap(tokens.spacing.xs)
            .p(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size);

        body = body.child(Self::heading("Places", &tokens));
        for (index, row) in self.places.iter().cloned().enumerate() {
            body = body.child(self.row("place", index, row, &tokens, cx));
        }

        body = body.child(Self::heading("Drives", &tokens));
        if self.drives.is_empty() {
            body = body.child(Self::empty("No drives available", &tokens));
        } else {
            for (index, row) in self.drives.iter().cloned().enumerate() {
                body = body.child(self.row("drive", index, row, &tokens, cx));
            }
        }

        body = body.child(Self::heading("Pinned", &tokens));
        if self.pins.is_empty() {
            body = body.child(Self::empty("No pinned folders", &tokens));
        } else {
            for (index, path) in self.pins.iter().cloned().enumerate() {
                body = body.child(self.row("pin", index, SidebarRow::Pin { path }, &tokens, cx));
            }
        }

        body = body.child(Self::heading("Feedback", &tokens));
        body = body.child(self.row("feedback", 0, SidebarRow::Feedback, &tokens, cx));
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_ids_do_not_collide_across_sections_or_parts() {
        assert_eq!(
            SidebarView::row_id("pin", 2, "row"),
            SidebarView::row_id("pin", 2, "row")
        );
        assert_ne!(
            SidebarView::row_id("place", 2, "row"),
            SidebarView::row_id("drive", 2, "row")
        );
        assert_ne!(
            SidebarView::row_id("pin", 2, "label"),
            SidebarView::row_id("pin", 2, "unpin")
        );
    }
}
