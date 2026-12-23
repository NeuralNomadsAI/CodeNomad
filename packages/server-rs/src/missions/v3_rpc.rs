//! Thin workspace-fenced RPC client for the headless `codenomad.missions` v3 plugin.
use crate::{App, Error, Workspace, error, fs_util, opencode, worktrees::fence};
use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, atomic::Ordering},
    time::{Duration, Instant},
};

const PLUGIN_CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_CACHE_ENDPOINTS: usize = 16;
const MAX_CACHE_DIRS: usize = 256;
pub(crate) const RPC_READ_MAX: usize = 4 * 1024 * 1024;
pub(crate) const RPC_MUTATION_MAX: usize = 4 * 1024 * 1024;
const RPC_READ_TIMEOUT: Duration = Duration::from_secs(15);
const RPC_MUTATION_TIMEOUT: Duration = Duration::from_secs(45);

struct CachedProject {
    workspace_path: PathBuf,
    initial: String,
    project: String,
    canonical: String,
    at: Instant,
}

struct EndpointBucket {
    endpoint: Weak<opencode::Endpoint>,
    entries: HashMap<String, CachedProject>,
    order: VecDeque<String>,
}

struct ProjectCache {
    buckets: Mutex<Vec<EndpointBucket>>,
}

impl ProjectCache {
    fn new() -> Self {
        Self { buckets: Mutex::new(Vec::new()) }
    }

    fn get(
        &self,
        endpoint: &Arc<opencode::Endpoint>,
        dir: &str,
        workspace_path: &FsPath,
        initial: &str,
    ) -> Option<(String, String)> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        let bucket = buckets.iter_mut().find(|b| b.endpoint.upgrade().is_some_and(|e| Arc::ptr_eq(&e, endpoint)))?;
        let entry = bucket.entries.get(dir)?;
        if entry.at.elapsed() >= PLUGIN_CACHE_TTL || entry.workspace_path != workspace_path || entry.initial != initial
        {
            bucket.entries.remove(dir);
            bucket.order.retain(|d| d != dir);
            return None;
        }
        Some((entry.project.clone(), entry.canonical.clone()))
    }

    fn remember(
        &self,
        endpoint: &Arc<opencode::Endpoint>,
        dir: &str,
        workspace_path: &FsPath,
        initial: &str,
        project: &str,
        canonical: &str,
    ) {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        let pos = match buckets.iter().position(|b| b.endpoint.upgrade().is_some_and(|e| Arc::ptr_eq(&e, endpoint))) {
            Some(pos) => pos,
            None => {
                while buckets.len() >= MAX_CACHE_ENDPOINTS {
                    buckets.remove(0);
                }
                buckets.push(EndpointBucket {
                    endpoint: Arc::downgrade(endpoint),
                    entries: HashMap::new(),
                    order: VecDeque::new(),
                });
                buckets.len() - 1
            }
        };
        let bucket = &mut buckets[pos];
        bucket.order.retain(|d| d != dir);
        if !bucket.entries.contains_key(dir) {
            while bucket.entries.len() >= MAX_CACHE_DIRS {
                let Some(oldest) = bucket.order.pop_front() else {
                    bucket.entries.clear();
                    break;
                };
                bucket.entries.remove(&oldest);
            }
        }
        bucket.order.push_back(dir.to_owned());
        bucket.entries.insert(
            dir.to_owned(),
            CachedProject {
                workspace_path: workspace_path.to_path_buf(),
                initial: initial.to_owned(),
                project: project.to_owned(),
                canonical: canonical.to_owned(),
                at: Instant::now(),
            },
        );
    }

    fn forget(&self, endpoint: &Arc<opencode::Endpoint>, dir: &str) {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        if let Some(bucket) =
            buckets.iter_mut().find(|b| b.endpoint.upgrade().is_some_and(|e| Arc::ptr_eq(&e, endpoint)))
        {
            bucket.entries.remove(dir);
            bucket.order.retain(|d| d != dir);
        }
    }
}

