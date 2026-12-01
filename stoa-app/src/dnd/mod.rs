//! Internal and platform drag and drop (Wayland).
//!
//! The host owns one `DndController` entity. Rows are drag sources carrying
//! exact paths and listing-known directory flags; GPUI promotes those drags to
//! native file drags when they leave the window and restores them in the
//! source window. Other windows and apps arrive as `ExternalPaths` drops. A
//! drop only emits [`DndEvent::Drop`]; the host converts that request into
//! existing `Operation::Copy` / `Operation::Move` work on the backend.

mod model;
mod view;

pub use model::{
    DndController, DndEvent, DndHoverTarget, DndItem, DndOperation, DndPayload,
    operation_for_modifiers,
};
pub use view::{draggable_row, drop_target_row, drop_target_viewport};
