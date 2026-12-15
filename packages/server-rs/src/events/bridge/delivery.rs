//! Event routing, session location lookup, worktree ownership verification and workspace delivery.
use std::{sync::Arc, time::Instant};

use serde_json::Value;
use uuid::Uuid;

use super::{
    lanes::{BytesLease, Job, JobWork, Lanes},
    routes::{CachedLocation, Routes, form_id, pty_id, shell_id},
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
        Some(dir) => CachedLocation::Directory(Arc::from(dir)),
        None => CachedLocation::ForeignWorkspace,
    };
    let read = || crate::diagnostics::suppress(crate::opencode::session_location_at(app, endpoint, session));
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

fn workspace_matches(live: &crate::Workspace, captured: &crate::Workspace) -> bool {
    live.id == captured.id
        && live.path == captured.path
        && live.location == captured.location
        && live.created_at == captured.created_at
}

fn stream_live_in_store(
    status: &str,
    store_generation: u64,
    app: &App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    app_generation: u64,
) -> bool {
    status == "connected" && store_generation == app_generation && app.native.guard_current(endpoint).is_some()
}

fn workspace_live_in_store(
    status: &str,
    store_generation: u64,
    workspaces: &[crate::Workspace],
    app: &App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    workspace: &crate::Workspace,
    app_generation: u64,
) -> bool {
    stream_live_in_store(status, store_generation, app, endpoint, app_generation)
        && workspaces.iter().any(|w| workspace_matches(w, workspace))
}

fn stream_live(app: &App, endpoint: &Arc<crate::opencode::Endpoint>, app_generation: u64) -> bool {
    let store = app.inner.lock().unwrap();
    stream_live_in_store(store.status, store.generation, app, endpoint, app_generation)
}

fn workspace_live(
    app: &App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    workspace: &crate::Workspace,
    app_generation: u64,
) -> bool {
    let store = app.inner.lock().unwrap();
    workspace_live_in_store(
        store.status,
        store.generation,
        &store.workspaces,
        app,
        endpoint,
        workspace,
        app_generation,
    )
}

async fn check_event_ownership(
    app: &Shared,
    workspace: &crate::Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
    directory: &str,
    resolved: Option<&std::path::Path>,
) -> crate::worktrees::EventOwnership {
    let started = crate::bench::fixture_route_tracing().then(Instant::now);
    let first = match resolved {
        Some(path) => crate::worktrees::event_ownership_resolved(app, workspace, endpoint, path.to_path_buf()).await,
        None => crate::worktrees::event_ownership(app, workspace, endpoint, directory).await,
    };
    if let Some(started) = started.filter(|started| started.elapsed().as_millis() >= 100) {
        crate::bench::route_trace(format_args!(
            "lane-ownership first workspace={} result={first:?} ms={}",
            workspace.id,
            started.elapsed().as_millis()
        ));
    }
    if first != crate::worktrees::EventOwnership::Unavailable
        || !app.native.current(endpoint)
        || app.workspace(&workspace.id.to_string()).is_err()
    {
        return first;
    }
    crate::worktrees::event_ownership(app, workspace, endpoint, directory).await
}

