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

pub(crate) use actions::badged_bar_action;
pub use actions::{BarAction, overflow_trigger};
pub use item::{ProjectTab, Status, TabContext, TabKind, project_tab_menu, tab};
pub use strip::{StripInteraction, strip, strip_interactive};
