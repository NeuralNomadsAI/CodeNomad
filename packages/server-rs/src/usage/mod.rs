//! Settings › Stats (`GET /api/workspaces/{id}/service-usage`):
//! bounded aggregate usage for the OpenCode service (default, with display cache in
//! `state.yaml` › `ui.serviceUsage`) or for the workspace root's OpenCode project
//! (`scope=project`, server-resolved, never cached in the global service display cache),
//! with optional on-demand tool totals/detail (`tools=none|summary|detail`).

mod cache;
mod project;
mod query;
#[cfg(test)]
mod tests;
mod validate;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Path, RawQuery, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::{
    App, Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    search::query::number,
};

use query::{StatsScope, ToolMode, parse_read_query, query as parse_query, strict, timezone};

const DAY: u64 = 86_400_000;
const DAY_F64: f64 = DAY as f64;
const MAX_SPAN_DAYS: u64 = 366;
const MAX_EPOCH_MS: u64 = 8_640_000_000_000_000;
const PERIODS: [f64; 4] = [7.0, 30.0, 90.0, 365.0];
/// Leaves headroom under the client's 180 s read timeout so server timeouts surface as `503`.
const STATS_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_STATS_BYTES: usize = 8 * 1024 * 1024;

/// Per-connection keys and the latest-admission order of `ServiceUsage`.
#[derive(Default)]
pub struct Usage {
    connection: Mutex<Option<(Arc<Endpoint>, String)>>,
    identity: Mutex<Option<(Arc<Endpoint>, String)>>,
    order: Mutex<Order>,
}

#[derive(Default)]
struct Order {
    sequence: u64,
    retired: u64,
    /// Insertion-ordered `admissions` map, at most 64 keys.
    admissions: Vec<(String, u64)>,
    pending: usize,
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/workspaces/{id}/service-usage", get(read))
        .route("/api/workspaces/{id}/service-usage/owner", get(owner))
        .route("/api/workspaces/{id}/service-usage/cache", get(cached))
}

enum ReadBodyError {
    TooLarge,
    Transport,
}

pub(super) fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn hash(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    }
}

pub(super) async fn run_guarded<T, F>(
    app: &Shared,
    workspace: &Workspace,
    endpoint: Option<&Arc<Endpoint>>,
    principal: &Principal,
    deadline: Instant,
    fut: F,
) -> Result<T, Error>
where
    F: std::future::Future<Output = T>,
{
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable");
    if let Some(endpoint) = endpoint {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => Err(unavailable()),
            _ = app.wait_workspace_closed(workspace) => Err(crate::not_found()),
            res = timeout_at(deadline, fut) => res.map_err(|_| unavailable()),
        }
    } else {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err(crate::auth_types::unauthorized()),
            _ = app.wait_workspace_closed(workspace) => Err(crate::not_found()),
            res = timeout_at(deadline, fut) => res.map_err(|_| unavailable()),
        }
    }
}