static CACHE: OnceLock<ProjectCache> = OnceLock::new();

fn cache() -> &'static ProjectCache {
    CACHE.get_or_init(ProjectCache::new)
}

pub(crate) fn valid_id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.encode_utf16().count() <= max && !s.chars().any(char::is_control)
}

pub(crate) struct OpenedWorkspace {
    pub workspace: Workspace,
    pub dir: String,
    pub project: String,
    pub canonical: String,
    pub endpoint: Arc<opencode::Endpoint>,
    pub initial: String,
    pub display: Arc<std::sync::atomic::AtomicBool>,
}

impl OpenedWorkspace {
    pub(crate) fn verify_fence(&self, app: &App, workspace_id: &str) -> Result<(), Error> {
        let after = app.workspace(workspace_id).map_err(|_| error(Status::NOT_FOUND, "Workspace unavailable"))?;
        if after.path != self.workspace.path
            || after.created_at != self.workspace.created_at
            || after.location != self.workspace.location
            || fs_util::host_identity(&after.path).ok().as_deref() != Some(self.initial.as_str())
            || !app.native.endpoint().is_some_and(|p| Arc::ptr_eq(&p, &self.endpoint))
            || !self.display.load(Ordering::Relaxed)
        {
            return Err(error(Status::CONFLICT, "Workspace changed during Mission request"));
        }
        Ok(())
    }

    pub(crate) fn owns_doc(&self, doc: &Value) -> bool {
        doc["projectID"].as_str() == Some(self.project.as_str())
            && doc["projectCanonical"]
                .as_str()
                .is_some_and(|p| fence::normalize(p) == fence::normalize(&self.canonical))
    }
}

pub(super) async fn native_json(
    app: &App,
    endpoint: &opencode::Endpoint,
    method: Method,
    path: &str,
    dir: &str,
    body: Option<Value>,
    timeout: Duration,
    max: usize,
) -> Result<(Status, Value), Error> {
    let url = endpoint.url.join(path).map_err(|_| error(Status::BAD_GATEWAY, "Invalid OpenCode URL"))?;
    let mut request = app
        .native
        .client
        .request(method, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", dir)])
        .timeout(timeout);
    if let Some(payload) = body {
        request = request.json(&payload);
    }
    let response = request.send().await.map_err(|_| error(Status::SERVICE_UNAVAILABLE, "OpenCode unavailable"))?;
    let status = response.status();
    let value = opencode::read_json(response, max)
        .await
        .map_err(|_| error(Status::BAD_GATEWAY, "Invalid OpenCode Mission response"))?;
    Ok((status, value))
}

async fn check_plugin_active(app: &App, endpoint: &opencode::Endpoint, dir: &str) -> Result<(), Error> {
    let (status, plugins) =
        native_json(app, endpoint, Method::GET, "/api/plugin", dir, None, RPC_READ_TIMEOUT, 512 * 1024).await?;
    if !status.is_success() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Missions plugin unavailable"));
    }
    let Some(plugin) = plugins["data"].as_array().and_then(|a| a.iter().find(|r| r["id"] == "codenomad.missions"))
    else {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Missions plugin unavailable"));
    };
    match plugin["state"]["status"].as_str() {
        Some("active") => Ok(()),
        Some("failed") => Err(error(Status::BAD_GATEWAY, "Missions plugin failed")),
        _ => Err(error(Status::SERVICE_UNAVAILABLE, "Missions plugin unavailable")),
    }
}

