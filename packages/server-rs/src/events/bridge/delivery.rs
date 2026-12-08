//! Event routing, session location lookup, worktree ownership verification and workspace delivery.
use std::{sync::Arc, time::Instant};

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    lanes::{BytesLease, Job, JobWork, Lanes},
    ownership::Placement,
    routes::{CachedLocation, Routes, form_id, native_location, pty_id, shell_id},
};
use crate::{App, Shared};

/// Native events without a location that every workspace receives.
pub(super) fn is_global(kind: &str) -> bool {
    matches!(
        kind,
        "agent.updated"
            | "command.updated"
            | "config.updated"
            | "credential.switched"
            | "credential.updated"
            | "integration.updated"
            | "installation.update-available"
            | "installation.updated"
            | "mcp.resources.changed"
            | "mcp.status.changed"
            | "models-dev.refreshed"
            | "model.updated"
            | "plugin.updated"
            | "provider.updated"
            | "reference.updated"
            | "server.connected"
            | "skill.updated"
            | "websearch.updated"
            | "worktree.updated"
    )
}

enum SessionLocationLookup {
    Found(CachedLocation),
    Missing,
    Unresolved,
}

/// A failed read is retried once and otherwise left unresolved for the event: a miss, never a
/// fault to report.
async fn resolve_session_location(
    app: &App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    session: &str,
) -> SessionLocationLookup {
    let to_loc = |found: Option<String>| match found {
        Some(dir) => CachedLocation::Directory(dir),
        None => CachedLocation::ForeignWorkspace,
    };
    let read =
        || crate::automation::diagnostics::suppress(crate::opencode::session_location_at(app, endpoint, session));
    match read().await {
        Ok(found) => SessionLocationLookup::Found(to_loc(found)),
        Err((axum::http::StatusCode::NOT_FOUND, _)) => SessionLocationLookup::Missing,
        Err(_) => {
            if !app.native.current(endpoint) {
                return SessionLocationLookup::Missing;
            }
            match read().await {
                Ok(found) => SessionLocationLookup::Found(to_loc(found)),
                Err((axum::http::StatusCode::NOT_FOUND, _)) => SessionLocationLookup::Missing,
                Err(_) => SessionLocationLookup::Unresolved,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn route(
    app: &Shared,
    routes: &Arc<Routes>,
    lanes: &Arc<Lanes>,
    lane_key: String,
    event: Arc<Value>,
    endpoint: Arc<crate::opencode::Endpoint>,
    received: (Instant, i64),
    generation: u64,
    app_generation: u64,
    lease: Arc<BytesLease>,
) {
    let kind = event["type"].as_str().unwrap_or_default();
    let session = event["data"]["sessionID"]
        .as_str()
        .or_else(|| (kind == "form.created").then(|| event["data"]["form"]["sessionID"].as_str()).flatten())
        .filter(|s| *s != "global" && crate::opencode::valid_id(s));
    let form = form_id(kind, &event["data"]);
    let mut resolved = routes.location(generation, kind, session, &event);
    let mut unresolved_session = false;
    let destination = (kind == "session.moved").then(|| native_location(&event["data"]["location"])).flatten();
    if resolved.is_none() && destination == Some(CachedLocation::ForeignWorkspace) {
        resolved = destination.clone();
    }
    if resolved.is_none()
        && destination.is_none()
        && let Some(session) = session
    {
        match resolve_session_location(app, &endpoint, session).await {
            SessionLocationLookup::Found(loc) => {
                if kind != "session.deleted" && !kind.starts_with("form.") {
                    routes.learn(generation, session, loc.clone());
                }
                if let Some(fid) = form {
                    routes.learn_form(generation, kind, fid, session, loc.clone());
                }
                resolved = Some(loc);
            }
            SessionLocationLookup::Missing => {}
            SessionLocationLookup::Unresolved => {
                unresolved_session = true;
            }
        }
    }
    let foreign_workspace = matches!(resolved, Some(CachedLocation::ForeignWorkspace));
    let directory: Option<Arc<str>> = match resolved {
        Some(CachedLocation::Directory(dir)) => Some(Arc::from(dir)),
        _ => None,
    };
    let session_id: Option<Arc<str>> = session.map(Arc::from);
    crate::sessions::favorites::deleted(app, &event);
    crate::sessions::cleanup::deleted(app, &event);
    let is_moved = kind == "session.moved"
        && session_id.is_some()
        && event["data"]["location"]["directory"]
            .as_str()
            .filter(|_| event["data"]["location"].get("workspaceID").is_none())
            .is_some();
    let eligible = is_moved
        || (!foreign_workspace
            && event["location"].get("workspaceID").is_none()
            && (directory.is_some() || is_global(kind) || kind == "session.deleted"));
    let foreign_held_resync =
        !eligible && session_id.is_some() && (foreign_workspace || event["location"].get("workspaceID").is_some());
    if !eligible && !foreign_held_resync {
        if unresolved_session
            && let Some(sid) = session_id.as_deref()
            && app.native.current(&endpoint)
        {
            routes.request_session_resync(app, sid, app_generation);
        } else if session_id.is_none()
            && !foreign_workspace
            && event["location"].get("workspaceID").is_none()
            && (pty_id(kind, &event["data"]).is_some() || shell_id(kind, &event["data"]).is_some() || form.is_some())
            && app.native.current(&endpoint)
        {
            let open: Vec<Uuid> = app.inner.lock().unwrap().workspaces.iter().map(|w| w.id).collect();
            for wid in open {
                routes.request_routing_resync(app, wid, app_generation);
            }
        }
        return;
    }
    // Fan out onto per-(workspace, lane) delivery queues (matching TS `instance-events.ts:288-311`)
    // so a slow ownership check on one workspace never stalls subsequent deltas for another, and
    // foreign-workspace refusals stay strictly FIFO-ordered behind earlier local events of the lane.
    let workspaces = app.inner.lock().unwrap().workspaces.clone();
    for workspace in workspaces {
        let deliver_key = format!("deliver:{}:{lane_key}", workspace.id);
        let deliver_job = Job {
            received_at: received.0,
            lease: Arc::clone(&lease),
            work: JobWork::Deliver {
                workspace,
                event: Arc::clone(&event),
                endpoint: Arc::clone(&endpoint),
                received,
                directory: directory.clone(),
                foreign_workspace,
                session_id: session_id.clone(),
                app_generation,
            },
        };
        lanes.enqueue_job(app, routes, deliver_key, deliver_job);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn deliver(
    app: &Shared,
    routes: &Arc<Routes>,
    workspace: crate::Workspace,
    event: Arc<Value>,
    endpoint: Arc<crate::opencode::Endpoint>,
    (routed, received): (Instant, i64),
    directory: Option<Arc<str>>,
    foreign_workspace: bool,
    session_id: Option<Arc<str>>,
    app_generation: u64,
) {
    let kind = event["type"].as_str().unwrap_or_default();
    let inbox = kind.starts_with("session.inbox.");
    let receipt_event = matches!(kind, "permission.asked" | "permission.replied" | "session.deleted");
    let mut delivered = false;
    // Match TS `instance-events.ts:288-336`: resolve ownership for this workspace, retrying
    // whenever `worktree.updated` bumps `inventory_revision` while the route stays current
    // (bounded by the lane's `ROUTING_TIMEOUT`), and pulse a workspace resync when ownership
    // cannot be verified instead of dropping events silently.
    if kind == "session.moved"
        && let Some(sid) = session_id.as_deref()
        && let Some(destination) = event["data"]["location"]["directory"]
            .as_str()
            .filter(|_| event["data"]["location"].get("workspaceID").is_none())
            .map(Arc::from)
    {
        loop {
            if !app.native.current(&endpoint) || app.workspace(&workspace.id.to_string()).is_err() {
                break;
            }
            let rev = crate::worktrees::event_inventory_revision(app, workspace.id);
            let mut lookup_failed = false;
            let source = match directory.clone() {
                Some(dir) if !foreign_workspace && event["location"].get("workspaceID").is_none() => {
                    match routes.placements.get(app, &workspace, &endpoint, dir, false, app_generation, rev).await {
                        Some(Placement::Owned) => true,
                        Some(Placement::Unavailable) | None => {
                            lookup_failed = true;
                            false
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            let owns_destination = match routes
                .placements
                .get(app, &workspace, &endpoint, Arc::clone(&destination), false, app_generation, rev)
                .await
            {
                Some(Placement::Owned) => true,
                Some(Placement::Unavailable) | None => {
                    lookup_failed = true;
                    false
                }
                _ => false,
            };
            if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                continue;
            }
            if !app.native.current(&endpoint) || app.workspace(&workspace.id.to_string()).is_err() {
                break;
            }
            {
                let store = app.inner.lock().unwrap();
                if store.status != "connected"
                    || store.generation != app_generation
                    || !store.workspaces.iter().any(|w| w.id == workspace.id)
                {
                    break;
                }
                let send = {
                    let mut held = routes.held.lock().unwrap();
                    if owns_destination {
                        held.remember(sid, workspace.id);
                    }
                    if held.has(sid, workspace.id) || source || owns_destination {
                        if !owns_destination {
                            held.forget(sid, workspace.id);
                        }
                        true
                    } else {
                        false
                    }
                };
                if send {
                    let envelope = json!({"type":"instance.event","instanceId":workspace.id,"event":&*event});
                    app.emit(envelope);
                    delivered = true;
                }
            }
            if lookup_failed {
                routes.request_routing_resync(app, workspace.id, app_generation);
            }
            break;
        }
    } else if !foreign_workspace
        && event["location"].get("workspaceID").is_none()
        && (directory.is_some() || is_global(kind) || kind == "session.deleted")
    {
        loop {
            if !app.native.current(&endpoint) || app.workspace(&workspace.id.to_string()).is_err() {
                break;
            }
            let rev = crate::worktrees::event_inventory_revision(app, workspace.id);
            let mut inbox_proof = None;
            let mut lookup_failed = false;
            let owned = if let Some(dir) = directory.clone() {
                match routes.placements.get(app, &workspace, &endpoint, dir.clone(), inbox, app_generation, rev).await {
                    Some(Placement::Owned) => true,
                    Some(Placement::Inbox(proof)) => {
                        inbox_proof = Some((proof, dir));
                        true
                    }
                    Some(placement) => {
                        lookup_failed = matches!(placement, Placement::Unavailable);
                        if receipt_event {
                            match routes.placements.owns_loaded(app, &workspace, &endpoint, &dir).await {
                                Some(owned) => owned,
                                None => {
                                    lookup_failed = true;
                                    false
                                }
                            }
                        } else {
                            false
                        }
                    }
                    None => {
                        lookup_failed = true;
                        false
                    }
                }
            } else {
                true
            };
            if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                continue;
            }
            if !app.native.current(&endpoint) || app.workspace(&workspace.id.to_string()).is_err() {
                break;
            }
            if !owned {
                if lookup_failed
                    || (directory.is_some()
                        && session_id.as_deref().is_some_and(|sid| routes.held.lock().unwrap().has(sid, workspace.id)))
                {
                    routes.request_routing_resync(app, workspace.id, app_generation);
                }
                break;
            }
            if inbox {
                let Some((proof, dir)) = inbox_proof else { break };
                let still_live = proof.live(&routes.placements, app, dir).await;
                if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                    continue;
                }
                if !still_live
                    || !crate::sessions::permission_mode::workspace_current(app, &workspace)
                    || !app.native.current(&endpoint)
                {
                    if !still_live
                        && crate::sessions::permission_mode::workspace_current(app, &workspace)
                        && app.native.current(&endpoint)
                    {
                        routes.request_routing_resync(app, workspace.id, app_generation);
                    }
                    break;
                }
            } else if !app.native.current(&endpoint) || app.workspace(&workspace.id.to_string()).is_err() {
                break;
            }
            {
                let store = app.inner.lock().unwrap();
                if store.status != "connected"
                    || store.generation != app_generation
                    || !store.workspaces.iter().any(|w| w.id == workspace.id)
                {
                    break;
                }
                if let Some(sid) = session_id.as_deref() {
                    let mut held = routes.held.lock().unwrap();
                    if kind == "session.deleted" || kind == "session.moved" {
                        held.forget(sid, workspace.id);
                    } else {
                        held.remember(sid, workspace.id);
                    }
                }
                let envelope = json!({"type":"instance.event","instanceId":workspace.id,"event":&*event});
                app.emit(envelope);
                delivered = true;
            }
            break;
        }
    } else if (foreign_workspace || event["location"].get("workspaceID").is_some())
        && let Some(sid) = session_id.as_deref()
        && app.native.current(&endpoint)
        && app.workspace(&workspace.id.to_string()).is_ok()
    {
        if routes.held.lock().unwrap().has(sid, workspace.id) {
            routes.request_routing_resync(app, workspace.id, app_generation);
        }
    }
    if delivered {
        app.provider_usage.accounts.observe_event(app, &endpoint, &event);
        let sid = session_id.as_deref().or(event["data"]["session"]["id"].as_str()).or(event["data"]["id"].as_str());
        let (took, sid) = (routed.elapsed().as_millis(), sid.unwrap_or("-"));
        crate::bench::route_trace(format_args!("event {kind} {took}ms to 1 at {received} sid {sid}"));
        if crate::sessions::receipts::observe(app, &endpoint, &event, std::slice::from_ref(&workspace)).await.is_err() {
            eprintln!("Permission receipt persistence unavailable");
        }
    }
}