async fn read_body_bounded(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ReadBodyError> {
    if response.content_length().is_some_and(|len| len > max as u64) {
        return Err(ReadBodyError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ReadBodyError::Transport)? {
        if chunk.len() > max.saturating_sub(bytes.len()) {
            return Err(ReadBodyError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) async fn read_native_body(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    response: reqwest::Response,
    max: usize,
    deadline: Instant,
    too_large_error: bool,
) -> Result<Vec<u8>, Error> {
    match run_guarded(app, workspace, Some(endpoint), principal, deadline, read_body_bounded(response, max)).await? {
        Ok(bytes) => Ok(bytes),
        Err(ReadBodyError::TooLarge) if too_large_error => {
            Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Service usage exceeds size limit", "too_large"))
        }
        Err(ReadBodyError::TooLarge) => Err(error(Status::BAD_GATEWAY, "Invalid service usage response")),
        Err(ReadBodyError::Transport) => Err(error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable")),
    }
}

struct Context {
    folder: String,
    created: String,
    location: Value,
    endpoint: Arc<Endpoint>,
}

impl Context {
    async fn open_unscoped(app: &App, id: &str) -> Result<Self, Status> {
        let workspace = app.workspace(id).map_err(|_| Status::NOT_FOUND)?;
        let deadline = Instant::now() + crate::opencode::daemon::TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
        let context = Context::from_parts(&workspace, endpoint);
        context.current_status(app, id)?;
        Ok(context)
    }

    fn from_parts(workspace: &Workspace, endpoint: Arc<Endpoint>) -> Self {
        Self {
            folder: workspace.path.to_string_lossy().into_owned(),
            created: workspace.created_at.clone(),
            location: workspace.location.clone(),
            endpoint,
        }
    }

    /// `assertCurrent` and the unchanged workspace record.
    fn current_status(&self, app: &App, id: &str) -> Result<(), Status> {
        if !app.native.current(&self.endpoint) {
            return Err(Status::SERVICE_UNAVAILABLE);
        }
        let workspace = app.workspace(id).map_err(|_| Status::NOT_FOUND)?;
        if workspace.created_at != self.created
            || workspace.path.to_string_lossy() != self.folder
            || workspace.location != self.location
        {
            return Err(Status::FORBIDDEN);
        }
        Ok(())
    }

    fn current_error(&self, app: &App, id: &str) -> Result<(), Error> {
        match self.current_status(app, id) {
            Ok(()) => Ok(()),
            Err(Status::NOT_FOUND) => Err(crate::not_found()),
            Err(Status::FORBIDDEN) => Err(error(Status::FORBIDDEN, "Workspace connection changed")),
            Err(_) => Err(error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable")),
        }
    }

    fn auth(&self) -> Value {
        json!(["basic", "opencode", self.endpoint.password])
    }

    /// `ownerKey`: path style, host, opened folder and the channel's credentials, digested.
    fn owner(&self) -> String {
        let style = if cfg!(windows) { "win32" } else { "posix" };
        hash(&json!([style, format!("host:{}", platform()), self.folder, self.auth()]))
    }

    fn connection(&self, app: &App) -> String {
        let mut slot = app.usage.connection.lock().unwrap();
        match &*slot {
            Some((endpoint, key)) if Arc::ptr_eq(endpoint, &self.endpoint) => key.clone(),
            _ => {
                let key = Uuid::new_v4().to_string();
                *slot = Some((self.endpoint.clone(), key.clone()));
                key
            }
        }
    }

    fn known_identity(&self, app: &App) -> Option<String> {
        let slot = app.usage.identity.lock().unwrap();
        let (_, value) = slot.as_ref().filter(|(e, _)| Arc::ptr_eq(e, &self.endpoint))?;
        Some(hash(&json!([value, self.folder])))
    }

    /// `identity`: the daemon's discovery root for this channel, kept per connection, then the folder.
    async fn identity(&self, app: &App) -> Result<String, ()> {
        if let Some(known) = self.known_identity(app) {
            return Ok(known);
        }
        let url = self.endpoint.url.join("/api/config").map_err(|_| ())?;
        let response = app
            .native
            .client_for(&self.endpoint)
            .request(Method::GET, url)
            .basic_auth("opencode", Some(&self.endpoint.password))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| ())?
            .error_for_status()
            .map_err(|_| ())?;
        let entries = crate::opencode::read_json(response, 2 * 1024 * 1024).await.map_err(|_| ())?;
        let root = entries
            .as_array()
            .and_then(|e| e.iter().find(|x| x["type"] == "directory"))
            .and_then(|x| x["path"].as_str())
            .filter(|p| std::path::Path::new(p).is_absolute() && !p.contains('\0'))
            .ok_or(())?;
        let root = if cfg!(windows) { root.replace('/', "\\").to_lowercase() } else { root.to_owned() };
        let value = hash(&json!([format!("host:{}", platform()), root, self.auth()]));
        if !app.native.current(&self.endpoint) {
            return Err(());
        }
        *app.usage.identity.lock().unwrap() = Some((self.endpoint.clone(), value));
        self.known_identity(app).ok_or(())
    }
}

async fn owner(State(app): State<Shared>, Path(id): Path<String>) -> Response {
    let Ok(context) = Context::open_unscoped(&app, &id).await else {
        return error(Status::SERVICE_UNAVAILABLE, "Stats display owner unavailable").into_response();
    };
    let mut body = json!({ "owner": context.owner(), "connection": context.connection(&app) });
    if let Some(identity) = context.known_identity(&app) {
        body["identity"] = json!(identity);
    }
    Json(body).into_response()
}

async fn cached(State(app): State<Shared>, Path(id): Path<String>, RawQuery(raw): RawQuery) -> Response {
    let fields = parse_query(raw.as_deref());
    let parsed = strict(&fields, &["timezone", "days"]).and_then(|v| {
        let days = match v[1] {
            None => None,
            Some(text) => Some(number(text)).filter(|d| PERIODS.contains(d)).map(Some)?,
        };
        Some((timezone(v[0])?, days))
    });
    let Some((zone, days)) = parsed else {
        return error(Status::BAD_REQUEST, "Invalid Stats display cache query").into_response();
    };
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "Stats display cache unavailable").into_response();
    let Ok(context) = Context::open_unscoped(&app, &id).await else { return unavailable() };
    let Ok(identity) = context.identity(&app).await else { return unavailable() };
    if context.current_status(&app, &id).is_err() {
        return unavailable();
    }
    let owner = context.owner();
    let (days, snapshot) = cache::get(&app, &identity, &zone, days, &owner);
    let connection = context.connection(&app);
    let mut body = json!({ "days": days, "owner": owner, "identity": identity, "connection": connection });
    if let Some(mut snapshot) = snapshot {
        (snapshot["owner"], snapshot["identity"], snapshot["connection"]) =
            (json!(owner), json!(identity), json!(connection));
        body["snapshot"] = snapshot;
    }
    Json(body).into_response()
}

async fn read(
    State(app): State<Shared>,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    Extension(principal): Extension<Principal>,
) -> Response {
    let response = match read_inner(app, id, raw, principal).await {
        Ok(resp) => resp,
        Err(err) => err.into_response(),
    };
    no_store(response)
}

async fn read_inner(app: Shared, id: String, raw: Option<String>, principal: Principal) -> Result<Response, Error> {
    principal.live()?;
    let parsed = parse_read_query(raw.as_deref())?;
    let order = (!parsed.filtered).then(|| {
        let mut state = app.usage.order.lock().unwrap();
        state.sequence += 1;
        state.sequence
    });
    let workspace = app.workspace(&id)?;
    let deadline = Instant::now() + STATS_TIMEOUT;
    let endpoint = run_guarded(&app, &workspace, None, &principal, deadline, app.native.acquire(deadline))
        .await?
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable"))?;
    let context = Context::from_parts(&workspace, endpoint);
    context.current_error(&app, &id)?;

    let owner = context.owner();
    let (from, to) = if parsed.restore {
        let span = (cache::period(&app, &owner, &parsed.zone) * DAY_F64) as u64;
        let Some(restored_from) = parsed.to.checked_sub(span) else {
            return Err(error(Status::UNPROCESSABLE_ENTITY, "Restored Stats range starts before the supported epoch"));
        };
        (restored_from, parsed.to)
    } else {
        (parsed.from, parsed.to)
    };

    let cache_admission = order.map(|order| {
        let key = json!([owner, parsed.zone]).to_string();
        let days = (to - from) as f64 / DAY_F64;
        let admitted = {
            let mut state = app.usage.order.lock().unwrap();
            let previous = state.admissions.iter().find(|(k, _)| *k == key).map_or(0, |(_, o)| *o);
            let admitted = order > state.retired && order > previous;
            if admitted {
                state.admissions.retain(|(k, _)| *k != key);
                state.admissions.push((key.clone(), order));
                if state.admissions.len() > 64 {
                    let (_, oldest) = state.admissions.remove(0);
                    state.retired = state.retired.max(oldest);
                }
            }
            admitted
        };
        if admitted {
            cache::select(&app, &owner, &parsed.zone, days);
        }
        (order, key, days)
    });

    let resolved_project = if parsed.scope == StatsScope::Project {
        Some(project::resolve_root_project(&app, &workspace, &context.endpoint, &principal, deadline).await?)
    } else {
        None
    };

    let mut url = context
        .endpoint
        .url
        .join("/api/experimental/session/stats")
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("from", &from.to_string());
        pairs.append_pair("to", &to.to_string());
        pairs.append_pair("timezone", &parsed.zone);
        pairs.append_pair("tools", parsed.tools.as_str());
        if let Some(proj) = resolved_project.as_ref() {
            pairs.append_pair("project", &proj.id);
        }
    }
    let request = app
        .native
        .client_for(&context.endpoint)
        .request(Method::GET, url)
        .basic_auth("opencode", Some(&context.endpoint.password));
    let response = match run_guarded(
        &app,
        &workspace,
        Some(&context.endpoint),
        &principal,
        deadline,
        opencode::send_idempotent_with_retry(request),
    )
    .await?
    {
        Ok(resp) => resp,
        Err(err) => {
            app.native.handle_transport_error(&context.endpoint, &err);
            return Err(error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable"));
        }
    };
    let status = response.status();
    if status == Status::PAYLOAD_TOO_LARGE {
        return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Service usage exceeds size limit", "too_large"));
    }
    if matches!(status, Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED | Status::NOT_IMPLEMENTED) {
        return Err(coded_error(
            Status::NOT_IMPLEMENTED,
            "Service usage is not supported by this OpenCode runtime",
            "unsupported",
        ));
    }
    if status != Status::OK {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Service usage unavailable"));
    }

    let bytes =
        read_native_body(&app, &workspace, &context.endpoint, &principal, response, MAX_STATS_BYTES, deadline, true)
            .await?;
    let body: Value =
        serde_json::from_slice(&bytes).map_err(|_| error(Status::BAD_GATEWAY, "Invalid service usage response"))?;
    let raw_stats = body.get("data").ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid service usage response"))?;
    let validated_stats = validate::validate_stats(
        raw_stats,
        Some((from, to)),
        parsed.tools,
        validate::MAX_LIVE_ACTIVITY_DAYS,
        validate::MAX_LIVE_MODELS,
        validate::MAX_LIVE_TOOLS,
    )
    .map_err(|err| match err {
        validate::ValidateError::TooLarge => {
            coded_error(Status::PAYLOAD_TOO_LARGE, "Service usage exceeds size limit", "too_large")
        }
        validate::ValidateError::Invalid => error(Status::BAD_GATEWAY, "Invalid service usage response"),
    })?;

    // Post-I/O TOCTOU revalidation: principal, endpoint, workspace record, and root project ownership.
    principal.live()?;
    context.current_error(&app, &id)?;
    let project_id = if let Some(resolved) = resolved_project {
        let pid = resolved.id.clone();
        project::revalidate_root_project(&app, &workspace, &context.endpoint, &principal, resolved, deadline).await?;
        Some(pid)
    } else {
        None
    };

    let mut snapshot = json!({
        "scope": parsed.scope.as_str(),
        "stats": validated_stats,
        "owner": owner,
        "connection": context.connection(&app),
    });
    if let Some(pid) = project_id {
        snapshot["projectId"] = json!(pid);
    }
    if let Some(identity) = context.known_identity(&app) {
        snapshot["identity"] = json!(identity);
    }

    if let Some((order, key, days)) = cache_admission {
        let start = latest(&app, &key, order) && {
            let mut state = app.usage.order.lock().unwrap();
            let free = state.pending < 32;
            state.pending += usize::from(free);
            free
        };
        if start {
            // Native totals return at once; discovery keeps its own deadline and late fences.
            let (app, id, zone, saved) = (app.clone(), id.clone(), parsed.zone.clone(), snapshot.clone());
            tokio::spawn(async move {
                if let Ok(identity) = context.identity(&app).await
                    && context.current_status(&app, &id).is_ok()
                    && latest(&app, &key, order)
                {
                    cache::set(&app, &identity, &zone, days, &saved);
                }
                app.usage.order.lock().unwrap().pending -= 1;
            });
        }
    }

    Ok(Json(snapshot).into_response())
}

fn latest(app: &App, key: &str, order: u64) -> bool {
    let state = app.usage.order.lock().unwrap();
    order > state.retired && state.admissions.iter().any(|(k, o)| k == key && *o == order)
}
