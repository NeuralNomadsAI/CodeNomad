//! Canonical server and connection authority checks shared by activity hint
//! ingestion, asynchronous hydration/lookups, cross-tab reconciliation and tab
//! lifecycle transitions.
use super::super::{Entry, State, Tab, Ui};
use crate::{backend::Backend, catalog::Project, settings};

pub(super) fn attested_backend(backend: &Backend) -> Option<&str> {
    (!backend.client.attestation_revoked() && !backend.client.server_identity_mismatch())
        .then(|| backend.client.server_identity())
        .flatten()
}

pub(in crate::workspace::state) fn attested_server(entry: &Entry) -> Option<&str> {
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    let server = attested_backend(entry.binding.as_ref()?)?;
    saved
        .server_id
        .as_deref()
        .is_none_or(|id| id == server)
        .then_some(server)
}

/// Whether two live tab bindings point to the same server host (same URL, valid
/// attestation state, and matching attested server identity when present).
pub(in crate::workspace::state) fn same_host_binding(left: &Backend, right: &Backend) -> bool {
    if left.base != right.base
        || left.client.attestation_revoked()
        || left.client.server_identity_mismatch()
        || right.client.attestation_revoked()
        || right.client.server_identity_mismatch()
    {
        return false;
    }
    match (
        left.client.server_identity(),
        right.client.server_identity(),
    ) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Whether two bindings represent the exact same live connection on the same
/// server authority.
pub(in crate::workspace::state) fn same_backend_authority(left: &Backend, right: &Backend) -> bool {
    same_host_binding(left, right) && left.client.same_connection(&right.client)
}

/// Whether `entry` may consume catalogue-watch activity hints and stream
/// generations emitted by `source`.
pub(super) fn entry_matches_source(entry: &Entry, source: &Backend) -> bool {
    if source.client.attestation_revoked() || source.client.server_identity_mismatch() {
        return false;
    }
    if let Some(server) = attested_backend(source) {
        return attested_server(entry) == Some(server);
    }
    entry.binding.as_ref().is_some_and(|binding| {
        binding.client.server_identity().is_none() && same_backend_authority(binding, source)
    })
}

/// Canonical currency check shared across active hydration, pending hydration,
/// parent lookup and owned-directory resolution.
pub(super) fn fetch_still_current(
    entry_project: Option<&Project>,
    entry_backend: Option<&Backend>,
    auth_blocked: bool,
    workspace_id: &str,
    captured_backend: Option<&Backend>,
    generation_matches: bool,
) -> bool {
    !auth_blocked
        && generation_matches
        && entry_project.is_some_and(|p| p.id == workspace_id)
        && match captured_backend {
            Some(captured) => {
                entry_backend.is_some_and(|current| same_backend_authority(current, captured))
            }
            None => entry_backend.is_none(),
        }
}

/// Whether re-opening `next_workspace` on `next` continues the same server and
/// workspace attachment as `previous` (so existing markers can reconcile rather
/// than reset).
pub(in crate::workspace::state) fn same_server_attachment(
    previous: Option<&Backend>,
    next: Option<&Backend>,
    previous_workspace: Option<&str>,
    next_workspace: &str,
) -> bool {
    let Some(prev) = previous else {
        return previous_workspace.is_none_or(|id| id == next_workspace);
    };
    let Some(curr) = next else {
        return false;
    };
    if !same_host_binding(prev, curr) {
        return false;
    }
    let workspace_matches = previous_workspace.is_none_or(|id| id == next_workspace);
    if attested_backend(curr).is_some() {
        workspace_matches
    } else {
        prev.client.same_connection(&curr.client) && workspace_matches
    }
}

/// Reconciles any stashed agent state on a closing tab and propagates pending
/// settlements/reads (and live requests when the workspace remains alive on the
/// server) to attested peer/parent tabs before the closing entry is removed.
pub(in crate::workspace::state) fn flush_before_close(
    s: &mut State,
    index: usize,
    share_live: bool,
) {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let Some(ui) = s.workspace.as_mut() else {
        return;
    };
    flush_before_close_in(ui, index, share_live, keep_unseen);
}

pub(super) fn flush_before_close_in(
    ui: &mut Ui,
    index: usize,
    share_live: bool,
    keep_unseen: bool,
) {
    let clock = ui.clock;
    let Some(entry) = ui.entries.get_mut(index) else {
        return;
    };
    if let Some(agent) = entry
        .cache
        .as_ref()
        .and_then(crate::workspace::cache::Cache::agent)
    {
        entry
            .idle_markers
            .reconcile_agent_pending(agent, clock, keep_unseen);
    }
    let stopped = entry.project.as_ref().is_some_and(|project| {
        entry
            .cache
            .as_ref()
            .is_some_and(|cache| cache.is_unavailable_or_stopped(&project.id))
    });
    if share_live && !stopped {
        let has_live_pending = !entry.idle_markers.global_forms.is_empty()
            || entry.idle_markers.sessions.values().any(|marker| {
                !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty()
            });
        entry.idle_markers.pending_changed |= has_live_pending;
    } else {
        entry.idle_markers.pending_changed = false;
    }
    super::poll::share_pending(&mut ui.entries, false, clock, keep_unseen);
}
