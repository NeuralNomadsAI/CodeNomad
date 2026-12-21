//! Direct channel (`Fil direct`, `dev-docs/DIRECT_CHANNEL.md`): short human-facing threads
//! bound to canonical OpenCode session identities with idempotent round-trip delivery.
mod delivery;
#[cfg(test)]
mod guard_tests;
pub mod model;
mod routes;
mod store;
#[cfg(test)]
mod tests;

pub use routes::{bridge, routes};
pub use store::DirectState;