pub(crate) async fn open_workspace(app: &App, workspace_id: &str) -> Result<OpenedWorkspace, Error> {
    if !app.mission_reads {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Missions unavailable on this host"));
    }
    let workspace = app.workspace(workspace_id).map_err(|_| error(Status::NOT_FOUND, "Workspace unavailable"))?;
    let Some(dir) = workspace.location["directory"].as_str().map(str::to_owned) else {
        return Err(error(Status::FORBIDDEN, "Workspace directory unavailable"));
    };
    let Ok(initial) = fs_util::host_identity(&workspace.path) else {
        return Err(error(Status::FORBIDDEN, "Workspace root unavailable"));
    };
    if fs_util::root(&workspace).is_err() {
        return Err(error(Status::FORBIDDEN, "Workspace root unavailable"));
    }
    let display = fence::capture_display(&fence::identity(&workspace.path));
    let endpoint = app.native.endpoint().ok_or_else(|| error(Status::SERVICE_UNAVAILABLE, "OpenCode unavailable"))?;
    if let Some((project, canonical)) = cache().get(&endpoint, &dir, &workspace.path, &initial) {
        return Ok(OpenedWorkspace { workspace, dir, project, canonical, endpoint, initial, display });
    }
    let (status, resolved) =
        native_json(app, &endpoint, Method::GET, "/api/location", &dir, None, RPC_READ_TIMEOUT, 128 * 1024).await?;
    if !status.is_success() {
        return Err(error(Status::FORBIDDEN, "Workspace location unavailable"));
    }
    if resolved["directory"]
        .as_str()
        .and_then(|v| {
            let v = crate::fs_util::paths::normalize_git_output(v);
            if !crate::fs_util::paths::admits_for(&app.scope, &workspace.path, v.as_ref()) {
                return None;
            }
            crate::bench::checked_fixture_path(FsPath::new(v.as_ref()))
                .and_then(crate::fs_util::paths::canonicalize)
                .ok()
        })
        .as_ref()
        != Some(&workspace.path)
    {
        return Err(error(Status::FORBIDDEN, "Workspace path mismatch"));
    }
    let Some(project) = resolved["project"]["id"].as_str().filter(|p| valid_id(p, 240)).map(str::to_owned) else {
        return Err(error(Status::FORBIDDEN, "Workspace project ID unavailable"));
    };
    let Some(canonical) = resolved["project"]["canonical"].as_str().map(str::to_owned) else {
        return Err(error(Status::FORBIDDEN, "Workspace canonical path unavailable"));
    };
    if super::engine::record(app)?.is_none() {
        check_plugin_active(app, &endpoint, &dir).await?;
    }
    let opened = OpenedWorkspace { workspace, dir, project, canonical, endpoint, initial, display };
    opened.verify_fence(app, workspace_id)?;
    cache().remember(
        &opened.endpoint,
        &opened.dir,
        &opened.workspace.path,
        &opened.initial,
        &opened.project,
        &opened.canonical,
    );
    Ok(opened)
}

pub(super) fn map_rpc_error(status: Status, body: &Value) -> Error {
    let err_obj = body.get("error").unwrap_or(body);
    let message = err_obj["message"].as_str().or_else(|| body["message"].as_str()).unwrap_or("Mission RPC error");
    let code = err_obj["data"]["code"].as_str().unwrap_or_default();
    let mapped = match code {
        "revision-conflict" => {
            return (Status::CONFLICT, axum::Json(json!({"error":message, "code":code})));
        }
        "not-found" if err_obj["type"] == "mission.error" => {
            return (Status::NOT_FOUND, axum::Json(json!({"error":message, "code":"mission-not-found"})));
        }
        "not-found" => Status::NOT_FOUND,
        "conflict" | "already-exists" => Status::CONFLICT,
        "invalid" | "cycle" => Status::BAD_REQUEST,
        _ if status == Status::BAD_REQUEST => Status::BAD_REQUEST,
        _ if status == Status::NOT_FOUND => Status::NOT_FOUND,
        _ if status == Status::CONFLICT => Status::CONFLICT,
        _ => Status::BAD_GATEWAY,
    };
    error(mapped, message)
}

