//! Plugin-to-panel data snapshots (`plugin.data`) and declared panel-to-plugin actions (`plugin.actions`).
//!
//! Snapshots are held in memory in a bounded per-plugin store and updated either by an OpenCode V2
//! plugin emitting `rpc.<pluginId>.panel_data` / `rpc.<pluginId>.panel_changed` events or by an
//! authenticated `PUT /api/panel-scripts/{id}/data` request. Writes broadcast a compact
//! `storage.stateChanged` (`owner: "panelPluginData"`) invalidation so mounted desktop and web
//! panels re-read their latest snapshot.

mod call;
mod ingest;
mod store;

#[cfg(test)]
mod tests;

pub(super) use call::{MAX_ACTION_REQUEST_BYTES, call, get_global};
pub(crate) use ingest::ingest_rpc_event;
pub(super) use ingest::put_data;
pub use store::PluginDataStore;

/// Validates an OpenCode plugin identifier (third-party or `neuralnomads.*`).
pub(crate) fn valid_plugin_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=80).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && !raw.contains("..")
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'-' | b'_' | b'.'))
}

fn valid_action_name(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-' | b':'))
}

fn valid_session_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=128).contains(&bytes.len()) && bytes.iter().all(|b| b.is_ascii_graphic())
}
