//! Right-panel Status: session `/automation` block.
//!
//! Splits pure domain rules, scheduling, and text projection (`model`),
//! async request dispatch (`requests`), panel state machine (`state`),
//! the edit dialog (`edit`, `edit_view`), and Rune presentation (`view`).

mod edit;
mod edit_view;
mod model;
mod requests;
mod state;
mod view;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(super) use edit_view::overlay as edit_overlay;
pub(crate) use state::AutomationsPanel;
pub(super) use view::view;
