//! Reconnect snapshots inspect only already-loaded native Locations.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Shared, Workspace,
    opencode::{Endpoint, upstream_error},
    shared::panic_guard::Lock,
    worktrees::ownership::LoadedOwnership,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum SeenProject {
    Git(String),
    NonGit,
    Unknown,
}

#[derive(Default)]
pub(crate) struct Recovery {
    wake: tokio::sync::Notify,
    generation: AtomicU64,
    pending_projects: Lock<HashSet<String>>,
    active: Lock<Option<Arc<Scan>>>,
}

#[derive(Default)]
struct Scan {
    deleted: Lock<HashSet<String>>,
    stopped: CancellationToken,
}

impl Recovery {
    pub(crate) fn schedule(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn rescan(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.pending_projects.lock().unwrap().clear();
        self.wake.notify_one();
    }

    pub(crate) fn rescan_project(&self, project: &str) {
        self.pending_projects.lock().unwrap().insert(project.to_owned());
        self.wake.notify_one();
    }

    pub(crate) fn retire(&self, session: &str) {
        let active = self.active.lock().unwrap();
        let Some(scan) = active.as_ref() else { return };
        let mut deleted = scan.deleted.lock().unwrap();
        if deleted.len() >= 4096 {
            scan.stopped.cancel();
        } else {
            deleted.insert(session.into());
        }
    }

    pub(crate) async fn run(self: Arc<Self>, app: Shared, endpoint: Arc<Endpoint>, cancel: CancellationToken) {
        let mut seen: HashMap<uuid::Uuid, SeenProject> = HashMap::new();
        let mut applied_generation = self.generation.load(Ordering::Acquire);
        loop {
            let current_generation = self.generation.load(Ordering::Acquire);
            let has_pending = !self.pending_projects.lock().unwrap().is_empty();
            if current_generation == applied_generation && !has_pending {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = self.wake.notified() => {}
                }
            }
            let scan_generation = self.generation.load(Ordering::Acquire);
            if scan_generation != applied_generation {
                seen.clear();
                self.pending_projects.lock().unwrap().clear();
                applied_generation = scan_generation;
            } else {
                let drained: HashSet<String> = std::mem::take(&mut *self.pending_projects.lock().unwrap());
                if !drained.is_empty() {
                    seen.retain(|_, proj| match proj {
                        SeenProject::Git(p) => !drained.contains(p.as_str()),
                        SeenProject::NonGit => true,
                        SeenProject::Unknown => false,
                    });
                }
            }
            let mut workspaces = app.inner.lock().unwrap().workspaces.clone();
            seen.retain(|id, _| workspaces.iter().any(|w| w.id == *id));
            workspaces.retain(|w| !seen.contains_key(&w.id));
            if !workspaces.is_empty() {
                let scan = Arc::new(Scan::default());
                *self.active.lock().unwrap() = Some(scan.clone());
                let mut completed: HashMap<uuid::Uuid, SeenProject> = HashMap::new();
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    _ = scan.stopped.cancelled() => Some(()),
                    _ = scan.snapshot(&app, &endpoint, workspaces, &mut completed) => Some(())
                };
                scan.stopped.cancel();
                *self.active.lock().unwrap() = None;
                if result.is_none() {
                    return;
                }
                if self.generation.load(Ordering::Acquire) == scan_generation {
                    let pending = self.pending_projects.lock().unwrap();
                    for (id, proj) in completed {
                        let invalidated_during_scan = match &proj {
                            SeenProject::Git(p) => pending.contains(p),
                            SeenProject::NonGit => false,
                            SeenProject::Unknown => !pending.is_empty(),
                        };
                        if !invalidated_during_scan {
                            seen.insert(id, proj);
                        }
                    }
                }
            }
        }
    }
}

async fn get(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    path: &str,
    directory: Option<&str>,
    max: usize,
) -> Result<Value, Error> {
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    let url = endpoint.url.join(path).map_err(|_| upstream_error())?;
    let mut request = app.native.client_for(endpoint).get(url).basic_auth("opencode", Some(&endpoint.password));
    if let Some(directory) = directory {
        request = request.query(&[("location[directory]", directory)]);
    }
    let response = request
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| upstream_error())?;
    let body = crate::opencode::read_json(response, max).await.map_err(|_| upstream_error())?;
    app.native.current(endpoint).then_some(body).ok_or_else(|| upstream_error())
}

impl Scan {
    async fn snapshot(
        self: &Arc<Self>,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        workspaces: Vec<Workspace>,
        seen: &mut HashMap<uuid::Uuid, SeenProject>,
    ) {
        let source = self.source(app, endpoint).await;
        let Ok((scope, locations)) = source else {
            eprintln!("Permission receipt recovery incomplete");
            return;
        };
        let mut projects = stream::iter(workspaces)
            .map(|workspace| {
                let scope = &scope;
                let locations = &locations;
                async move {
                    let id = workspace.id;
                    let (mut covered, mut seen_proj) =
                        self.project(app, endpoint, workspace.clone(), scope, locations).await;
                    if !covered && current(app, endpoint, &workspace) {
                        // Retry only this project; no completed peer waits for it.
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        (covered, seen_proj) = self.project(app, endpoint, workspace, scope, locations).await;
                    }
                    (id, covered, seen_proj)
                }
            })
            .buffer_unordered(4);
        while let Some((id, covered, seen_proj)) = projects.next().await {
            if covered {
                seen.insert(id, seen_proj);
                if crate::bench::fixture_route_tracing() {
                    crate::bench::route_trace(format_args!("permission receipt recovery complete {id}"));
                }
            } else {
                eprintln!("Permission receipt recovery incomplete");
            }
        }
    }

