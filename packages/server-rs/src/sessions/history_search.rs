//! Fixed brokers for the bundled plugin's chronological and ranked history reads.
mod chronological;
pub(super) mod cursor;
mod ranked;
mod tool;
pub(crate) use tool::{call as tool_call, definition as tool_definition};

use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{sync::Mutex, time::Instant};

use super::{contracts, history};
use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::Endpoint,
    worktrees::{
        self,
        ownership::{DirectoryProof, HistoryInventory},
    },
};

pub(super) async fn handle(
    app: Shared,
    principal: Principal,
    id: String,
    action: &str,
    req: Request,
) -> Result<Response, Error> {
    let ranked = action == "ranked";
    let delta = if ranked { 65_536 } else { 16_384 };
    let invalid =
        || error(Status::BAD_REQUEST, if ranked { "Invalid ranked history query" } else { "Invalid history query" });
    let (parts, body) = req.into_parts();
    if let Some(kind) = parts.headers.get(header::CONTENT_TYPE) {
        let essence = kind.to_str().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if !matches!(essence.as_str(), "application/json" | "text/plain") {
            return Err(crate::shared::fastify::error(
                Status::UNSUPPORTED_MEDIA_TYPE,
                "FST_ERR_CTP_INVALID_MEDIA_TYPE",
                "Unsupported Media Type",
            ));
        }
    }
    let bytes = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
        res = tokio::time::timeout(Duration::from_secs(15), to_bytes(body, delta)) => match res {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return Err(crate::shared::fastify::error(
                Status::PAYLOAD_TOO_LARGE,
                "FST_ERR_CTP_BODY_TOO_LARGE",
                "Request body is too large",
            )),
            Err(_) => return Err(error(Status::REQUEST_TIMEOUT, "Request body timed out")),
        },
    };
    let mut input: Value = match crate::shared::fastify::body(&parts.headers, &bytes)? {
        Some(crate::shared::fastify::Body::Json(value)) => value,
        Some(crate::shared::fastify::Body::Text(_)) | None => return Err(invalid()),
    };
    if ranked {
        for key in ["version", "limit"] {
            if let Some(value) = input.get_mut(key)
                && value.is_f64()
                && let Some(number) = value.as_f64().filter(|n| (0. ..=40.).contains(n) && n.fract() == 0.)
            {
                *value = json!(number as u64);
            }
        }
    }
    if !contracts::valid(contracts::get(action, false), &input) {
        return Err(invalid());
    }
    let Some(options) = input.as_object_mut() else { return Err(invalid()) };
    let token =
        options.remove("cursor").and_then(|cursor| cursor.as_str().filter(|s| !s.is_empty()).map(str::to_owned));
    options.entry("includeTechnical").or_insert(json!(!ranked));
    if ranked {
        if !ranked::valid_dates(options.get("since"), options.get("until")) {
            return Err(invalid());
        }
        options.entry("limit").or_insert(json!(10));
    } else {
        options.entry("query").or_insert(json!(""));
        options.entry("purpose").or_insert(json!("search"));
        if input["purpose"] == "prune" && input.get("sessionID").is_none() {
            return Err(invalid());
        }
    }
    let workspace = app.workspace(&id).map_err(|_| error(Status::NOT_FOUND, "Workspace not found"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let root = display(&workspace.path);
    let run = async {
        let Ok(endpoint) = app.native.acquire(deadline).await else { return Ok(blocked()) };
        let _ = tokio::time::timeout_at(deadline, crate::bundled_plugins::lifecycle::prepare(&app, &endpoint)).await;
        let endpoint_retire = endpoint.clone();
        let scope = Scope { app: &app, workspace, endpoint, root, deadline, inventory: Mutex::new(None) };
        let work = async {
            if ranked {
                ranked::run(&scope, input, token.as_deref()).await
            } else {
                chronological::query(&scope, input, token.as_deref()).await
            }
        };
        let result = tokio::select! {
            biased;
            _ = app.native.wait_retired(&endpoint_retire) => Ok(blocked()),
            result = work => result,
        };
        principal.live()?;
        result
    };
    tokio::select! {
        _ = principal.0.cancelled() => Err(crate::auth::unauthorized()),
        result = tokio::time::timeout_at(deadline, run) => result.unwrap_or_else(|_| Ok(blocked())),
    }
}

fn blocked() -> Response {
    Json(json!({"status":"blocked","reason":"unavailable"})).into_response()
}
fn location_denied() -> Error {
    error(Status::FORBIDDEN, "History location does not belong to workspace")
}
fn display(path: &Path) -> Arc<AtomicBool> {
    worktrees::fence::capture_display(&worktrees::fence::identity(path))
}

struct Scope<'a> {
    app: &'a Shared,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    root: Arc<AtomicBool>,
    deadline: Instant,
    inventory: Mutex<Option<(u64, Arc<HistoryInventory>)>>,
}
struct Owned {
    directory: String,
    path: PathBuf,
    anchor: PathBuf,
    identity: String,
    proof: DirectoryProof,
    fences: Vec<Arc<AtomicBool>>,
    inventory_rev: u64,
}
impl Owned {
    async fn current_local(&self, scope: &Scope<'_>) -> bool {
        if self.fences.iter().any(|f| !f.load(Relaxed)) || !scope.current() {
            return false;
        }
        let app_scope = scope.app.scope.clone();
        let workspace_path = scope.workspace.path.clone();
        let directory = self.directory.clone();
        let expected_path = self.path.clone();
        let expected_anchor = self.anchor.clone();
        let expected_id = self.identity.clone();
        let proof = self.proof.clone();
        let ok = tokio::task::spawn_blocking(move || {
            worktrees::ownership::resolve_media_path(&app_scope, Some(&workspace_path), &directory)
                .is_some_and(|(path, anchor)| path == expected_path && anchor == expected_anchor)
                && crate::fs_util::directory_identity(&expected_anchor).ok().as_deref() == Some(expected_id.as_str())
                && proof.history_live(&workspace_path, &expected_path)
        })
        .await
        .unwrap_or(false);
        ok && self.fences.iter().all(|f| f.load(Relaxed)) && scope.current()
    }
}
impl Scope<'_> {
    fn current(&self) -> bool {
        self.root.load(Relaxed)
            && self.app.native.current(&self.endpoint)
            && self.app.workspace_current(&self.workspace)
    }
    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
    async fn owned_current(&self, owned: &Owned) -> bool {
        if !owned.current_local(self).await {
            return false;
        }
        if worktrees::inventory_revision(self.app) == owned.inventory_rev {
            return true;
        }
        self.own(&owned.directory).await.is_some()
    }
    async fn own(&self, directory: &str) -> Option<Owned> {
        loop {
            if self.remaining().is_zero() || !self.current() {
                return None;
            }
            let app_scope = self.app.scope.clone();
            let workspace_path = self.workspace.path.clone();
            let dir_owned = directory.to_owned();
            let (path, anchor, identity) = tokio::task::spawn_blocking(move || {
                let (path, anchor) =
                    worktrees::ownership::resolve_media_path(&app_scope, Some(&workspace_path), &dir_owned)?;
                let identity = crate::fs_util::directory_identity(&anchor).ok()?;
                Some((path, anchor, identity))
            })
            .await
            .ok()??;
            // Watch both submitted raw path and resolved anchor (TS `worktree-display-identity.ts:9-17`).
            let raw_path = Path::new(directory);
            let mut fences = vec![display(raw_path)];
            if anchor != raw_path {
                fences.push(display(&anchor));
            }
            // Exact opened root directory is authorized directly without requiring full worktree
            // enumeration (TS `manager.ts:388-399`, `session-history.ts:45-52`), so a transient
            // `worktree.list` failure never reports `403` for the root workspace.
            if path == self.workspace.path {
                let inventory_rev = worktrees::inventory_revision(self.app);
                let owned = Owned {
                    directory: directory.into(),
                    path,
                    anchor,
                    identity,
                    proof: DirectoryProof::root_direct(),
                    fences,
                    inventory_rev,
                };
                return owned.current_local(self).await.then_some(owned);
            }
            let (inventory_rev, inventory) = self.inventory().await?;
            let ws_path = self.workspace.path.clone();
            let path_for_prove = path.clone();
            let proof = tokio::task::spawn_blocking(move || inventory.prove(&ws_path, &path_for_prove)).await.ok()?;
            let Some(proof) = proof else {
                if worktrees::inventory_revision(self.app) != inventory_rev {
                    continue;
                }
                return None;
            };
            let owned = Owned { directory: directory.into(), path, anchor, identity, proof, fences, inventory_rev };
            if !owned.current_local(self).await {
                if worktrees::inventory_revision(self.app) != inventory_rev {
                    continue;
                }
                return None;
            }
            // Re-verify no `worktree.updated` arrived during proof/local checks (TS `worktree-inventory.ts:61-85`).
            if worktrees::inventory_revision(self.app) == inventory_rev {
                return Some(owned);
            }
        }
    }
    async fn inventory(&self) -> Option<(u64, Arc<HistoryInventory>)> {
        let mut guard = self.inventory.lock().await;
        while !self.remaining().is_zero() && self.current() {
            let before = worktrees::inventory_revision(self.app);
            if let Some((cached_rev, inv)) = guard.as_ref()
                && *cached_rev == before
            {
                return Some((*cached_rev, inv.clone()));
            }
            let Some(loaded) = HistoryInventory::load(self.app, &self.workspace, &self.endpoint).await else {
                *guard = None;
                if worktrees::inventory_revision(self.app) != before {
                    continue;
                }
                return None;
            };
            let loaded = Arc::new(loaded);
            // Only cache the snapshot if no `worktree.updated` invalidation arrived during load;
            // stamping a post-scan revision onto pre-scan data would hide a concurrent removal.
            if worktrees::inventory_revision(self.app) == before {
                *guard = Some((before, loaded.clone()));
                return Some((before, loaded));
            }
            *guard = None;
        }
        None
    }
    /// Matches TS `session-history.ts:67-72` & `session-history-ranked.ts:73-75`: for any non-root
    /// worktree target, resolve native `GET /api/location` and confirm it echoes the exact owned
    /// directory with no `workspaceID` before preparing plugins or calling the history RPC.
    /// Returns the location it asked for, `None` for the root, which needs no check.
    async fn verify_native_location(&self, directory: &str) -> Result<Option<Value>, Option<Error>> {
        if self.workspace.location["directory"].as_str() == Some(directory) {
            return Ok(None);
        }
        if crate::fs_util::paths::names_folder(&self.app.scope, &self.workspace.path, directory).await {
            return Ok(None);
        }
        let Some(loc) = self.location(directory).await else { return Err(None) };
        let Some(loc_dir) = loc.get("directory").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) else {
            // Invalid native `/api/location` payload shape -> `blocked/unavailable` (TS `session-history.ts:65-72, 109`).
            return Err(None);
        };
        if let Some(ws) = loc.get("workspaceID") {
            // Non-string or blank `workspaceID` is a malformed native location payload
            // -> `blocked/unavailable` (TS `location.ts:5-11`, `session-history.ts:67-72, 109`);
            // a non-empty string `workspaceID` is a foreign workspace -> `403`.
            return if ws.as_str().is_some_and(|s| !s.trim().is_empty()) {
                Err(Some(location_denied()))
            } else {
                Err(None)
            };
        }
        if loc_dir != directory {
            return Err(Some(location_denied()));
        }
        let rechecked = self.own(directory).await;
        if !self.current() {
            return Err(None);
        }
        if rechecked.is_none() {
            return Err(Some(location_denied()));
        }
        Ok(Some(loc))
    }
    /// What OpenCode's `GET /api/location` answers for `directory`, while this request still holds.
    async fn location(&self, directory: &str) -> Option<Value> {
        let left = self.remaining();
        if left.is_zero() || !self.current() {
            return None;
        }
        let answer = location_of(self.app, &self.endpoint, directory, left).await?;
        self.current().then_some(answer)
    }
    /// The project the plugin would read for `directory`: the searched session's, or the one of
    /// the location OpenCode resolves under this very name. `location` is that answer, if already read.
    async fn project(
        &self,
        directory: &str,
        source: Option<(&str, &Value)>,
        location: Option<Value>,
    ) -> Option<String> {
        let location = match location {
            Some(location) => location,
            None => self.location(directory).await?,
        };
        if location["directory"] != directory || location.get("workspaceID").is_some() {
            return None;
        }
        let project = match source {
            Some((_, session)) => &session["projectID"],
            None => &location["project"]["id"],
        };
        project.as_str().map(str::to_owned)
    }
    async fn directories(&self) -> Option<Vec<String>> {
        let root = self.workspace.location["directory"].as_str()?.to_owned();
        let mut all = vec![root.clone()];
        all.extend(self.inventory().await?.1.directories().map(str::to_owned));
        all.sort();
        all.dedup();
        let normalized = |directory: &str| {
            let directory = if cfg!(windows) { directory.replace('\\', "/") } else { directory.to_owned() };
            directory.trim_end_matches('/').to_owned()
        };
        let paths: Vec<_> = all.iter().map(|directory| normalized(directory)).collect();
        let dirs = all
            .into_iter()
            .enumerate()
            .filter_map(|(index, directory)| {
                (!paths.iter().enumerate().any(|(i, parent)| {
                    i != index && paths[index].strip_prefix(parent).is_some_and(|suffix| suffix.starts_with('/'))
                }))
                .then_some(directory)
            })
            .collect();
        self.current().then_some(dirs)
    }
    async fn call(
        &self,
        owned: &Owned,
        method: &str,
        input: &Value,
        source: Option<(&str, &Value)>,
        extra_fences: &[Arc<AtomicBool>],
        location: Option<Value>,
    ) -> Option<Call> {
        let (directory, deadline) = (&owned.directory, self.deadline);
        // A cleanup's list is read here or nowhere: no plugin answers it.
        let native = if input["purpose"] == "prune" {
            let token = input["cursor"].as_str().map(str::to_owned);
            Some(history::cleanup::list(self.app, &self.endpoint, source?.1, token, deadline).await?)
        } else {
            let project = self.project(directory, source, location);
            history::native_search(self.app, &self.endpoint, method, input, directory, project, deadline, false).await
        };
        let mut output = match native {
            Some(output) => output,
            None => {
                let ready = self.deadline.min(Instant::now() + Duration::from_secs(5));
                let still_valid = || {
                    self.current()
                        && owned.fences.iter().all(|f| f.load(Relaxed))
                        && extra_fences.iter().all(|f| f.load(Relaxed))
                };
                history::prepare(self.app, &self.endpoint, &owned.directory, ready, still_valid).await?;
                if extra_fences.iter().any(|f| !f.load(Relaxed))
                    || !self.session_current(source).await
                    || !self.owned_current(owned).await
                {
                    return None;
                }
                let left = self.remaining();
                let (status, bytes) =
                    history::rpc_with_timeout(self.app, &self.endpoint, &owned.directory, method, input, left)
                        .await
                        .ok()?;
                let value: Value = serde_json::from_slice(&bytes).ok()?;
                if status == Status::BAD_REQUEST
                    && crate::opencode::native_rpc_absent(&value, status)
                    && value["type"] == "rpc.method_not_found"
                {
                    return Some(Call::Unsupported);
                }
                if !status.is_success() {
                    return None;
                }
                value.get("output")?.clone()
            }
        };
        if extra_fences.iter().any(|f| !f.load(Relaxed)) || !self.current() || !self.session_current(source).await {
            return None;
        }
        let action = if method == "historyRanked" { "ranked" } else { "query" };
        if action == "ranked" && output["status"] == "ranked" {
            let result = output.as_object_mut()?;
            for (key, fallback) in [
                ("prefilterBypassed", json!(0)),
                ("examinedBefore", json!(0)),
                ("cursor", Value::Null),
                ("exclusions", json!([])),
            ] {
                result.entry(key).or_insert(fallback);
            }
            for owner in result.get_mut("sessions")?.as_array_mut()? {
                owner.as_object_mut()?.entry("prefilterBypassed").or_insert(json!(0));
            }
        }
        if !contracts::valid(contracts::get(action, true), &output) {
            return None;
        }
        // Match TS `session-history-ranked.ts:81-96`: return valid non-ranked statuses (such as
        // `restart_required` or `blocked`) immediately while the connection and deletion fences
        // hold, even if `worktree.updated` removed the queried location from inventory mid-RPC.
        if (action == "ranked" && output["status"] != "ranked") || self.owned_current(owned).await {
            Some(Call::Result(output))
        } else {
            None
        }
    }
    async fn session_current(&self, source: Option<(&str, &Value)>) -> bool {
        match source {
            None => true,
            Some((session, before)) => {
                let left = self.remaining();
                if left.is_zero() {
                    return false;
                }
                crate::opencode::session_record_opaque_at(
                    self.app,
                    &self.endpoint,
                    session,
                    left,
                    true,
                    16 * 1024 * 1024,
                )
                .await
                .is_ok_and(|current| {
                    current["location"]["directory"] == before["location"]["directory"]
                        && current["location"].get("workspaceID") == before["location"].get("workspaceID")
                })
            }
        }
    }
    async fn filter<'s>(&self, sessions: &'s [Value], session: Option<&str>) -> Option<(Vec<&'s Value>, Vec<Owned>)> {
        let mut owners = BTreeMap::<&str, Option<Owned>>::new();
        for owner in sessions {
            if session.is_some_and(|id| owner["sessionID"] != id) {
                return None;
            }
            if owner.get("workspaceID").is_some() {
                continue;
            }
            let directory = owner["directory"].as_str()?;
            if !owners.contains_key(directory) {
                owners.insert(directory, self.own(directory).await);
            }
        }
        if !self.current() {
            return None;
        }
        let mut verified = BTreeMap::<&str, Owned>::new();
        for (dir, owned) in owners {
            if let Some(owned) = owned {
                #[cfg(test)]
                FILTER_OWNED_CURRENT_CALLS.fetch_add(1, Relaxed);
                if self.owned_current(&owned).await {
                    verified.insert(dir, owned);
                }
            }
        }
        if !self.current() {
            return None;
        }
        let mut out = Vec::with_capacity(sessions.len());
        let mut kept_dirs = HashSet::new();
        for owner in sessions {
            if owner.get("workspaceID").is_none()
                && let Some(dir) = owner["directory"].as_str()
                && verified.contains_key(dir)
            {
                out.push(owner);
                kept_dirs.insert(dir);
            }
        }
        let kept_fences =
            verified.into_iter().filter_map(|(dir, owned)| kept_dirs.contains(dir).then_some(owned)).collect();
        Some((out, kept_fences))
    }
}
/// What OpenCode's `GET /api/location` answers for `directory`.
async fn location_of(app: &crate::App, endpoint: &Endpoint, directory: &str, left: Duration) -> Option<Value> {
    let response = app
        .native
        .client
        .get(endpoint.url.join("/api/location").ok()?)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .timeout(left)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let raw = crate::opencode::read_json(response, 128 * 1024).await.ok()?;
    Some(raw.get("data").unwrap_or(&raw).clone())
}