#[cfg(test)]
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
    route_with_raw(app, routes, lanes, lane_key, event, None, endpoint, received, generation, app_generation, lease)
        .await;
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn route_with_raw(
    app: &Shared,
    routes: &Arc<Routes>,
    lanes: &Arc<Lanes>,
    lane_key: String,
    event: Arc<Value>,
    raw_event: Option<Arc<str>>,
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
    if resolved.is_none()
        && let Some(session) = session
    {
        if !stream_live(app, &endpoint, app_generation) {
            return;
        }
        let started = crate::bench::fixture_route_tracing().then(Instant::now);
        let lookup = resolve_session_location(app, &endpoint, session).await;
        if !stream_live(app, &endpoint, app_generation) {
            return;
        }
        if let Some(started) = started.filter(|started| started.elapsed().as_millis() >= 100) {
            crate::bench::route_trace(format_args!(
                "lane-lookup session={session} kind={kind} ms={}",
                started.elapsed().as_millis()
            ));
        }
        match lookup {
            SessionLocationLookup::Found(loc) => {
                if kind != "session.deleted" {
                    routes.learn(generation, session, loc.clone());
                }
                if let Some(fid) = form {
                    routes.learn_form(generation, kind, fid, Some(session), loc.clone());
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
        Some(CachedLocation::Directory(dir)) => Some(dir),
        _ => None,
    };
    let session_id: Option<Arc<str>> = session.map(Arc::from);
    if kind == "session.deleted" {
        if !stream_live(app, &endpoint, app_generation) {
            return;
        }
        crate::sessions::favorites::deleted(app, &event);
        crate::sessions::cleanup::deleted(app, &event);
    }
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
        if !stream_live(app, &endpoint, app_generation) {
            return;
        }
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
    // Snapshot live stream authority and open workspaces under one lock.
    let workspaces = {
        let store = app.inner.lock().unwrap();
        if !stream_live_in_store(store.status, store.generation, app, &endpoint, app_generation) {
            return;
        }
        store.workspaces.clone()
    };
    if workspaces.is_empty() {
        return;
    }
    // Single-workspace fast path: deliver directly inline on the `Route` lane (avoiding a second
    // `tokio::spawn`, queue lock, and timeout registration per event) unless a prior `deliver:`
    // queue for this workspace and lane is still draining from a multi-workspace fan-out.
    if workspaces.len() == 1 {
        let workspace = workspaces.into_iter().next().unwrap();
        let workspace_id = workspace.id;
        match lanes.enqueue_deliver_if_active(workspace_id, &lane_key, || Job {
            received_at: received.0,
            lease: Arc::clone(&lease),
            work: JobWork::Deliver {
                workspace: workspace.clone(),
                event: Arc::clone(&event),
                raw_event: raw_event.clone(),
                endpoint: Arc::clone(&endpoint),
                received,
                directory: directory.clone(),
                resolved_directory: None,
                foreign_workspace,
                session_id: session_id.clone(),
                app_generation,
            },
        }) {
            Ok(true) => return,
            Ok(false) => {
                let _lease = lease;
                deliver_with_resolved(
                    app,
                    routes,
                    workspace,
                    event,
                    raw_event,
                    endpoint,
                    received,
                    directory,
                    None,
                    foreign_workspace,
                    session_id,
                    app_generation,
                )
                .await;
                return;
            }
            Err(()) => {
                lanes.failed.cancel();
                return;
            }
        }
    }
    // Multi-workspace fan-out onto per-(workspace, lane) delivery queues (matching TS
    // `instance-events.ts:288-311`) so a slow ownership check on one workspace never stalls
    // subsequent deltas for another, and foreign-workspace refusals stay strictly FIFO-ordered
    // behind earlier local events of the lane.
    let resolved_directory: Option<Arc<std::path::Path>> = if !foreign_workspace
        && !kind.starts_with("session.inbox.")
        && let Some(dir) = directory.as_deref()
    {
        let scope = app.scope.clone();
        let anchor = workspaces
            .iter()
            .find(|w| crate::fs_util::paths::same_unc_share(&w.path, std::path::Path::new(dir)))
            .map(|w| w.path.clone());
        let owned = dir.to_owned();
        tokio::task::spawn_blocking(move || {
            crate::worktrees::ownership::resolve_media_path_checked(&scope, anchor.as_deref(), &owned)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .map(|(path, _)| Arc::<std::path::Path>::from(path))
    } else {
        None
    };
    for workspace in workspaces {
        let deliver_key = format!("deliver:{}:{lane_key}", workspace.id);
        let deliver_job = Job {
            received_at: received.0,
            lease: Arc::clone(&lease),
            work: JobWork::Deliver {
                workspace,
                event: Arc::clone(&event),
                raw_event: raw_event.clone(),
                endpoint: Arc::clone(&endpoint),
                received,
                directory: directory.clone(),
                resolved_directory: resolved_directory.clone(),
                foreign_workspace,
                session_id: session_id.clone(),
                app_generation,
            },
        };
        if !lanes.enqueue_job(app, routes, deliver_key, deliver_job) {
            lanes.failed.cancel();
            return;
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn deliver(
    app: &Shared,
    routes: &Arc<Routes>,
    workspace: crate::Workspace,
    event: Arc<Value>,
    endpoint: Arc<crate::opencode::Endpoint>,
    received: (Instant, i64),
    directory: Option<Arc<str>>,
    foreign_workspace: bool,
    session_id: Option<Arc<str>>,
    app_generation: u64,
) {
    deliver_with_resolved(
        app,
        routes,
        workspace,
        event,
        None,
        endpoint,
        received,
        directory,
        None,
        foreign_workspace,
        session_id,
        app_generation,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn deliver_with_resolved(
    app: &Shared,
    routes: &Arc<Routes>,
    workspace: crate::Workspace,
    event: Arc<Value>,
    raw_event: Option<Arc<str>>,
    endpoint: Arc<crate::opencode::Endpoint>,
    (routed, received): (Instant, i64),
    directory: Option<Arc<str>>,
    mut resolved_directory: Option<Arc<std::path::Path>>,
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
            .map(str::to_owned)
    {
        loop {
            if !workspace_live(app, &endpoint, &workspace, app_generation) {
                break;
            }
            let rev = crate::worktrees::event_inventory_revision(app, workspace.id);
            let mut lookup_failed = false;
            let pre_resolved = resolved_directory.take();
            let mut source_checked = None;
            let source = match directory.as_deref() {
                Some(dir) if !foreign_workspace && event["location"].get("workspaceID").is_none() => {
                    let outcome = check_event_ownership(app, &workspace, &endpoint, dir, pre_resolved.as_deref()).await;
                    if dir == destination {
                        source_checked = Some(outcome);
                    }
                    match outcome {
                        crate::worktrees::EventOwnership::Owned => true,
                        crate::worktrees::EventOwnership::NotOwned => false,
                        crate::worktrees::EventOwnership::Unavailable => {
                            lookup_failed = true;
                            false
                        }
                    }
                }
                _ => false,
            };
            let dest_outcome = match source_checked {
                Some(outcome) => outcome,
                None => check_event_ownership(app, &workspace, &endpoint, &destination, None).await,
            };
            let owns_destination = match dest_outcome {
                crate::worktrees::EventOwnership::Owned => true,
                crate::worktrees::EventOwnership::NotOwned => false,
                crate::worktrees::EventOwnership::Unavailable => {
                    lookup_failed = true;
                    false
                }
            };
            if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                continue;
            }
            let send = {
                let store = app.inner.lock().unwrap();
                if !workspace_live_in_store(
                    store.status,
                    store.generation,
                    &store.workspaces,
                    app,
                    &endpoint,
                    &workspace,
                    app_generation,
                ) {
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
                    app.emit_instance_event(workspace.id, &event, raw_event.as_deref());
                    delivered = true;
                }
                send
            };
            if !send && lookup_failed && workspace_live(app, &endpoint, &workspace, app_generation) {
                routes.request_routing_resync(app, workspace.id, app_generation);
            }
            break;
        }
    } else if !foreign_workspace
        && event["location"].get("workspaceID").is_none()
        && (directory.is_some() || is_global(kind) || kind == "session.deleted")
    {
        loop {
            if !workspace_live(app, &endpoint, &workspace, app_generation) {
                break;
            }
            let rev = crate::worktrees::event_inventory_revision(app, workspace.id);
            let mut inbox_proof = None;
            let mut lookup_failed = false;
            let owned = if let Some(dir) = directory.as_deref() {
                if inbox {
                    let resolved = {
                        let scope = app.scope.clone();
                        let anchor = workspace.path.clone();
                        let dir = directory.clone().unwrap();
                        tokio::task::spawn_blocking(move || {
                            let physical = crate::fs_util::paths::canonical_for(&scope, &anchor, &*dir)?;
                            // Use `directory_identity` (stat-only on Unix) so a replaced FIFO
                            // never blocks a worker thread on open().
                            let identity = crate::fs_util::directory_identity(&physical).ok()?;
                            Some((physical, identity))
                        })
                        .await
                        .ok()
                        .flatten()
                    };
                    if let Some((physical, identity)) = resolved {
                        let mut proof =
                            crate::worktrees::ownership::capture_event_directory(app, &workspace, &endpoint, &physical)
                                .await;
                        if proof.is_none() && app.native.current(&endpoint) {
                            match check_event_ownership(app, &workspace, &endpoint, dir, None).await {
                                crate::worktrees::EventOwnership::Owned => {
                                    proof = crate::worktrees::ownership::capture_event_directory(
                                        app, &workspace, &endpoint, &physical,
                                    )
                                    .await;
                                }
                                crate::worktrees::EventOwnership::Unavailable => {
                                    lookup_failed = true;
                                }
                                crate::worktrees::EventOwnership::NotOwned => {}
                            }
                        }
                        if let Some(proof) = proof {
                            inbox_proof = Some((physical, identity, proof));
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    let pre_resolved = resolved_directory.take();
                    match check_event_ownership(app, &workspace, &endpoint, dir, pre_resolved.as_deref()).await {
                        crate::worktrees::EventOwnership::Owned => true,
                        crate::worktrees::EventOwnership::NotOwned => {
                            receipt_event
                                && crate::worktrees::ownership::owns_loaded(app, &workspace, &endpoint, dir).await
                        }
                        crate::worktrees::EventOwnership::Unavailable => {
                            lookup_failed = true;
                            receipt_event
                                && crate::worktrees::ownership::owns_loaded(app, &workspace, &endpoint, dir).await
                        }
                    }
                }
            } else {
                true
            };
            if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                continue;
            }
            if !owned {
                if !workspace_live(app, &endpoint, &workspace, app_generation) {
                    break;
                }
                if lookup_failed
                    || (directory.is_some()
                        && session_id.as_deref().is_some_and(|sid| routes.held.lock().unwrap().has(sid, workspace.id)))
                {
                    routes.request_routing_resync(app, workspace.id, app_generation);
                }
                break;
            }
            if inbox {
                if !workspace_live(app, &endpoint, &workspace, app_generation) {
                    break;
                }
                let Some((physical, identity, proof)) = inbox_proof else { break };
                let scope = app.scope.clone();
                let workspace_path = workspace.path.clone();
                let Some(dir) = directory.clone() else { break };
                let still_live = tokio::task::spawn_blocking(move || {
                    crate::fs_util::paths::canonical_for(&scope, &workspace_path, &*dir).as_ref() == Some(&physical)
                        && crate::fs_util::directory_identity(&physical).ok().as_ref() == Some(&identity)
                        && proof.live(&physical)
                })
                .await
                .unwrap_or(false);
                if crate::worktrees::event_inventory_revision(app, workspace.id) != rev {
                    continue;
                }
                if !still_live {
                    if workspace_live(app, &endpoint, &workspace, app_generation)
                        && session_id.as_deref().is_some_and(|sid| routes.held.lock().unwrap().has(sid, workspace.id))
                    {
                        routes.request_routing_resync(app, workspace.id, app_generation);
                    }
                    break;
                }
            }
            {
                let store = app.inner.lock().unwrap();
                if !workspace_live_in_store(
                    store.status,
                    store.generation,
                    &store.workspaces,
                    app,
                    &endpoint,
                    &workspace,
                    app_generation,
                ) {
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
                app.emit_instance_event(workspace.id, &event, raw_event.as_deref());
                delivered = true;
            }
            break;
        }
    } else if (foreign_workspace || event["location"].get("workspaceID").is_some())
        && let Some(sid) = session_id.as_deref()
        && workspace_live(app, &endpoint, &workspace, app_generation)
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
        if crate::sessions::receipts::observe(
            app,
            &endpoint,
            &event,
            std::slice::from_ref(&workspace),
            directory.as_deref(),
        )
        .await
        .is_err()
        {
            eprintln!("Permission receipt persistence unavailable");
        }
    }
}
