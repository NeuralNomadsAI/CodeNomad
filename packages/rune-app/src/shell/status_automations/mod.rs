//! Right-panel Status: session `/automation` block.
//!
//! Splits pure domain rules, scheduling, and text projection (`model`),
//! async request dispatch (`requests`), panel state machine (`state`),
//! and Rune presentation (`view`).

mod model;
mod requests;
mod state;
mod view;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) use state::AutomationsPanel;
pub(super) use view::view;