enum Call {
    Result(Value),
    Unsupported,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn sum(entries: &[&Value], field: &str) -> Option<u64> {
    entries.iter().try_fold(0u64, |count, entry| count.checked_add(entry[field].as_u64()?))
}

#[cfg(test)]
static FILTER_OWNED_CURRENT_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Workspace, opencode::Native};
    use axum::{Router, routing::any};
    use uuid::Uuid;

    #[tokio::test]
    async fn filter_dedups_owned_current_checks_per_unique_directory() {
        let dir = crate::shared::test_dir("history-filter-dedup");
        let root = dir.join("project");
        std::fs::create_dir(&root).unwrap();
        let root = dunce::canonicalize(&root).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_conn = Native::test_connection(listener.local_addr().unwrap());
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(|| async { axum::http::StatusCode::OK }))).await.unwrap()
        });
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native_conn,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let ws_id = Uuid::new_v4();
        let ws = Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        let deadline = Instant::now() + Duration::from_secs(15);
        let endpoint = app.native.acquire(deadline).await.unwrap();
        let scope =
            Scope { app: &app, workspace: ws, endpoint, root: display(&root), deadline, inventory: Mutex::new(None) };
        let sessions: Vec<Value> =
            (0..50).map(|i| json!({"sessionID": format!("ses_{i}"), "directory": root})).collect();

        FILTER_OWNED_CURRENT_CALLS.store(0, Relaxed);
        let (approved, fences) = scope.filter(&sessions, None).await.expect("filter succeeded");
        let checks = FILTER_OWNED_CURRENT_CALLS.load(Relaxed);

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(approved.len(), 50);
        assert_eq!(fences.len(), 1);
        assert_eq!(checks, 1, "owned_current should run once per unique directory, not once per session row");
    }
}
