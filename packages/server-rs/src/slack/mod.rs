//! Native Slack bridge on top of Direct threads (`Fil direct`, `dev-docs/SLACK_BRIDGE.md`).
//! Uses outbound Socket Mode WebSockets (no public webhook), dual OS-protected credentials,
//! one-time pairing codes, per-DM revocable principals, and Slack thread separation per agent.
pub mod api;
pub mod model;
mod routes;
mod routing;
pub mod secret;
mod socket;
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
pub use store::SlackState;
pub use worker::run;
