//! Native Discord bridge on top of Direct threads (`dev-docs/DISCORD_BRIDGE.md`).
//! Centralizes one Bot/Gateway adapter per server, one-time pairing codes, per-channel revocable
//! principals, and bidirectional thread <-> channel mirroring.
pub mod api;
mod forms;
mod gateway;
mod inbound;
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

pub use routes::routes;
pub use store::DiscordState;
pub use worker::run;
