//! Reusable element builders for drag sources and drop targets.
//!
//! Hover feedback is applied through GPUI's `drag_over` styles with semantic
//! tokens, so it needs no per-frame allocation and no controller notification.
//! The controller only tracks whether a drag is active, what is hovered and
//! which exact external paths are being dragged over the list.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AppContext, Context, Div, Entity, ExternalPaths, ImageSource, InteractiveElement,
    ParentElement, Pixels, Point, Render, Resource, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, img, px,
};
use gpui_component::SemanticThemeTokens;

use super::model::{
    DndController, DndHoverTarget, DndOperation, DndPayload, operation_for_modifiers,
};

fn drag_over_styles(element: Stateful<Div>, tokens: &SemanticThemeTokens) -> Stateful<Div> {
    let highlight = tokens.colors.selection;
    // Highlight only: applying a border here would change the hovered row's
    // layout box on every pointer move, which reads as jitter during a drag.
    element
        .drag_over::<DndPayload>(move |style, _, _, _| style.bg(highlight))
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(highlight))
}

fn drop_listeners(
    element: Stateful<Div>,
    controller: &Entity<DndController>,
    into: Option<Arc<Path>>,
) -> Stateful<Div> {
    let dnd_internal = controller.clone();
    let internal_into = into.clone();
    let element = element.on_drop::<DndPayload>(move |payload, window, app| {
        let operation = operation_for_modifiers(window.modifiers());
        dnd_internal.update(app, |controller, cx| {
            controller.drop_internal(
                payload,
                operation,
                internal_into.as_deref().map(Path::to_path_buf),
                cx,
            );
        });
    });

    // Wayland reports no modifiers for platform file drags, so `window.modifiers()`
    // would turn every external drop into a Move. The inbound drag advertises
    // Copy; keep that unless a future platform supplies real modifier state.
    let dnd_external = controller.clone();
    element.on_drop::<ExternalPaths>(move |paths, _window, app| {
        dnd_external.update(app, |controller, cx| {
            controller.drop_external(
                paths,
                DndOperation::Copy,
                into.as_deref().map(Path::to_path_buf),
                cx,
            );
        });
    })
}

struct DragPreview {
    label: SharedString,
    icon: Option<Resource>,
    count_label: Option<SharedString>,
    /// Grab point inside the row. GPUI paints the preview at
    /// `cursor - offset`, so padding by the same amount puts the chip exactly
    /// under the pointer instead of at the row's left edge.
    offset: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let mut chip = gpui::div()
            .flex()
            .items_center()
            .gap(tokens.spacing.sm)
            .max_w(px(280.))
            .px(tokens.spacing.sm)
            .py(px(5.))
            .rounded(tokens.radius.md)
            .bg(tokens.colors.surface)
            .border(tokens.spacing.hairline)
            .border_color(tokens.colors.border)
            .text_color(tokens.colors.foreground)
            .text_size(tokens.typography.sm.size);
        if let Some(icon) = self.icon.clone() {
            chip = chip.child(
                img(ImageSource::Resource(icon))
                    .w(px(18.))
                    .h(px(18.))
                    .flex_shrink_0(),
            );
        }
        chip = chip.child(gpui::div().truncate().child(self.label.clone()));
        if let Some(count_label) = self.count_label.clone() {
            chip = chip.child(
                gpui::div()
                    .flex_shrink_0()
                    .px(tokens.spacing.xs)
                    .rounded(tokens.radius.sm)
                    .bg(tokens.colors.selection)
                    .child(count_label),
            );
        }
        gpui::div()
            .pl(self.offset.x + px(6.))
            .pt(self.offset.y + px(6.))
            .child(chip)
    }
}

/// Makes a row both a drag source and a drop target.
///
/// Pass `into = Some(path)` only for directory rows; other rows drop into the
/// folder the host is already viewing. Internal drags are promoted to native
/// Wayland file drags by GPUI when the pointer leaves the window.
pub fn draggable_row(
    row: Stateful<Div>,
    controller: &Entity<DndController>,
    payload: &DndPayload,
    into: Option<Arc<Path>>,
    highlight_on_drag: bool,
    preview_icon: Option<Resource>,
    tokens: &SemanticThemeTokens,
) -> Stateful<Div> {
    let dnd_start = controller.clone();
    let row = row
        .on_drag(payload.clone(), move |dragged, offset, _, app| {
            dnd_start.update(app, |controller, cx| {
                controller.begin_internal_drag(cx);
            });
            // Built once when the gesture starts, not on every frame the row
            // is painted while the list sits under the drag.
            let label = if dragged.items().is_empty() {
                SharedString::from("Empty")
            } else if dragged.items().len() == 1 {
                dragged.items()[0]
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(SharedString::from)
                    .unwrap_or_else(|| SharedString::from("File"))
            } else {
                SharedString::from(format!("{} items", dragged.items().len()))
            };
            let count = dragged.items().len();
            let count_label = (count > 1).then(|| SharedString::from(count.to_string()));
            let icon = preview_icon.clone();
            app.new(|_| DragPreview {
                label,
                icon,
                count_label,
                offset,
            })
        })
        .external_drag_payload::<DndPayload>(|payload, _, _| Some(payload.external_payload()));
    drop_target_row(row, controller, into, highlight_on_drag, tokens)
}

/// Adds internal and platform drop handling plus hover feedback to a row.
pub fn drop_target_row(
    row: Stateful<Div>,
    controller: &Entity<DndController>,
    into: Option<Arc<Path>>,
    highlight_on_drag: bool,
    tokens: &SemanticThemeTokens,
) -> Stateful<Div> {
    let dnd_exit = controller.clone();
    let row = drop_listeners(row, controller, into).on_file_drop_exit(move |_, _, app| {
        dnd_exit.update(app, |controller, cx| {
            controller.cancel(cx);
        });
    });
    // Only real directory rows highlight on drag-over. File rows still carry
    // their owning pane's path so drops in split view target the right pane.
    if highlight_on_drag {
        drag_over_styles(row, tokens)
    } else {
        row
    }
}

/// Adds drop handling, external-path capture and hover feedback to the list
/// viewport. Attach this once to the list body, not to individual rows.
///
/// The viewport accepts drops in empty space (targeting `into`, the owning
/// pane's directory) but never paints a drag-over highlight: highlighting the
/// whole list body read as the entire screen lighting up. Only concrete
/// directory rows highlight.
pub fn drop_target_viewport(
    viewport: Stateful<Div>,
    controller: &Entity<DndController>,
    into: Option<Arc<Path>>,
) -> Stateful<Div> {
    let dnd_hover = controller.clone();
    let viewport = viewport.on_hover(move |hovered, _, app| {
        let target = if *hovered && dnd_hover.read(app).is_drag_active() {
            Some(DndHoverTarget::List)
        } else {
            None
        };
        dnd_hover.update(app, |controller, cx| {
            controller.set_hover(target, cx);
        });
    });

    let dnd_external = controller.clone();
    let viewport = viewport.on_drag_move::<ExternalPaths>(move |event, _, app| {
        let paths = event.dragged_item().downcast_ref::<ExternalPaths>();
        dnd_external.update(app, |controller, cx| {
            if let Some(paths) = paths {
                controller.set_external_paths(paths.paths(), cx);
            }
        });
    });

    let dnd_exit = controller.clone();
    let viewport = viewport.on_file_drop_exit(move |_, _, app| {
        dnd_exit.update(app, |controller, cx| {
            controller.cancel(cx);
        });
    });

    drop_listeners(viewport, controller, into)
}
