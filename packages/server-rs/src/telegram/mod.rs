//! Native Telegram bridge on top of Direct threads (`Fil direct`, `dev-docs/TELEGRAM_BRIDGE.md`).
//! Centralizes one Bot API adapter per server, one-time pairing codes, per-chat revocable
//! principals, and bidirectional thread <-> chat/topic mirroring.
pub mod api;
mod forms;
pub mod model;
mod routes;
mod routing;
pub mod secret;
pub mod store;
mod worker;

#[cfg(test)]
mod bridge_tests;
#[cfg(test)]
mod form_tests;
#[cfg(test)]
mod secret_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod topics_tests;

pub use routes::routes;
pub use store::TelegramState;
pub use worker::run;
