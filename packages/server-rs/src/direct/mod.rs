//! Direct channel (`Fil direct`, `dev-docs/DIRECT_CHANNEL.md`): short human-facing threads
//! bound to canonical OpenCode session identities with idempotent round-trip delivery.
pub mod bridge_common;
pub(crate) mod bridge_text;
#[cfg(test)]
mod closed_window_tests;
pub(crate) mod delivery;
pub(crate) mod form_chat;
mod form_drafts;
#[cfg(test)]
pub(crate) mod form_fixture;
pub(crate) mod forms;
#[cfg(test)]
mod forms_tests;
#[cfg(test)]
mod guard_tests;
pub mod model;
mod routes;
pub mod secret;
pub mod store;
#[cfg(test)]
mod tests;
mod tool;
#[cfg(test)]
mod tool_tests;
pub(crate) mod voice;
pub(crate) mod voice_conversation;
#[cfg(test)]
mod voice_conversation_tests;
mod voice_form;
#[cfg(test)]
mod voice_tests;

pub use routes::{bridge, routes, submit_user_reply};
pub use store::DirectState;
pub use tool::{call as tool_call, definition as tool_definition};
