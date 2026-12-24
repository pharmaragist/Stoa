//! File list view and selection state.
//!
//! Only shell-facing types are re-exported. Row-presentation internals (such
//! as effective display mode and any prepared-row helpers) stay in the private
//! `display`/`view` modules as `pub(crate)` items: they can be shared inside
//! the list module without becoming part of the public `stoa_app::list` API.
//! Actions keep their canonical names in `crate::actions`; this Wayland-only
//! module exposes no platform-specific API.

mod display;
mod selection;
mod sort_memory;
mod view;

// Settings produce these options; the shell passes them into `FileList`.
pub(crate) use display::icon_path;
pub use display::{DisplayOptions, ViewMode};
// Per-folder sort order is owned by the shell and handed to the list.
pub use sort_memory::{SortMemory, SortPreference};
// `EntryKey` is part of `Selection`'s public focus/iterator API (used for the
// filter snapshot), so it is not merely an internal selection detail.
pub use selection::{EntryKey, Selection};
// Shell navigation/status events and the public sort-column API.
pub use view::{FileList, FileListEvent, ListColumn};
