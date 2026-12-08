use crate::{Error, Shared, error, files, opencode, worktrees::fence};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, atomic::Ordering},
    time::{Duration, Instant},
};

const PANEL: usize = 64 * 1024;
const READ_SLOT_BUDGET: Duration = Duration::from_secs(3);
const READ_BUDGET: Duration = Duration::from_secs(28);
const NATIVE_READ_BUDGET: Duration = Duration::from_secs(10);
const COMPACT_RPC_BUDGET: Duration = Duration::from_secs(20);
const PLUGIN_READ_CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_PLUGIN_CACHE_ENDPOINTS: usize = 16;
const MAX_PLUGIN_CACHE_DIRS: usize = 256;

struct CachedPluginEntry {
    workspace_path: PathBuf,
    identity: String,
    project: String,
    canonical: String,
    at: Instant,
}

struct EndpointPluginCache {
    endpoint: Weak<opencode::Endpoint>,
    entries: HashMap<String, CachedPluginEntry>,
    order: VecDeque<String>,
}

impl EndpointPluginCache {
    fn new(endpoint: &Arc<opencode::Endpoint>) -> Self {
        Self { endpoint: Arc::downgrade(endpoint), entries: HashMap::new(), order: VecDeque::new() }
    }

    fn matches(&self, endpoint: &Arc<opencode::Endpoint>) -> bool {
        self.endpoint.upgrade().is_some_and(|alive| Arc::ptr_eq(&alive, endpoint))
    }
}

struct PluginReadCache {
    buckets: Mutex<Vec<EndpointPluginCache>>,
}

impl PluginReadCache {
    fn new() -> Self {
        Self { buckets: Mutex::new(Vec::new()) }
    }

    fn get(
        &self,
        endpoint: &Arc<opencode::Endpoint>,
        dir: &str,
        workspace_path: &FsPath,
        identity: &str,
    ) -> Option<(String, String)> {
        let mut buckets = self.buckets.lock().unwrap();
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        let bucket = buckets.iter_mut().find(|b| b.matches(endpoint))?;
        let entry = bucket.entries.get(dir)?;
        if entry.at.elapsed() >= PLUGIN_READ_CACHE_TTL
            || entry.workspace_path != workspace_path
            || entry.identity != identity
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
        identity: &str,
        project: &str,
        canonical: &str,
    ) {
        let mut buckets = self.buckets.lock().unwrap();
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        let pos = match buckets.iter().position(|b| b.matches(endpoint)) {
            Some(pos) => pos,
            None => {
                while buckets.len() >= MAX_PLUGIN_CACHE_ENDPOINTS {
                    buckets.remove(0);
                }
                buckets.push(EndpointPluginCache::new(endpoint));
                buckets.len() - 1
            }
        };
        let bucket = &mut buckets[pos];
        bucket.order.retain(|d| d != dir);
        if !bucket.entries.contains_key(dir) {
            while bucket.entries.len() >= MAX_PLUGIN_CACHE_DIRS {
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
            CachedPluginEntry {
                workspace_path: workspace_path.to_path_buf(),
                identity: identity.to_owned(),
                project: project.to_owned(),
                canonical: canonical.to_owned(),
                at: Instant::now(),
            },
        );
    }

    fn forget(&self, endpoint: &Arc<opencode::Endpoint>, dir: &str) {
        let mut buckets = self.buckets.lock().unwrap();
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        if let Some(bucket) = buckets.iter_mut().find(|b| b.matches(endpoint)) {
            bucket.entries.remove(dir);
            bucket.order.retain(|d| d != dir);
        }
    }
}

static PLUGIN_CACHE: OnceLock<PluginReadCache> = OnceLock::new();

fn plugin_cache() -> &'static PluginReadCache {
    PLUGIN_CACHE.get_or_init(PluginReadCache::new)
}

pub(crate) fn forget_plugin_project(endpoint: &Arc<opencode::Endpoint>, dir: &str) {
    plugin_cache().forget(endpoint, dir);
}
pub(crate) fn unavailable(status: Status, reason: &str) -> Response {
    let mut body = json!({"available":false,"reason":reason});
    // Reference `readMissionPlugin`: plugin and workspace refusals carry an empty list.
    if matches!(reason, "host-unavailable" | "plugin-unavailable" | "plugin-failed" | "workspace-unavailable") {
        body["missions"] = json!([]);
    }
    (status, Json(body)).into_response()
}

