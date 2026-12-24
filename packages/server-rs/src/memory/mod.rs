//! Agent memory (`dev-docs/AGENT_MEMORY.md` of the reference): local Markdown entries in a
//! private Git repository under the backend's data folder, the `server.memoryEnabled`
//! preference, the Preferences routes, the native `codenomad_memory` bridge modes and
//! the `codenomad.memory` session instruction entry.

mod git;
pub(crate) mod identity;
mod lock;
mod model;
mod routes;
mod rules;
mod service;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod tool;
mod yaml;

pub(crate) use lock::{confirmed_absent, started_after};
pub(crate) use routes::{KEY as INSTRUCTION_KEY, capability, prepare_with_enabled};
pub use routes::{bridge, lease_requested};
pub(crate) use service::{enabled, session_target};
pub(crate) use tool::{call as tool_call, definition as tool_definition};

pub fn routes() -> axum::Router<crate::Shared> {
    use axum::routing::{get, post};
    let unavailable = || async { crate::unavailable() };
    axum::Router::new()
        .route("/api/memory", post(routes::operation).fallback(unavailable))
        .route("/api/memory/settings", get(routes::settings).put(routes::settings).fallback(unavailable))
}
