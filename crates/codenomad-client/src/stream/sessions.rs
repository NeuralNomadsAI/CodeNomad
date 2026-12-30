//! Native session relay, child observations and scoped lifecycle hints.
mod ingress;
mod relay;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use super::Backend;
use serde_json::Value;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) use ingress::note_inbox_frame;
pub(super) use ingress::{is_history_mutation, note_inbox_frame_routed, note_inbox_value};
pub(super) use relay::relay;

/// Returns `true` when `native` is a `session.moved` event for `session`
/// that moves the session away from `bound_directory` (or whose target
/// cannot be proven equal to `bound_directory`).
///
/// A delayed `session.moved` broadcast whose destination already matches
/// `bound_directory` (with no foreign `workspaceID`) belongs to the
/// placement that established this binding and must not revoke the live stream.
pub(crate) fn session_moved_away_in(
    session: &str,
    bound_directory: Option<&str>,
    native: &Value,
) -> bool {
    if native["type"] != "session.moved" || native["data"]["sessionID"] != session {
        return false;
    }
    let Some(bound_dir) = bound_directory else {
        return true;
    };
    let dest = &native["data"]["location"];
    if dest.get("workspaceID").is_some() {
        return true;
    }
    let Some(dest_dir) = dest["directory"].as_str() else {
        return true;
    };
    !crate::server_path::same(bound_dir, dest_dir)
}

pub(crate) fn session_moved_away(backend: &Backend, native: &Value) -> bool {
    session_moved_away_in(
        &backend.session,
        backend.session_directory.as_deref(),
        native,
    )
}