fn retryable_read(reason: &str) -> Response {
    let mut response = unavailable(Status::SERVICE_UNAVAILABLE, reason);
    response.headers_mut().insert(axum::http::header::RETRY_AFTER, axum::http::HeaderValue::from_static("1"));
    response
}

pub(super) async fn within_read_deadline(work: impl Future<Output = Response>) -> Response {
    // Leave time for Rune's 30-second panel and briefing-admission clients to receive the refusal.
    tokio::time::timeout(READ_BUDGET, work).await.unwrap_or_else(|_| retryable_read("read-timeout"))
}
fn bad(message: &str) -> Error {
    error(Status::BAD_REQUEST, message)
}
fn valid(s: &str, max: usize) -> bool {
    !s.is_empty() && s.encode_utf16().count() <= max && !s.chars().any(char::is_control)
}
fn digest(s: &str) -> bool {
    s.len() == 43 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
type ReadSlot = Arc<tokio::sync::OwnedSemaphorePermit>;

async fn read_files<T: Send + 'static>(
    slot: &ReadSlot,
    read: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let slot = Arc::clone(slot);
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        read()
    })
    .await
}

/// The owned Location's active plugin (reference `readMissionPlugin` preamble).
pub(crate) struct Opened {
    pub slot: ReadSlot,
    pub workspace: crate::Workspace,
    pub dir: String,
    pub project: String,
    pub canonical: String,
    pub endpoint: Arc<opencode::Endpoint>,
    pub initial: Option<String>,
    pub display: Arc<std::sync::atomic::AtomicBool>,
    pub from_cache: bool,
}
pub(crate) async fn open(app: &crate::App, id: &str) -> Result<Opened, Response> {
    if !app.mission_reads {
        return Err(unavailable(Status::OK, "host-unavailable"));
    }
    let Ok(workspace) = app.workspace(id) else {
        return Err(unavailable(Status::NOT_FOUND, "workspace-unavailable"));
    };
    let Some(dir) = workspace.location["directory"].as_str().map(str::to_owned) else {
        return Err(unavailable(Status::OK, "workspace-unavailable"));
    };
    // Keep readiness, the RPC and failure recovery in one lane. Blocking workers retain the slot on timeout.
    let Ok(Ok(slot)) = tokio::time::timeout(READ_SLOT_BUDGET, app.mission_read_slot.clone().acquire_owned()).await
    else {
        return Err(retryable_read("read-busy"));
    };
    let slot = Arc::new(slot);
    let checked = workspace.clone();
    let Ok(Some(initial)) = read_files(&slot, move || {
        let identity = files::host_identity(&checked.path).ok()?;
        files::root(&checked).ok()?;
        Some(identity)
    })
    .await
    else {
        return Err(unavailable(Status::OK, "workspace-unavailable"));
    };
    let display = fence::capture_display(&fence::identity(&workspace.path));
    let Some(endpoint) = app.native.endpoint() else {
        return Err(unavailable(Status::OK, "workspace-unavailable"));
    };
    let (project, canonical, from_cache) =
        if let Some((project, canonical)) = plugin_cache().get(&endpoint, &dir, &workspace.path, &initial) {
            (project, canonical, true)
        } else {
            let resolved =
                native_read(app, &endpoint, Method::GET, "/api/location", &dir, None, 128 * 1024, NATIVE_READ_BUDGET)
                    .await
                    .map_err(|_| unavailable(Status::OK, "workspace-unavailable"))?;
            let resolved_dir = resolved["directory"].as_str().map(str::to_owned);
            let expected = workspace.path.clone();
            let expected_identity = initial.clone();
            let owns_root = read_files(&slot, move || {
                resolved_dir
                    .as_deref()
                    .and_then(|v| crate::bench::checked_fixture_path(FsPath::new(v)).and_then(dunce::canonicalize).ok())
                    .as_ref()
                    == Some(&expected)
                    && files::host_identity(&expected).ok().as_ref() == Some(&expected_identity)
            })
            .await
            .unwrap_or(false);
            if !owns_root {
                return Err(unavailable(Status::FORBIDDEN, "workspace-unavailable"));
            }
            let Some(project) = resolved["project"]["id"].as_str().filter(|p| valid(p, 240)).map(str::to_owned) else {
                return Err(unavailable(Status::FORBIDDEN, "workspace-unavailable"));
            };
            let Some(canonical) = resolved["project"]["canonical"].as_str().map(str::to_owned) else {
                return Err(unavailable(Status::OK, "workspace-unavailable"));
            };
            active_plugin(app, &endpoint, &dir).await.map_err(|reason| unavailable(Status::OK, reason))?;
            plugin_cache().remember(&endpoint, &dir, &workspace.path, &initial, &project, &canonical);
            (project, canonical, false)
        };
    Ok(Opened { slot, workspace, dir, project, initial: Some(initial), canonical, endpoint, display, from_cache })
}

