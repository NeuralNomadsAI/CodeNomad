//! Principal-bound Web Push (VAPID RFC 8292 + `aes128gcm` RFC 8291) alerts in `server-rs`.
//! Push payloads carry only minimal alerts and opaque per-principal route tokens; threads and
//! messages are always read after authentication.
mod attention;
pub mod crypto;
mod routes;
pub mod store;
pub mod transport;

#[cfg(test)]
mod attention_tests;
#[cfg(test)]
mod tests;

pub(crate) use attention::observe;
pub use routes::{notify_direct_message, routes};
pub use store::PushState;
