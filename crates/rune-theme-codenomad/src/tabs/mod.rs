//! Project occurrence tabs; interaction comes from rune-kit, visuals from CodeNomad tokens.
mod actions;
pub(crate) mod interaction;
mod item;
#[cfg(test)]
mod reorder_tests;
pub mod scroll;
mod strip;
#[cfg(test)]
mod tests;

pub use actions::{BarAction, overflow_trigger};
pub(crate) use actions::{bar_action_button, bar_action_button_compact};
pub use item::{ProjectTab, Status, TabContext, TabKind, project_tab_menu, tab};
pub use strip::{StripInteraction, strip, strip_interactive};
