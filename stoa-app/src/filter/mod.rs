mod actions;
mod backend;
mod controller;
mod debounce;
mod matching;
mod ordering;
mod view;

pub use actions::{BeginFilter, ClearFilter};
pub use backend::{BackendFilter, FilterBackend};
pub use controller::{FilterController, FilterEvent, FilterRequest, SelectionSnapshot};
pub use debounce::Debounce;
pub use matching::{filter_entries, matches};
pub use ordering::{filter_and_order, order_entries};
pub use view::FilterBar;
