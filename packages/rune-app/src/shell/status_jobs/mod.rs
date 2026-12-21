//! Right-panel Status: read-only non-shell session background jobs section.
//!
//! Splits pure display projection and formatting (`model`), cancellable visible
//! read state and invalidation (`state`), and Rune presentation (`view`).

mod model;
mod state;
mod view;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) use state::JobsPanel;
pub(super) use state::poll;
pub(super) use view::view;