pub(super) async fn active_plugin(
    app: &crate::App,
    endpoint: &crate::opencode::Endpoint,
    dir: &str,
) -> Result<(), &'static str> {
    let off = "plugin-unavailable";
    let plugins = native_read(app, endpoint, Method::GET, "/api/plugin", dir, None, 512 * 1024, NATIVE_READ_BUDGET)
        .await
        .map_err(|_| off)?;
    let Some(plugin) = plugins["data"].as_array().and_then(|a| a.iter().find(|r| r["id"] == "codenomad.missions"))
    else {
        return Err(off);
    };
    match plugin["state"]["status"].as_str() {
        Some("active") => Ok(()),
        Some("failed") => Err("plugin-failed"),
        _ => Err(off),
    }
}

async fn native_read(
    app: &crate::App,
    endpoint: &opencode::Endpoint,
    method: Method,
    path: &str,
    dir: &str,
    body: Option<Value>,
    max: usize,
    timeout: Duration,
) -> Result<Value, ()> {
    let url = endpoint.url.join(path).map_err(|_| ())?;
    let mut request = app
        .native
        .client
        .request(method, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", dir)])
        .timeout(timeout);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.map_err(|_| ())?.error_for_status().map_err(|_| ())?;
    opencode::read_json(response, max).await
}

async fn read(app: Shared, id: String, method: &'static str, input: Value, max: usize) -> Response {
    within_read_deadline(read_inner(app, id, method, input, max)).await
}

async fn read_inner(app: Shared, id: String, method: &'static str, input: Value, max: usize) -> Response {
    let compact = method == "panelPage";
    let Opened { slot, workspace, dir, project, canonical, initial, endpoint, display, from_cache } =
        match open(&app, &id).await {
            Ok(opened) => opened,
            Err(refused) => return refused,
        };
    let args = if method == "snapshot" { json!({}) } else { input.clone() };
    let Ok(output) = native_read(
        &app,
        &endpoint,
        Method::POST,
        &format!("/api/rpc/codenomad.missions/{method}"),
        &dir,
        Some(json!({"input":args})),
        max + 256,
        if compact { COMPACT_RPC_BUDGET } else { NATIVE_READ_BUDGET },
    )
    .await
    else {
        forget_plugin_project(&endpoint, &dir);
        let reason = if from_cache && active_plugin(&app, &endpoint, &dir).await == Err("plugin-failed") {
            "plugin-failed"
        } else {
            "plugin-unavailable"
        };
        return unavailable(Status::OK, reason);
    };
    let path = workspace.path.clone();
    let identity = read_files(&slot, move || files::host_identity(&path).ok()).await.ok().flatten();
    let Ok(after) = app.workspace(&id) else {
        return unavailable(Status::NOT_FOUND, "workspace-unavailable");
    };
    if after.path != workspace.path
        || after.created_at != workspace.created_at
        || after.location != workspace.location
        || identity != initial
        || !app.native.endpoint().is_some_and(|p| Arc::ptr_eq(&p, &endpoint))
        || !display.load(Ordering::Relaxed)
    {
        return unavailable(Status::CONFLICT, "workspace-unavailable");
    }
    let Some(result) = output.get("output") else {
        forget_plugin_project(&endpoint, &dir);
        return unavailable(Status::BAD_GATEWAY, "plugin-unavailable");
    };
    if method == "panelPage" && result["available"] == false {
        if result.as_object().is_some_and(|o| o.len() == 2)
            && matches!(
                result["reason"].as_str(),
                Some(
                    "invalid-request"
                        | "changed"
                        | "mission-not-found"
                        | "field-not-found"
                        | "invalid-cursor"
                        | "damaged"
                        | "observation-unavailable"
                )
            )
        {
            return Json(result.clone()).into_response();
        }
        forget_plugin_project(&endpoint, &dir);
        return unavailable(Status::BAD_GATEWAY, "plugin-unavailable");
    }
    let scope = result["projectID"] == project && result["version"] == 1;
    let owned_map = |map: &Value| {
        map["projectID"] == project
            && map["projectCanonical"].as_str().is_some_and(|p| fence::normalize(p) == fence::normalize(&canonical))
    };
    let owned = match method {
        "panelPage" => panel_scope(&input, result),
        "mission" => result.get("mission").is_none_or(|map| map["id"] == input["missionID"] && owned_map(map)),
        "tasks" | "content" => result["missionID"] == input["missionID"],
        "list" | "snapshot" => result["missions"].as_array().is_some_and(|maps| maps.iter().all(owned_map)),
        _ => false,
    };
    if !scope || !owned || serde_json::to_vec(result).map_or(true, |b| b.len() > max) {
        forget_plugin_project(&endpoint, &dir);
        return unavailable(Status::BAD_GATEWAY, "plugin-unavailable");
    }
    if method == "snapshot" {
        return Json(admission_projection(result, &input["missionID"])).into_response();
    }
    let mut response = result.clone();
    response["available"] = json!(true);
    Json(response).into_response()
}

fn admission_projection(snapshot: &Value, mission: &Value) -> Value {
    let cleanups: Vec<&Value> =
        snapshot["cleanups"].as_array().into_iter().flatten().filter(|c| &c["missionID"] == mission).collect();
    let mut result = json!({"available":true,"version":snapshot["version"],"projectID":snapshot["projectID"],
        "generatedAt":snapshot["generatedAt"],"cleanups":cleanups});
    if let Some(map) = snapshot["missions"].as_array().into_iter().flatten().find(|m| &m["id"] == mission) {
        result["mission"] = map.clone();
    }
    for flag in ["cleanupUnavailable", "controlUnavailable", "notificationUnavailable"] {
        if snapshot[flag] == true {
            result[flag] = json!(true);
        }
    }
    result
}
fn panel_scope(input: &Value, result: &Value) -> bool {
    let mission = if input["source"] == "tasks" { input["task"].get("missionID") } else { input.get("missionID") };
    result["available"] == true
        && input["source"] == result["source"]
        && result.get("taskMarksThrough").is_some() == (input["source"] == "task-marks")
        && result.get("missionID") == mission
        && ["field", "part", "text", "header"].iter().all(|key| input.get(*key) == result.get(*key))
        && input.get("window").is_some() == result.get("window").is_some()
        && result["page"]["digest"].as_str().is_some_and(digest)
        && result["page"]["total"].is_u64()
        && result["page"]["pieces"].as_array().is_some_and(|p| p.len() <= 50)
        && input.get("window").is_none_or(|w| {
            let (Some(offset), Some(total)) = (w["offset"].as_u64(), result["window"]["total"].as_u64()) else {
                return false;
            };
            let count = if input["text"] == true { 1 } else { 50 };
            result["window"]["offset"] == offset.min(total)
                && result["window"]["end"] == offset.saturating_add(count).min(total)
                && w.get("order").is_none_or(|order| &result["window"]["order"] == order)
        })
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    include: Option<String>,
    summaries: Option<String>,
}
pub async fn list(State(app): State<Shared>, Path(id): Path<String>, Query(q): Query<List>) -> Result<Response, Error> {
    let mut input = json!({});
    if let Some(include) = q.include {
        let mut names = include.split(',').filter(|v| !v.is_empty()).collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        if names.len() > 4 || names.iter().any(|v| !valid(v, 100)) {
            return Err(bad("Invalid mission list request"));
        }
        input["include"] = json!(names);
    }
    if let Some(s) = q.summaries {
        if !valid(&s, 64) {
            return Err(bad("Invalid mission list request"));
        }
        input["summariesVersion"] = json!(s);
    }
    Ok(read(app, id, "list", input, super::bridge::PROJECT_SNAPSHOT_MAX).await)
}
pub async fn mission(
    State(app): State<Shared>,
    Path((id, mission)): Path<(String, String)>,
) -> Result<Response, Error> {
    if !valid(&mission, 100) {
        return Err(bad("Invalid mission ID"));
    }
    Ok(read(app, id, "mission", json!({"missionID":mission}), 4 * 1024 * 1024).await)
}

pub async fn admission(
    State(app): State<Shared>,
    Path((id, mission)): Path<(String, String)>,
) -> Result<Response, Error> {
    let mission = crate::shared::js_trim(&mission);
    if !valid(mission, 100) {
        return Err(bad("Invalid mission read request"));
    }
    // The plugin answers with the whole project; the response is narrowed to this Mission.
    Ok(read(app, id, "snapshot", json!({"missionID":mission}), super::bridge::PROJECT_SNAPSHOT_MAX).await)
}
pub async fn content(
    State(app): State<Shared>,
    Path((id, mission)): Path<(String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Result<Response, Error> {
    let invalid = || bad("Invalid mission content request");
    let mission = crate::shared::js_trim(&mission);
    if !valid(&mission, 100) {
        return Err(invalid());
    }
    let mut input = json!({"missionID":mission});
    for (key, value) in q {
        match key.as_str() {
            "kind" if matches!(value.as_str(), "mission" | "task" | "report" | "change") => input[key] = json!(value),
            "field" if valid(&value, 64) => input[key] = json!(value),
            "taskKey" if super::task_sessions::valid_key(&value) => input[key] = json!(value),
            "reportId" if valid(&value, 240) => input[key] = json!(value),
            "digest" if digest(&value) => input[key] = json!(value),
            "offset" | "change" if value.len() <= 15 && value.bytes().all(|b| b.is_ascii_digit()) => {
                input[key] = json!(value.parse::<u64>().map_err(|_| invalid())?)
            }
            _ => return Err(invalid()),
        }
    }
    if input["kind"].is_null()
        || input["field"].is_null()
        || input["offset"].is_null()
        || input["offset"] != 0 && input["digest"].is_null()
        || (input["kind"] == "task") != input.get("taskKey").is_some()
        || (input["kind"] == "report") != input.get("reportId").is_some()
        || (input["kind"] == "change") != input.get("change").is_some()
        || input["change"] == 0
    {
        return Err(invalid());
    }
    Ok(read(app, id, "content", input, 512 * 1024).await)
}
pub async fn tasks(
    State(app): State<Shared>,
    Path((id, mission)): Path<(String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Result<Response, Error> {
    let invalid = || bad("Invalid mission task request");
    let mission = crate::shared::js_trim(&mission);
    if !valid(&mission, 100) {
        return Err(invalid());
    }
    let mut input = json!({"missionID":mission});
    let mut names = 0;
    for (key, value) in q {
        match key.as_str() {
            "order" if valid(&value, 64) => input[key] = json!(value),
            "offset" | "attention" if value.len() <= 15 && value.bytes().all(|b| b.is_ascii_digit()) => {
                input[key] = json!(value.parse::<u64>().map_err(|_| invalid())?)
            }
            "keys" | "ids" | "reports" if value.chars().count() <= 50 * 241 => {
                let items = value.split(',').filter(|v| !v.is_empty()).collect::<Vec<_>>();
                names += items.len();
                if names > 50 || items.iter().any(|v| !valid(v, if key == "keys" { 64 } else { 240 })) {
                    return Err(invalid());
                }
                input[if key == "reports" { "reportIds".into() } else { key }] = json!(items);
            }
            _ => return Err(invalid()),
        }
    }
    let named = ["keys", "ids", "reportIds"].iter().any(|k| input.get(*k).is_some());
    if [input.get("offset").is_some(), input.get("attention").is_some(), named]
        .into_iter()
        .filter(|selected| *selected)
        .count()
        != 1
    {
        return Err(invalid());
    }
    Ok(read(app, id, "tasks", input, 4 * 1024 * 1024).await)
}
pub async fn panel(State(app): State<Shared>, Path(id): Path<String>, Json(input): Json<Value>) -> Response {
    if matches!(input["source"].as_str(), Some("activity" | "marks")) {
        // Persisted context, then live actor observation (`readMissionPanelObservation`).
        return crate::missions::activity::panel(app, id, input).await;
    }
    if !matches!(input["source"].as_str(), Some("summaries" | "cleanups" | "mission" | "tasks" | "task-marks")) {
        return unavailable(Status::BAD_REQUEST, "invalid-request");
    }
    // The native registered schema validates the complete selector. This
    // transport admits no live actor observation or activity sources.
    read(app, id, "panelPage", input, PANEL).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_preserves_full_target_map_and_project_damage_without_other_missions() {
        let target = json!({"id":"msn_target","tasks":[{"brief":"full"}],"actors":[]});
        let snapshot = json!({"projectID":"project","version":1,"generatedAt":10,"controlUnavailable":true,
            "cleanupUnavailable":true,"notificationUnavailable":false,"missions":[{"id":"msn_other"},target],
            "cleanups":[{"missionID":"msn_target"},{"missionID":"msn_other"}]});
        assert_eq!(
            admission_projection(&snapshot, &json!("msn_target")),
            json!({
                "available":true,"version":1,"projectID":"project","generatedAt":10,"controlUnavailable":true,
                "cleanupUnavailable":true,"mission":target,"cleanups":[{"missionID":"msn_target"}]
            })
        );
        assert!(admission_projection(&snapshot, &json!("msn_missing")).get("mission").is_none());
    }

    #[test]
    fn valid_counts_utf16_code_units() {
        let accented = "é".repeat(240);
        assert_eq!(accented.len(), 480);
        assert!(valid(&accented, 240));
        assert!(!valid(&"é".repeat(241), 240));
        // Surrogate pair (U+1F980) takes 2 UTF-16 code units.
        assert!(valid(&"🦀".repeat(120), 240));
        assert!(!valid(&"🦀".repeat(121), 240));
    }

    #[tokio::test]
    async fn panel_reads_reuse_cached_location_and_plugin_and_evict_on_rpc_failure_or_endpoint_change() {
        use axum::{
            Router,
            extract::State as AxState,
            routing::{get, post},
        };

        #[derive(Default)]
        struct FakeReads {
            location_calls: usize,
            plugin_calls: usize,
            rpc_fail: bool,
            plugin_status: String,
            slow_plugin: bool,
            hold_plugin: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
            hold_rpc: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
        }

        let dir = dunce::canonicalize(crate::shared::test_dir("missions-reads-cache")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let st = Arc::new(Mutex::new(FakeReads {
            plugin_status: "active".into(),
            slow_plugin: true,
            ..Default::default()
        }));

        let spawn =
            |d: String, st: Arc<Mutex<FakeReads>>| async move {
                let d1 = d.clone();
                let d2 = d.clone();
                let router = Router::new()
                .route(
                    "/api/location",
                    get(move |AxState(st): AxState<Arc<Mutex<FakeReads>>>| {
                        let d1 = d1.clone();
                        async move {
                            st.lock().unwrap().location_calls += 1;
                            Json(json!({
                                "directory": d1,
                                "project": { "id": "prj_1", "directory": d1, "canonical": d1 }
                            }))
                        }
                    }),
                )
                .route(
                    "/api/plugin",
                    get(|AxState(st): AxState<Arc<Mutex<FakeReads>>>| async move {
                        let (status, slow, hold) = {
                            let mut g = st.lock().unwrap();
                            g.plugin_calls += 1;
                            (g.plugin_status.clone(), std::mem::take(&mut g.slow_plugin), g.hold_plugin.take())
                        };
                        if slow {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                        if let Some((entered, release)) = hold {
                            entered.notify_one();
                            release.notified().await;
                        }
                        Json(json!({ "data": [{ "id": "codenomad.missions", "state": { "status": status } }] }))
                    }),
                )
                .route(
                    "/api/rpc/codenomad.missions/{method}",
                    post(move |AxState(st): AxState<Arc<Mutex<FakeReads>>>, Path(method): Path<String>, Json(body): Json<Value>| {
                        let d2 = d2.clone();
                        async move {
                            let hold = st.lock().unwrap().hold_rpc.take();
                            if let Some((entered, release)) = hold {
                                entered.notify_one();
                                release.notified().await;
                            }
                            if st.lock().unwrap().rpc_fail {
                                return (Status::BAD_REQUEST, Json(json!({ "type": "rpc.unavailable" })));
                            }
                            if method == "snapshot" {
                                return (Status::OK, Json(json!({"output": {
                                    "version": 1, "projectID": "prj_1", "missions": []
                                }})));
                            }
                            (
                                Status::OK,
                                Json(json!({
                                    "output": {
                                        "available": true,
                                        "version": 1,
                                        "projectID": "prj_1",
                                        "projectCanonical": d2,
                                        "location": { "directory": d2 },
                                        "source": body["input"]["source"],
                                        "page": { "digest": "a".repeat(43), "total": 0, "pieces": [] }
                                    }
                                })),
                            )
                        }
                    }),
                )
                .with_state(st);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tokio::spawn(async move {
                    axum::serve(listener, router).await.unwrap();
                });
                addr
            };

        let addr = spawn(dir_str.clone(), st.clone()).await;
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let mut app = crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        );
        app.mission_reads = true;
        let wid = uuid::Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(crate::Workspace {
            id: wid,
            request_id: None,
            path: dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir_str }),
            temporary: None,
        });
        let app = Arc::new(app);
        let read_panel = |source: &'static str| {
            let app = app.clone();
            let id = wid.to_string();
            async move {
                let res = panel(State(app), Path(id), Json(json!({ "source": source }))).await;
                let status = res.status();
                let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap())
            }
        };
        let call = || read_panel("summaries");

        let (summaries, cleanups) = tokio::join!(call(), read_panel("cleanups"));
        assert_eq!(summaries.0, Status::OK);
        assert_eq!(summaries.1["source"], "summaries");
        assert_eq!(cleanups.0, Status::OK);
        assert_eq!(cleanups.1["source"], "cleanups");
        assert_eq!(st.lock().unwrap().location_calls, 1, "concurrent reads share location readiness");
        assert_eq!(st.lock().unwrap().plugin_calls, 1, "concurrent reads share plugin readiness");

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        st.lock().unwrap().hold_rpc = Some((entered.clone(), release.clone()));
        let panel_read = call();
        tokio::pin!(panel_read);
        tokio::select! {
            entry = tokio::time::timeout(Duration::from_secs(5), entered.notified()) => {
                entry.expect("compact panel request must reach the RPC");
            }
            _ = &mut panel_read => panic!("panel read settled before its RPC was released"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(11)).await;
        tokio::time::resume();
        release.notify_one();
        let (s1, b1) = panel_read.await;
        let (s2, b2) = call().await;
        assert_eq!(s1, Status::OK);
        assert_eq!(b1["available"], true);
        assert_eq!(s2, Status::OK);
        assert_eq!(b2["available"], true);
        assert_eq!(st.lock().unwrap().location_calls, 1, "second read reuses cached location");
        assert_eq!(st.lock().unwrap().plugin_calls, 1, "second read reuses cached plugin inventory");

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        st.lock().unwrap().hold_rpc = Some((entered.clone(), release.clone()));
        let snapshot = read(app.clone(), wid.to_string(), "snapshot", json!({"missionID":"msn_target"}), 64 * 1024);
        tokio::pin!(snapshot);
        tokio::select! {
            entry = tokio::time::timeout(Duration::from_secs(5), entered.notified()) => { entry.unwrap(); }
            _ = &mut snapshot => panic!("snapshot settled before reaching native OpenCode"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(11)).await;
        tokio::time::resume();
        release.notify_one();
        let body = axum::body::to_bytes(snapshot.await.into_body(), 4096).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["available"], false);
        // The expired RPC forgets readiness; rebuild it before testing a confirmed plugin failure.
        assert_eq!(call().await.1["available"], true);
        let (plugin_calls, location_calls) = {
            let g = st.lock().unwrap();
            (g.plugin_calls, g.location_calls)
        };

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        {
            let mut g = st.lock().unwrap();
            g.rpc_fail = true;
            g.plugin_status = "failed".into();
            g.hold_plugin = Some((entered.clone(), release.clone()));
        }
        let failed_read = call();
        tokio::pin!(failed_read);
        tokio::select! {
            entry = tokio::time::timeout(Duration::from_secs(5), entered.notified()) => entry.unwrap(),
            _ = &mut failed_read => panic!("read settled before the plugin failure check"),
        }
        let queued_read = read_panel("cleanups");
        tokio::pin!(queued_read);
        assert!(futures_util::poll!(&mut queued_read).is_pending());
        tokio::time::pause();
        tokio::time::advance(READ_SLOT_BUDGET + Duration::from_millis(1)).await;
        tokio::time::resume();
        let (status, body) = tokio::time::timeout(Duration::from_secs(2), queued_read).await.unwrap();
        assert_eq!(status, Status::SERVICE_UNAVAILABLE);
        assert_eq!(body["reason"], "read-busy");
        assert_eq!(st.lock().unwrap().location_calls, location_calls);
        release.notify_one();
        let (s3, b3) = failed_read.await;
        assert_eq!(s3, Status::OK);
        assert_eq!(b3, json!({ "available": false, "reason": "plugin-failed", "missions": [] }));
        assert_eq!(
            st.lock().unwrap().plugin_calls,
            plugin_calls + 1,
            "RPC failure evicts cache and rechecks plugin inventory"
        );

        {
            let mut g = st.lock().unwrap();
            g.rpc_fail = false;
            g.plugin_status = "active".into();
        }
        let (_, b4) = call().await;
        assert_eq!(b4["available"], true);
        assert_eq!(st.lock().unwrap().location_calls, location_calls + 1);
        assert_eq!(st.lock().unwrap().plugin_calls, plugin_calls + 2);

        // Endpoint replacement invalidates cached plugin/location resolution.
        let addr2 = spawn(dir_str.clone(), st.clone()).await;
        app.native.replace_test_endpoint(addr2);
        let (_, b5) = call().await;
        assert_eq!(b5["available"], true);
        assert_eq!(st.lock().unwrap().location_calls, location_calls + 2, "new endpoint misses old cache");
        assert_eq!(st.lock().unwrap().plugin_calls, plugin_calls + 3);
    }

    #[tokio::test(start_paused = true)]
    async fn mission_read_deadline_refuses_stalled_work_before_the_panel_client_times_out() {
        let started = tokio::time::Instant::now();
        let outcome = within_read_deadline(std::future::pending()).await;
        assert_eq!(outcome.status(), Status::SERVICE_UNAVAILABLE);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[tokio::test]
    async fn cancelling_a_filesystem_read_keeps_its_slot_until_the_worker_exits() {
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let slot = Arc::new(slots.clone().acquire_owned().await.unwrap());
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let mut wait = Box::pin(read_files(&slot, move || {
            let _ = entered.send(());
            held.recv().unwrap();
        }));
        tokio::select! {
            entry = started => entry.unwrap(),
            _ = &mut wait => panic!("worker ended before the request was cancelled"),
        }
        drop(wait);
        drop(slot);
        assert!(slots.try_acquire().is_err());
        release.send(()).unwrap();
        let _slot = tokio::time::timeout(Duration::from_secs(3), slots.acquire()).await.unwrap().unwrap();
    }

    #[test]
    fn plugin_read_cache_order_stays_bounded_across_forget_expiry_and_refresh_cycles() {
        let cache = PluginReadCache::new();
        let ep = Arc::new(opencode::Endpoint {
            url: reqwest::Url::parse("http://127.0.0.1:1/").unwrap(),
            password: "pw".into(),
            version: String::new(),
            pid: 0,
        });
        let ws_a = PathBuf::from("/ws/a");
        let ws_b = PathBuf::from("/ws/b");

        // Repeated forget + remember and workspace mismatch removals must never leak into `order`.
        for i in 0..500 {
            cache.remember(&ep, "/hot", &ws_a, "original-root", "p", "/hot");
            if i % 2 == 0 {
                cache.forget(&ep, "/hot");
            } else {
                // Mismatched workspace path evicts both `entries` and `order`.
                assert!(cache.get(&ep, "/hot", &ws_b, "original-root").is_none());
            }
        }
        cache.remember(&ep, "/hot", &ws_a, "original-root", "p", "/hot");
        {
            let buckets = cache.buckets.lock().unwrap();
            let bucket = buckets.iter().find(|b| b.matches(&ep)).unwrap();
            assert_eq!(bucket.entries.len(), 1);
            assert_eq!(bucket.order.len(), 1);
        }
        assert_eq!(cache.get(&ep, "/hot", &ws_a, "original-root"), Some(("p".into(), "/hot".into())));
        assert!(cache.get(&ep, "/hot", &ws_a, "replacement-root").is_none());

        // Filling to capacity after refreshing an entry must evict the true oldest, not the refreshed live entry.
        cache.forget(&ep, "/hot");
        for i in 0..MAX_PLUGIN_CACHE_DIRS {
            let dir = format!("/d/{i}");
            cache.remember(&ep, &dir, &ws_a, "original-root", &format!("p_{i}"), &dir);
        }
        // Refresh /d/0 so /d/1 becomes the oldest.
        cache.remember(&ep, "/d/0", &ws_a, "original-root", "p_0_new", "/d/0");
        cache.remember(&ep, "/d/new", &ws_a, "original-root", "p_new", "/d/new");
        {
            let buckets = cache.buckets.lock().unwrap();
            let bucket = buckets.iter().find(|b| b.matches(&ep)).unwrap();
            assert_eq!(bucket.entries.len(), MAX_PLUGIN_CACHE_DIRS);
            assert_eq!(bucket.order.len(), MAX_PLUGIN_CACHE_DIRS);
        }
        assert_eq!(cache.get(&ep, "/d/0", &ws_a, "original-root"), Some(("p_0_new".into(), "/d/0".into())));
        assert!(cache.get(&ep, "/d/1", &ws_a, "original-root").is_none(), "true oldest entry must be evicted");
        assert!(cache.get(&ep, "/d/new", &ws_a, "original-root").is_some());
    }
}