pub(super) async fn acquire_slot(slot: &tokio::sync::Semaphore) -> Result<tokio::sync::SemaphorePermit<'_>, Error> {
    slot.acquire().await.map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Mission service unavailable"))
}

pub(crate) async fn call_rpc(
    app: &App,
    workspace_id: &str,
    method: &str,
    input: Value,
    mutation: bool,
) -> Result<(OpenedWorkspace, Value), Error> {
    let _slot = if mutation {
        acquire_slot(&app.mission_control_slot).await?
    } else {
        acquire_slot(&app.mission_read_slot).await?
    };
    let opened = open_workspace(app, workspace_id).await?;
    let output = call_opened_rpc(app, workspace_id, &opened, method, input, mutation).await?;
    Ok((opened, output))
}

/// The caller holds the read or control slot through dispatch and receipt publication.
pub(super) async fn call_opened_rpc(
    app: &App,
    workspace_id: &str,
    opened: &OpenedWorkspace,
    method: &str,
    input: Value,
    mutation: bool,
) -> Result<Value, Error> {
    if mutation {
        opened.verify_fence(app, workspace_id)?;
    }
    if let Some(record) = super::engine::record(app)? {
        return super::engine::rpc::call(app, record, opened, &[], method, input).await;
    }
    let timeout = if mutation { RPC_MUTATION_TIMEOUT } else { RPC_READ_TIMEOUT };
    let max = if mutation { RPC_MUTATION_MAX } else { RPC_READ_MAX };
    let (status, body) = match native_json(
        app,
        &opened.endpoint,
        Method::POST,
        &format!("/api/rpc/codenomad.missions/{method}"),
        &opened.dir,
        Some(json!({ "input": input })),
        timeout,
        max,
    )
    .await
    {
        Ok(res) => res,
        Err(err) => {
            cache().forget(&opened.endpoint, &opened.dir);
            return Err(err);
        }
    };
    opened.verify_fence(app, workspace_id)?;
    if !status.is_success() || body.get("error").is_some() {
        if should_evict_cache(status) {
            cache().forget(&opened.endpoint, &opened.dir);
        }
        return Err(map_rpc_error(status, &body));
    }
    body.get("output").cloned().ok_or_else(|| error(Status::BAD_GATEWAY, "Malformed Mission RPC response"))
}

fn should_evict_cache(status: Status) -> bool {
    !status.is_success() && matches!(status, Status::NOT_FOUND | Status::BAD_GATEWAY | Status::SERVICE_UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_endpoint(port: u16) -> Arc<opencode::Endpoint> {
        Arc::new(opencode::Endpoint {
            url: reqwest::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
            password: "pw".into(),
            version: "2.4.6".into(),
            pid: 42,
        })
    }

    #[test]
    fn project_cache_requires_matching_host_identity() {
        let c = ProjectCache::new();
        let ep = dummy_endpoint(9001);
        let path = PathBuf::from("/repo/demo");
        c.remember(&ep, "/repo/demo", &path, "id_v1", "prj_1", "/repo/demo");
        assert_eq!(c.get(&ep, "/repo/demo", &path, "id_v1"), Some(("prj_1".into(), "/repo/demo".into())));
        // Different host_identity must miss and evict the stale entry.
        assert_eq!(c.get(&ep, "/repo/demo", &path, "id_v2"), None);
        assert_eq!(c.get(&ep, "/repo/demo", &path, "id_v1"), None);
    }

    #[test]
    fn should_evict_cache_on_plugin_error_http_statuses() {
        assert!(should_evict_cache(Status::NOT_FOUND));
        assert!(should_evict_cache(Status::BAD_GATEWAY));
        assert!(should_evict_cache(Status::SERVICE_UNAVAILABLE));
        assert!(!should_evict_cache(Status::OK));
        assert!(!should_evict_cache(Status::BAD_REQUEST));
        assert!(!should_evict_cache(Status::CONFLICT));
    }
}
