//! Reusable element builders for drag sources and drop targets.
//!
//! Hover feedback is applied through GPUI's `drag_over` styles with semantic
//! tokens, so it needs no per-frame allocation and no controller notification.
//! The controller only tracks whether a drag is active, what is hovered and
//! which exact external paths are being dragged over the list.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AppContext, Context, Div, Entity, ExternalPaths, InteractiveElement, ParentElement, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
};
use gpui_component::SemanticThemeTokens;

use super::model::{
    DndController, DndHoverTarget, DndOperation, DndPayload, operation_for_modifiers,
};

fn drag_over_styles(element: Stateful<Div>, tokens: &SemanticThemeTokens) -> Stateful<Div> {
    let highlight = tokens.colors.selection;
    let outline = tokens.colors.border;
    let width = tokens.spacing.hairline;
    element
        .drag_over::<DndPayload>(move |style, _, _, _| {
            style.bg(highlight).border(width).border_color(outline)
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.bg(highlight).border(width).border_color(outline)
        })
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
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl gpui::IntoElement {
        gpui::div()
            .px(gpui::px(12.))
            .py(gpui::px(8.))
            .rounded(gpui::px(12.))
            .bg(gpui::rgba(0x6750a4cc))
            .text_color(gpui::white())
            .text_size(gpui::px(13.))
            .child(self.label.clone())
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
    tokens: &SemanticThemeTokens,
) -> Stateful<Div> {
    let dnd_start = controller.clone();
    let preview_label = if payload.items().is_empty() {
        SharedString::from("Empty")
    } else if payload.items().len() == 1 {
        payload.items()[0]
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .map(SharedString::from)
            .unwrap_or_else(|| SharedString::from("File"))
    } else {
        SharedString::from(format!("{} items", payload.items().len()))
    };
    let row = row
        .on_drag(payload.clone(), move |_, _, _, app| {
            dnd_start.update(app, |controller, cx| {
                controller.begin_internal_drag(cx);
            });
            let label = preview_label.clone();
            app.new(|_| DragPreview { label })
        })
        .external_drag_payload::<DndPayload>(|payload, _, _| Some(payload.external_payload()));
    drop_target_row(row, controller, into, tokens)
}

/// Adds internal and platform drop handling plus hover feedback to a row.
pub fn drop_target_row(
    row: Stateful<Div>,
    controller: &Entity<DndController>,
    into: Option<Arc<Path>>,
    tokens: &SemanticThemeTokens,
) -> Stateful<Div> {
    let dnd_exit = controller.clone();
    drag_over_styles(
        drop_listeners(row, controller, into).on_file_drop_exit(move |_, _, app| {
            dnd_exit.update(app, |controller, cx| {
                controller.cancel(cx);
            });
        }),
        tokens,
    )
}

/// Adds drop handling, external-path capture and hover feedback to the list
/// viewport. Attach this once to the list body, not to individual rows.
pub fn drop_target_viewport(
    viewport: Stateful<Div>,
    controller: &Entity<DndController>,
    tokens: &SemanticThemeTokens,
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

    drag_over_styles(drop_listeners(viewport, controller, None), tokens)
}