    async fn source(&self, app: &Shared, endpoint: &Arc<Endpoint>) -> Result<(String, Vec<String>), Error> {
        if !app.native.current(endpoint) {
            return Err(upstream_error());
        }
        let scope = super::scope(app, endpoint, &super::ProofReadBudget::new()).await?;
        let locations = get(app, endpoint, "/api/debug/location", None, 256 * 1024).await?;
        let mut distinct = HashSet::new();
        let locations = locations
            .as_array()
            .ok_or_else(|| upstream_error())?
            .iter()
            .filter_map(directory)
            .filter(|d| distinct.insert(*d))
            .map(str::to_owned)
            .collect();
        Ok((scope, locations))
    }

    async fn project(
        self: &Arc<Self>,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        workspace: Workspace,
        scope: &str,
        locations: &[String],
    ) -> (bool, SeenProject) {
        let inventory = tokio::time::timeout(Duration::from_secs(6), LoadedOwnership::load(app, &workspace, endpoint))
            .await
            .unwrap_or_else(|_| LoadedOwnership::opened_only(app));
        let seen_proj = if let Some(project) = inventory.project() {
            SeenProject::Git(project.to_owned())
        } else if inventory.is_non_git() {
            SeenProject::NonGit
        } else {
            SeenProject::Unknown
        };
        let mut complete = inventory.complete();
        let inventory = Arc::new(inventory);
        let valid = || current(app, endpoint, &workspace) && inventory.valid(app);
        for directory in locations.iter().map(String::as_str) {
            if !valid() {
                return (false, seen_proj);
            }
            if !inventory.owns(app, &workspace, directory) {
                continue;
            }
            if !valid() {
                return (false, seen_proj);
            }
            let Ok(body) = get(app, endpoint, "/api/permission/request", Some(directory), 2 * 1024 * 1024).await else {
                complete = false;
                continue;
            };
            let Some(rows) = body["data"].as_array().filter(|_| self::directory(&body["location"]) == Some(directory))
            else {
                complete = false;
                continue;
            };
            for row in rows {
                // One stalled capture must not starve later permissions in the same queue.
                let limit = tokio::time::Instant::now() + Duration::from_secs(20);
                let Some(request) = super::snapshot(row) else { continue };
                if !valid() {
                    return (false, seen_proj);
                }
                let session = match crate::opencode::session_record_at(app, endpoint, &request.session_id).await {
                    Ok(session) => session,
                    Err((axum::http::StatusCode::NOT_FOUND, _)) => continue,
                    Err(_) => {
                        complete = false;
                        continue;
                    }
                };
                let Some(location) = self::directory(&session["location"]) else { continue };
                if !inventory.owns(app, &workspace, location) {
                    continue;
                }
                let (owner, connection, captured) = (app.clone(), endpoint.clone(), workspace.clone());
                let (scan, session, proof) = (self.clone(), request.session_id.clone(), inventory.clone());
                let capture = super::capture(
                    app,
                    scope,
                    request,
                    {
                        let (session, location) = (session.clone(), location.to_owned());
                        move || {
                            tokio::time::Instant::now() < limit
                                && !scan.stopped.is_cancelled()
                                && !scan.deleted.lock().unwrap().contains(&session)
                                && current(&owner, &connection, &captured)
                                && proof.owns(&owner, &captured, &location)
                                && proof.valid(&owner)
                        }
                    },
                    {
                        let (app, endpoint, location) = (app.clone(), endpoint.clone(), location.to_owned());
                        let (workspace, inventory) = (workspace.clone(), inventory.clone());
                        move |previous, message, _enriched| {
                            super::invalidate_fallbacks(&app, &endpoint, &session, message.as_deref(), previous);
                            publish_recovered(
                                &app,
                                &endpoint,
                                &location,
                                &session,
                                message.as_deref(),
                                &workspace,
                                &inventory,
                            )
                        }
                    },
                );
                if !matches!(tokio::time::timeout_at(limit, capture).await, Ok(Ok(()))) {
                    complete = false;
                }
            }
        }
        (complete && valid(), seen_proj)
    }
}

fn publish_recovered(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    location: &str,
    session: &str,
    source: Option<&str>,
    workspace: &Workspace,
    inventory: &LoadedOwnership,
) {
    let open = app.inner.lock().unwrap().workspaces.clone();
    for w in open {
        let cached;
        let proof = if w.id == workspace.id {
            inventory
        } else {
            cached = LoadedOwnership::cached(app, &w, endpoint);
            &cached
        };
        if !current(app, endpoint, &w) || !proof.owns(app, &w, location) || !proof.valid(app) {
            continue;
        }
        let mut event = json!({"type":"permission.receiptsChanged","instanceId":w.id,"sessionId":session});
        app.emit(event.clone());
        if let Some(message) = source {
            event["messageId"] = json!(message);
            app.emit(event);
        }
    }
}

fn directory(location: &Value) -> Option<&str> {
    if location.get("workspaceID").is_some() {
        return None;
    }
    location["directory"].as_str().filter(|d| crate::fs_util::paths::workspace_absolute(d))
}

fn current(app: &Shared, endpoint: &Arc<Endpoint>, workspace: &Workspace) -> bool {
    app.native.current(endpoint) && app.workspace_current(workspace)
}
