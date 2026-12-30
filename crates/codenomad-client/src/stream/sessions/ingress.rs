//! Synchronous wire-ingress fencing and history/inbox boundary classification.
use super::super::{FenceWatch, SeqCst, limits::FRAME_LIMIT};
use super::session_moved_away_in;
use crate::inbox::InboxWire;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// Advance `inbox` ingress, `upstream` disconnect state, and `history_revision` synchronously on
/// frame arrival before any routing queue or side send.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::too_many_arguments)]
pub(in crate::stream) fn note_inbox_frame(
    workspace: &str,
    session: &str,
    session_directory: Option<&str>,
    inbox: &InboxWire,
    history_revision: Option<&AtomicU64>,
    upstream: Option<&AtomicBool>,
    disconnect_mark: Option<&AtomicU64>,
    fence_watch: Option<&FenceWatch>,
    data: &str,
) -> u64 {
    note_inbox_frame_routed(
        workspace,
        session,
        session_directory,
        inbox,
        history_revision,
        upstream,
        disconnect_mark,
        fence_watch,
        None,
        data,
    )
}

/// Same as `note_inbox_frame`, reusing an already-parsed `InstanceEventRoute` to skip
/// substring scans and JSON parsing for irrelevant routed events.
#[allow(clippy::too_many_arguments)]
pub(in crate::stream) fn note_inbox_frame_routed(
    workspace: &str,
    session: &str,
    session_directory: Option<&str>,
    inbox: &InboxWire,
    history_revision: Option<&AtomicU64>,
    upstream: Option<&AtomicBool>,
    disconnect_mark: Option<&AtomicU64>,
    fence_watch: Option<&FenceWatch>,
    route: Option<&super::super::hub::InstanceEventRoute<'_>>,
    data: &str,
) -> u64 {
    if data.len() > FRAME_LIMIT {
        if let Some(rev) = history_revision {
            rev.fetch_add(1, SeqCst);
            if let Some(watch) = fence_watch {
                watch.notify();
            }
        }
        return inbox.record_ingress();
    }
    if let Some(route) = route {
        if route.workspace.as_deref() != Some(workspace) {
            return 0;
        }
        let relevant = route.native_kind.as_deref().is_some_and(|kind| {
            kind == "server.connected"
                || kind == "session.moved"
                || kind.starts_with("session.inbox.")
                || is_history_mutation(kind)
        });
        if !relevant {
            return 0;
        }
    } else if data.is_empty()
        || !(data.contains("session.inbox.")
            || data.contains("instance.eventStatus")
            || data.contains("server.connected")
            || data.contains("session.moved")
            || data.contains("session.deleted")
            || data.contains("session.revert.")
            || data.contains("session.compaction.")
            || data.contains("rpc.codenomad.session-pruning.pruned")
            || data.contains("\\u"))
    {
        return 0;
    }
    serde_json::from_str::<Value>(data.trim())
        .ok()
        .map_or(0, |value| {
            note_inbox_value(
                workspace,
                session,
                session_directory,
                inbox,
                history_revision,
                upstream,
                disconnect_mark,
                fence_watch,
                &value,
            )
        })
}

fn matches_history_boundary(
    workspace: &str,
    session: &str,
    session_directory: Option<&str>,
    value: &Value,
) -> bool {
    if value["instanceId"] != workspace {
        return false;
    }
    if value["type"] == "instance.eventStatus" {
        return value["status"] != "connected";
    }
    if value["type"] != "instance.event" {
        return false;
    }
    let native = &value["event"];
    let own_session =
        native["data"]["sessionID"] == session || native["data"]["form"]["sessionID"] == session;
    own_session
        && match native["type"].as_str() {
            Some("session.moved") => session_moved_away_in(session, session_directory, native),
            kind => kind.is_some_and(is_history_mutation),
        }
}

pub(in crate::stream) fn is_history_mutation(kind: &str) -> bool {
    matches!(
        kind,
        "session.deleted"
            | "session.revert.committed"
            | "session.revert.staged"
            | "session.revert.cleared"
            | "session.inbox.cancelled"
            | "session.inbox.delivered"
            | "session.compaction.started"
            | "session.compaction.ended"
            | "session.compaction.failed"
            | "rpc.codenomad.session-pruning.pruned"
    )
}

fn matches_inbox_value(
    workspace: &str,
    session: &str,
    session_directory: Option<&str>,
    value: &Value,
) -> bool {
    if value["instanceId"] != workspace {
        return false;
    }
    let native = &value["event"];
    value["type"] == "instance.eventStatus"
        || (value["type"] == "instance.event"
            && (native["type"] == "server.connected"
                || (native["data"]["sessionID"] == session
                    && native["type"].as_str().is_some_and(|kind| {
                        kind.starts_with("session.inbox.")
                            || match kind {
                                "session.moved" => {
                                    session_moved_away_in(session, session_directory, native)
                                }
                                "session.deleted"
                                | "session.revert.staged"
                                | "session.revert.cleared"
                                | "session.revert.committed" => true,
                                _ => false,
                            }
                    }))))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::stream) fn note_inbox_value(
    workspace: &str,
    session: &str,
    session_directory: Option<&str>,
    inbox: &InboxWire,
    history_revision: Option<&AtomicU64>,
    upstream: Option<&AtomicBool>,
    disconnect_mark: Option<&AtomicU64>,
    fence_watch: Option<&FenceWatch>,
    value: &Value,
) -> u64 {
    let mark = if matches_inbox_value(workspace, session, session_directory, value) {
        inbox.record_ingress()
    } else {
        0
    };
    let mut fenced = false;
    if value["instanceId"] == workspace
        && value["type"] == "instance.eventStatus"
        && value["status"] != "connected"
    {
        if let Some(dm) = disconnect_mark {
            dm.fetch_max(mark, SeqCst);
        }
        if let Some(up) = upstream {
            up.store(false, SeqCst);
            fenced = true;
        }
    }
    if let Some(rev) = history_revision
        && matches_history_boundary(workspace, session, session_directory, value)
    {
        rev.fetch_add(1, SeqCst);
        fenced = true;
    }
    if fenced && let Some(watch) = fence_watch {
        watch.notify();
    }
    mark
}
