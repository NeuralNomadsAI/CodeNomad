//! Pending questions and permissions of a workspace, from the native pending-requests plugin.
use axum::{
    Extension, Json,
    extract::{Path as Route, RawQuery, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, atomic::Ordering::Relaxed},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

use crate::{
    App, Error, Shared, Workspace, error,
    opencode::Endpoint,
    unavailable,
    worktrees::{fence, ownership},
};

/// `PENDING_REQUEST_SNAPSHOT_TIMEOUT_MS`, `PENDING_PLUGIN_ACTIVATION_TIMEOUT_MS` and `READINESS_WAIT_MS`.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);
const READINESS_WAIT: Duration = Duration::from_secs(5);
/// Cold Location boot + plugin loading regularly exceeds 5 s on Windows; keep it inside the 30 s route deadline.
const PENDING_PLUGIN_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(15);
/// Short bound for an empty `GET /api/plugin` catalogue (`[]`) while a cold Location activates.
const EMPTY_CATALOGUE_WAIT: Duration = Duration::from_millis(500);
pub const CODENOMAD_PLUGIN: &str = "codenomad";
const MAX_WARM_ENDPOINTS: usize = 16;
const MAX_WARM_BOOTSTRAPS: usize = 128;

struct EndpointWarmState {
    endpoint: Weak<Endpoint>,
    supported: Option<bool>,
    bootstraps: VecDeque<String>,
}

impl EndpointWarmState {
    fn new(endpoint: &Arc<Endpoint>) -> Self {
        Self { endpoint: Arc::downgrade(endpoint), supported: None, bootstraps: VecDeque::new() }
    }

    fn matches(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.endpoint.upgrade().is_some_and(|alive| Arc::ptr_eq(&alive, endpoint))
    }
}

struct WarmBootstrapCache {
    endpoints: Mutex<Vec<EndpointWarmState>>,
}

impl WarmBootstrapCache {
    fn new() -> Self {
        Self { endpoints: Mutex::new(Vec::new()) }
    }

    fn is_warm(&self, endpoint: &Arc<Endpoint>, bootstrap: &str) -> bool {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        guard
            .iter()
            .find(|entry| entry.matches(endpoint))
            .is_some_and(|entry| entry.supported == Some(true) && entry.bootstraps.iter().any(|dir| dir == bootstrap))
    }

    fn mark_supported(&self, endpoint: &Arc<Endpoint>, supported: bool, bootstrap: Option<&str>) {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        let pos = match guard.iter().position(|entry| entry.matches(endpoint)) {
            Some(pos) => pos,
            None => {
                while guard.len() >= MAX_WARM_ENDPOINTS {
                    guard.remove(0);
                }
                guard.push(EndpointWarmState::new(endpoint));
                guard.len() - 1
            }
        };
        let entry = &mut guard[pos];
        entry.supported = Some(supported);
        if !supported {
            entry.bootstraps.clear();
            return;
        }
        let Some(dir) = bootstrap else { return };
        if !entry.bootstraps.iter().any(|existing| existing == dir) {
            while entry.bootstraps.len() >= MAX_WARM_BOOTSTRAPS {
                entry.bootstraps.pop_front();
            }
            entry.bootstraps.push_back(dir.to_owned());
        }
    }

    fn clear_warm(&self, endpoint: &Arc<Endpoint>, bootstrap: &str) {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        if let Some(entry) = guard.iter_mut().find(|entry| entry.matches(endpoint)) {
            entry.bootstraps.retain(|dir| dir != bootstrap);
        }
    }
}

static WARM_BOOTSTRAPS: OnceLock<WarmBootstrapCache> = OnceLock::new();

fn warm_cache() -> &'static WarmBootstrapCache {
    WARM_BOOTSTRAPS.get_or_init(WarmBootstrapCache::new)
}

pub enum PluginWait {
    TimedOut,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PluginPollMode {
    /// Late-provisioned plugins (e.g. `codenomad`) may appear after other plugins
    /// are already active in the Location.
    Provisioned,
    /// Built-in or unprovisioned plugins are absent once the Location reports a settled non-empty
    /// catalogue without them.
    Builtin,
}

fn settled_non_active(status: &str) -> bool {
    matches!(status, "failed" | "disabled" | "inactive" | "unloaded")
}

fn settled_status(status: Option<&str>) -> bool {
    matches!(status, Some("active" | "failed" | "disabled" | "inactive" | "unloaded"))
}

pub(super) async fn await_plugin_with_mode(
    plugin: &str,
    directory: &str,
    deadline: tokio::time::Instant,
    mode: PluginPollMode,
    request: impl Fn() -> Option<reqwest::RequestBuilder>,
) -> Result<(), PluginWait> {
    poll_plugin_until_mode(plugin, directory, deadline.min(tokio::time::Instant::now() + READINESS_WAIT), mode, request)
        .await
}

pub(super) async fn poll_plugin_until_mode(
    plugin: &str,
    directory: &str,
    deadline: tokio::time::Instant,
    mode: PluginPollMode,
    request: impl Fn() -> Option<reqwest::RequestBuilder>,
) -> Result<(), PluginWait> {
    let mut empty_deadline: Option<tokio::time::Instant> = None;
    loop {
        let now = tokio::time::Instant::now();
        let effective_deadline = empty_deadline.map_or(deadline, |limit| deadline.min(limit));
        let left = effective_deadline.saturating_duration_since(now);
        if left.is_zero() {
            return Err(if now >= deadline { PluginWait::TimedOut } else { PluginWait::Failed });
        }
        let listed = request()
            .ok_or(PluginWait::Failed)?
            .query(&[("location[directory]", directory)])
            .timeout(left)
            .send()
            .await;
        let catalogue: Value = match listed {
            Err(e) if e.is_timeout() => {
                return Err(if tokio::time::Instant::now() >= deadline {
                    PluginWait::TimedOut
                } else {
                    PluginWait::Failed
                });
            }
            Err(_) => return Err(PluginWait::Failed),
            Ok(r) if !r.status().is_success() => return Err(PluginWait::Failed),
            Ok(r) => crate::opencode::read_json(r, 1024 * 1024).await.map_err(|_| PluginWait::Failed)?,
        };
        if catalogue["location"]["directory"] != directory {
            return Err(PluginWait::Failed);
        }
        let Some(rows) = catalogue["data"].as_array() else {
            return Err(PluginWait::Failed);
        };
        if let Some(entry) = rows.iter().find(|p| p["id"] == plugin) {
            match entry["state"]["status"].as_str() {
                Some("active") => return Ok(()),
                Some(status) if settled_non_active(status) => return Err(PluginWait::Failed),
                _ => empty_deadline = None,
            }
        } else if mode == PluginPollMode::Builtin {
            if rows.is_empty() {
                empty_deadline.get_or_insert_with(|| tokio::time::Instant::now() + EMPTY_CATALOGUE_WAIT);
            } else if rows.iter().all(|row| settled_status(row["state"]["status"].as_str())) {
                return Err(PluginWait::Failed);
            } else {
                empty_deadline = None;
            }
        }
        let effective_deadline = empty_deadline.map_or(deadline, |limit| deadline.min(limit));
        let remaining = effective_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(if tokio::time::Instant::now() >= deadline {
                PluginWait::TimedOut
            } else {
                PluginWait::Failed
            });
        }
        tokio::time::sleep(Duration::from_millis(50).min(remaining)).await;
    }
}

/// Where one submitted directory stands before the native read (`pending-requests.ts`).
enum Candidate {
    /// Owned: its service directory, deletion-fence key and, off the root, its Git common directory.
    Owned {
        directory: String,
        fence: String,
        common: Option<PathBuf>,
    },
    /// Optional history whose host directory is absent, owned by `fence` (its own or an ancestor's).
    Missing {
        directory: Option<String>,
        fence: String,
        ancestor: bool,
    },
    /// Optional history proven outside the project.
    Outside {
        proof: String,
    },
    Error(&'static str),
}

/// `missingHost`: only a path that does not exist at all.
fn missing(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}
fn real(path: &Path) -> Option<PathBuf> {
    crate::fs_util::paths::canonicalize(path).ok()
}

struct Batch<'a> {
    app: &'a App,
    workspace: &'a Workspace,
    root: String,
    common: tokio::sync::OnceCell<Option<PathBuf>>,
}
impl Batch<'_> {
    async fn workspace_common(&self) -> Option<PathBuf> {
        self.common.get_or_init(|| ownership::common_directory(&self.workspace.path)).await.clone()
    }
    /// `outsideHistory`: an absent direct child of a canonical folder outside the checkout,
    /// or an existing folder of another repository.
    async fn outside(&self, candidate: &str) -> Result<Option<String>, ()> {
        if !crate::fs_util::paths::admits_for(&self.app.scope, &self.workspace.path, candidate)
            || crate::bench::checked_fixture_path(Path::new(candidate)).is_err()
        {
            return Ok(None);
        }
        if missing(candidate) {
            let root = real(&self.workspace.path).ok_or(())?;
            if ownership::within(&root, Path::new(candidate)) {
                return Ok(None);
            }
            let parent = Path::new(candidate).parent().ok_or(())?;
            return Ok((real(parent).as_deref() == Some(parent))
                .then(|| format!("missing\0{candidate}\0{}", parent.display())));
        }
        let common = ownership::common_directory(Path::new(candidate)).await.ok_or(())?;
        if Some(&common) == self.workspace_common().await.as_ref() {
            return Ok(None);
        }
        Ok(Some(format!("foreign\0{}\0{}", real(Path::new(candidate)).ok_or(())?.display(), common.display())))
    }
    /// `ownedMissingAncestor`: the nearest existing ancestor, owned canonically and of this repository.
    async fn owned_ancestor(&self, candidate: &str) -> Option<String> {
        let mut ancestor = PathBuf::from(candidate);
        for _ in 0..64 {
            crate::bench::checked_fixture_path(&ancestor).ok()?;
            if !missing(&ancestor.to_string_lossy()) {
                let owned =
                    ownership::resolve_registered(self.app, self.workspace, &ancestor.to_string_lossy()).await?;
                let fence = fence::identity(&owned.checkout);
                let common = self.workspace_common().await?;
                if fence::is_blocked(&fence)
                    || !real(&ancestor).is_some_and(|dir| Some(dir) == real(Path::new(&owned.directory)))
                    || ownership::common_directory(&ancestor).await.as_ref() != Some(&common)
                {
                    return None;
                }
                return Some(fence);
            }
            ancestor = ancestor.parent()?.to_path_buf();
        }
        None
    }
    async fn classify(&self, candidate: &str, optional: bool) -> Candidate {
        if !crate::fs_util::paths::admits_for(&self.app.scope, &self.workspace.path, candidate)
            || crate::bench::checked_fixture_path(Path::new(candidate)).is_err()
        {
            return Candidate::Error(if optional { "unverified" } else { "not-owned" });
        }
        let Some(owned) = ownership::resolve_registered(self.app, self.workspace, candidate).await else {
            if !optional {
                return Candidate::Error("not-owned");
            }
            let ancestor = if Path::new(candidate).is_absolute() && missing(candidate) {
                self.owned_ancestor(candidate).await
            } else {
                None
            };
            return match ancestor {
                Some(fence) => Candidate::Missing { directory: None, fence, ancestor: true },
                None => match self.outside(candidate).await {
                    Ok(Some(proof)) => Candidate::Outside { proof },
                    Ok(None) if !missing(candidate) => Candidate::Error("not-owned"),
                    _ => Candidate::Error("unverified"),
                },
            };
        };
        let fence = fence::identity(&owned.checkout);
        if fence::is_blocked(&fence) {
            return Candidate::Error("deleting");
        }
        let root = owned.directory == self.root;
        if !root && missing(&owned.directory) {
            return match optional {
                true => Candidate::Missing { directory: Some(owned.directory), fence, ancestor: false },
                false => Candidate::Error("missing"),
            };
        }
        let common = if root { None } else { ownership::common_directory(Path::new(&owned.directory)).await };
        if !root && common.is_none() {
            return Candidate::Error("unverified");
        }
        Candidate::Owned { directory: owned.directory, fence, common }
    }
    /// `revalidateCandidates`: each admitted or excluded directory still stands as it was read.
    async fn still(&self, submitted: &str, candidate: &Candidate) -> bool {
        if crate::bench::checked_fixture_path(Path::new(submitted)).is_err() {
            return false;
        }
        let owned = || ownership::resolve_registered(self.app, self.workspace, submitted);
        match candidate {
            Candidate::Owned { directory, fence, common } => {
                !fence::is_blocked(fence)
                    && owned()
                        .await
                        .is_some_and(|o| &o.directory == directory && fence::identity(&o.checkout) == *fence)
                    && (*directory == self.root || ownership::common_directory(Path::new(directory)).await == *common)
            }
            Candidate::Missing { directory, fence, ancestor } => {
                !fence::is_blocked(fence)
                    && match (owned().await, directory) {
                        (None, None) => true,
                        (Some(o), Some(d)) => &o.directory == d && fence::identity(&o.checkout) == *fence,
                        _ => false,
                    }
                    && missing(directory.as_deref().unwrap_or(submitted))
                    && (!ancestor || self.owned_ancestor(submitted).await.as_ref() == Some(fence))
            }
            Candidate::Outside { proof } => {
                owned().await.is_none() && self.outside(submitted).await.ok().flatten().as_ref() == Some(proof)
            }
            Candidate::Error(_) => true,
        }
    }
    fn deleting(candidate: &Candidate) -> bool {
        Self::fence(candidate).is_some_and(fence::is_blocked)
    }
    fn fence(candidate: &Candidate) -> Option<&str> {
        match candidate {
            Candidate::Owned { fence, .. } | Candidate::Missing { fence, .. } => Some(fence),
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Refusal {
    Unavailable,
    Timeout,
}
fn refused(kind: Refusal) -> Error {
    let body = match kind {
        Refusal::Unavailable => json!({"error": "Pending requests unavailable; retain existing queues"}),
        Refusal::Timeout => json!({"error": "Pending requests unavailable; retain existing queues", "code": "timeout"}),
    };
    (Status::SERVICE_UNAVAILABLE, Json(body))
}

/// `GET /api/workspaces/:id/pending-requests?directories=…[&optionalDirectories=…]`: the pending
/// permissions and Forms of each owned directory, through the pruning plugin's snapshot RPC.
pub async fn snapshot(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(query): RawQuery,
    Extension(shutdown): Extension<CancellationToken>,
) -> Response {
    // A read waiting for plugin readiness outlives the desktop host's shutdown grace.
    let mut response = tokio::select! {
        biased;
        _ = shutdown.cancelled() => Err(error(Status::SERVICE_UNAVAILABLE, "Server is shutting down")),
        result = snapshot_response(app, id, query) => result,
    }
    .into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    response
}

async fn snapshot_response(app: Shared, id: String, query: Option<String>) -> Result<Response, Error> {
    let mut parsed = app.native.url();
    parsed.set_query(query.as_deref());
    let items: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
    let list = |key: &str| items.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect::<Vec<_>>();
    let (directories, optional) = (list("directories"), list("optionalDirectories"));
    if directories.is_empty()
        || directories.len() > 64
        || optional.len() > 64
        || items.iter().any(|(k, v)| {
            !matches!(k.as_str(), "directories" | "optionalDirectories") || !(1..=4096).contains(&v.chars().count())
        })
    {
        return Err(error(Status::BAD_REQUEST, "Invalid pending request directories"));
    }
    let workspace = app.workspace(&id)?;
    let mut submitted: Vec<String> = Vec::new();
    for d in directories {
        if !submitted.contains(&d) {
            submitted.push(d);
        }
    }
    if optional.iter().any(|d| !submitted.contains(d)) {
        return Err(error(Status::BAD_REQUEST, "Invalid optional pending request directories"));
    }
    if submitted.iter().any(|directory| crate::bench::checked_fixture_path(Path::new(directory)).is_err()) {
        return Err(error(Status::FORBIDDEN, "Pending request directory is outside the private fixture root"));
    }
    if !crate::worktrees::exact_root_supported(&app, &workspace).await? {
        return Ok(unavailable());
    }
    let deadline = tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
    match tokio::time::timeout_at(deadline, read(&app, &id, &workspace, &submitted, &optional, deadline)).await {
        Ok(Ok(body)) => Ok(Json(body).into_response()),
        Ok(Err(Ok(response))) => Ok(response),
        Ok(Err(Err(kind))) => Err(refused(kind)),
        Err(_) => Err(refused(Refusal::Timeout)),
    }
}

/// The checked read; `Err(Ok)` is a refusal with its own body, `Err(Err)` a 503.
async fn read(
    app: &App,
    id: &str,
    workspace: &Workspace,
    submitted: &[String],
    optional: &[String],
    deadline: tokio::time::Instant,
) -> Result<Value, Result<Response, Refusal>> {
    let bootstrap = workspace.location["directory"].as_str().ok_or(Err(Refusal::Unavailable))?.to_owned();
    let placement = same_file::Handle::from_path(&workspace.path).map_err(|_| Err(Refusal::Unavailable))?;
    let root = ownership::resolve_registered(app, workspace, &workspace.path.to_string_lossy())
        .await
        .ok_or(Err(Refusal::Unavailable))?;
    let root_fence = fence::identity(&root.checkout);
    let root_display = fence::capture_display(&root_fence);
    let batch = Batch { app, workspace, root: root.directory.clone(), common: Default::default() };
    let assert_origin = || async {
        if !Path::new(&bootstrap).is_absolute()
            || ownership::resolve_registered(app, workspace, &bootstrap).await.map(|o| o.directory)
                != Some(root.directory.clone())
        {
            return Err(Err(Refusal::Unavailable));
        }
        Ok(())
    };
    assert_origin().await?;
    let endpoint = app.native.endpoint().ok_or(Err(Refusal::Unavailable))?;
    let current = || {
        if !app.native.endpoint().is_some_and(|now| std::sync::Arc::ptr_eq(&now, &endpoint)) {
            return false;
        }
        app.workspace(id).is_ok_and(|w| {
            w.id == workspace.id
                && w.path == workspace.path
                && w.location["directory"] == bootstrap.as_str()
                && same_file::Handle::from_path(&w.path).is_ok_and(|h| h == placement)
        }) && root_display.load(Relaxed)
            && !fence::is_blocked(&root_fence)
    };
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    let mut candidates = Vec::new();
    for directory in submitted {
        candidates.push((directory.clone(), batch.classify(directory, optional.contains(directory)).await));
    }
    let displays: Vec<_> = candidates.iter().map(|(_, c)| Batch::fence(c).map(fence::capture_display)).collect();
    let mut reported: Vec<Value> = Vec::new();
    for (directory, candidate) in &candidates {
        match candidate {
            Candidate::Error(reason) => {
                reported.push(json!({"directory": directory, "status": "error", "reason": reason}))
            }
            Candidate::Missing { .. } | Candidate::Outside { .. } => {
                reported.push(json!({"directory": directory, "status": "excluded"}))
            }
            Candidate::Owned { .. } => {}
        }
    }
    let resolved: Vec<&(String, Candidate)> =
        candidates.iter().filter(|(_, c)| matches!(c, Candidate::Owned { .. })).collect();
    let forbidden_response = |directories: Vec<Value>| {
        Ok((
            Status::FORBIDDEN,
            Json(json!({"error": "Directory does not belong to workspace", "directories": directories})),
        )
            .into_response())
    };
    if resolved.is_empty() && reported.iter().any(|d| d["status"] != "excluded") {
        return Err(forbidden_response(reported));
    }
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    let revalidate = || async {
        let mut failed: Vec<(String, &'static str)> = Vec::new();
        for ((directory, candidate), display) in candidates.iter().zip(&displays) {
            let still = batch.still(directory, candidate).await;
            let deleting = Batch::deleting(candidate) || display.as_ref().is_some_and(|live| !live.load(Relaxed));
            if !still || deleting {
                failed.push((directory.clone(), if deleting { "deleting" } else { "changed" }));
            }
        }
        failed
    };
    let with_failures = |reported: &[Value], failed: &[(String, &str)]| {
        let mut out: Vec<Value> =
            reported.iter().filter(|d| !failed.iter().any(|(f, _)| d["directory"] == f.as_str())).cloned().collect();
        out.extend(failed.iter().map(|(d, reason)| json!({"directory": d, "status": "error", "reason": reason})));
        out
    };
    let select_expected = |failed: &[(String, &str)]| -> Result<Vec<String>, Result<Response, Refusal>> {
        let admitted: Vec<&String> = resolved
            .iter()
            .filter(|(d, _)| !failed.iter().any(|(f, _)| f == d))
            .map(|(_, c)| match c {
                Candidate::Owned { directory, .. } => directory,
                _ => unreachable!(),
            })
            .collect();
        if admitted.is_empty() && !failed.is_empty() {
            return Err(forbidden_response(with_failures(&reported, failed)));
        }
        let mut expected: Vec<String> = Vec::new();
        for directory in if admitted.is_empty() { vec![&root.directory] } else { admitted } {
            if !expected.contains(directory) {
                expected.push(directory.clone());
            }
        }
        Ok(expected)
    };
    let plugin_url = endpoint.url.join("/api/plugin").map_err(|_| Err(Refusal::Unavailable))?;
    let activate_bootstrap = || async {
        let mode = if crate::extensions::lifecycle::provisioning_active(&endpoint) {
            PluginPollMode::Provisioned
        } else {
            PluginPollMode::Builtin
        };
        match poll_plugin_until_mode(
            CODENOMAD_PLUGIN,
            &bootstrap,
            deadline.min(tokio::time::Instant::now() + PENDING_PLUGIN_ACTIVATION_TIMEOUT),
            mode,
            || {
                current()
                    .then(|| app.native.client.get(plugin_url.clone()).basic_auth("opencode", Some(&endpoint.password)))
            },
        )
        .await
        {
            Ok(()) => {}
            Err(PluginWait::TimedOut) => return Err(Err(Refusal::Timeout)),
            Err(PluginWait::Failed) => return Err(Err(Refusal::Unavailable)),
        }
        assert_origin().await?;
        let failed = revalidate().await;
        if !current() {
            return Err(Err(Refusal::Unavailable));
        }
        Ok((select_expected(&failed)?, failed))
    };

    let activated = !warm_cache().is_warm(&endpoint, &bootstrap);
    let (mut expected, mut activation_failed) =
        if activated { activate_bootstrap().await? } else { (select_expected(&[])?, Vec::new()) };

    let fetch_snapshot = |dirs: &[String]| {
        let payload = json!({"directories": dirs});
        let current = &current;
        let bootstrap = &bootstrap;
        let endpoint = &endpoint;
        async move {
            if !current() {
                return Err(Err(Refusal::Unavailable));
            }
            let response = app
                .native
                .rpc(endpoint, "codenomad.pending-requests/snapshot", bootstrap, &payload)
                .timeout(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .send()
                .await
                .map_err(|e| Err(if e.is_timeout() { Refusal::Timeout } else { Refusal::Unavailable }))?;
            if !current() {
                return Err(Err(Refusal::Unavailable));
            }
            Ok(response)
        }
    };
    let is_absent_rpc = |response: reqwest::Response| async {
        let status = response.status();
        if status == Status::BAD_REQUEST {
            let data: Option<Value> = crate::opencode::read_json(response, 64 * 1024).await.ok();
            let absent = data.is_some_and(|d| crate::opencode::native_rpc_absent(&d, status));
            return Ok(Err(absent));
        }
        Ok(Ok(response))
    };

    let response = fetch_snapshot(&expected).await?;
    let response = match is_absent_rpc(response).await? {
        Ok(ok) => ok,
        Err(false) => return Err(Err(Refusal::Unavailable)),
        Err(true) => {
            let retried = if !activated {
                // A previously warm bootstrap may have been evicted while idle; activate once and retry.
                warm_cache().clear_warm(&endpoint, &bootstrap);
                let (next_expected, next_failed) = activate_bootstrap().await?;
                expected = next_expected;
                activation_failed = next_failed;
                let retried = fetch_snapshot(&expected).await?;
                match is_absent_rpc(retried).await? {
                    Ok(ok) => Some(ok),
                    Err(false) => return Err(Err(Refusal::Unavailable)),
                    Err(true) => None,
                }
            } else {
                None
            };
            match retried {
                Some(ok) => ok,
                None => {
                    assert_origin().await?;
                    if !current() || !crate::worktrees::exact_root_supported(app, workspace).await.unwrap_or(false) {
                        return Err(Err(Refusal::Unavailable));
                    }
                    warm_cache().mark_supported(&endpoint, false, None);
                    return Ok(json!({"supported": false}));
                }
            }
        }
    };
    let status = response.status();
    if !status.is_success() {
        return Err(Err(Refusal::Unavailable));
    }
    let body = crate::opencode::read_json(response, 4 * 1024 * 1024)
        .await
        .ok()
        .filter(crate::sessions::history::pending_valid)
        .ok_or(Err(Refusal::Unavailable))?;
    let native = &body["output"];
    let data = native["data"].as_array().ok_or(Err(Refusal::Unavailable))?;
    let covered: Vec<&str> = data.iter().filter_map(|e| e["directory"].as_str()).collect();
    let mut distinct = covered.clone();
    distinct.sort();
    distinct.dedup();
    if covered.len() != expected.len()
        || distinct.len() != expected.len()
        || covered.iter().any(|d| !expected.iter().any(|e| e == d))
        || data.iter().map(|e| e["locations"].as_array().map_or(0, Vec::len)).sum::<usize>() > 64
    {
        return Err(Err(Refusal::Unavailable));
    }
    let mut placement_failed: Vec<(String, &'static str)> = Vec::new();
    let mut ok: Vec<Value> = Vec::new();
    for entry in data {
        let directory = entry["directory"].as_str().unwrap_or_default();
        let snapshots = entry["locations"].as_array().ok_or(Err(Refusal::Unavailable))?;
        let seen: std::collections::HashSet<_> = snapshots
            .iter()
            .map(|s| (s["location"]["directory"].as_str(), s["location"]["workspaceID"].as_str()))
            .collect();
        let count = |key: &str| snapshots.iter().map(|s| s[key].as_array().map_or(0, Vec::len)).sum::<usize>();
        if seen.len() != snapshots.len() || count("permissions") > 1024 || count("forms") > 1024 {
            return Err(Err(Refusal::Unavailable));
        }
        let mut locations = Vec::new();
        let mut rejected = None;
        for snapshot in snapshots {
            let at = snapshot["location"]["directory"].as_str().unwrap_or_default();
            let owned = snapshot["location"].get("workspaceID").is_none()
                && Path::new(at).is_absolute()
                && ownership::resolve_registered(app, workspace, at).await.is_some_and(|o| o.directory == directory);
            if !owned {
                rejected = Some("not-owned");
                break;
            }
            locations.push(json!({"location": {"directory": at}, "permissions": snapshot["permissions"], "forms": snapshot["forms"]}));
        }
        if locations.is_empty() && rejected.is_none() {
            locations.push(json!({"location": {"directory": directory}, "permissions": [], "forms": []}));
        }
        for (submitted, candidate) in &resolved {
            if matches!(candidate, Candidate::Owned { directory: d, .. } if d == directory) {
                match rejected {
                    Some(reason) => placement_failed.push((submitted.clone(), reason)),
                    None => ok.push(json!({"directory": submitted, "status": "ok", "locations": locations})),
                }
            }
        }
    }
    let origin = native["originDirectory"].as_str().unwrap_or_default();
    if !Path::new(origin).is_absolute()
        || ownership::resolve_registered(app, workspace, origin).await.map(|o| o.directory)
            != Some(root.directory.clone())
    {
        return Err(Err(Refusal::Unavailable));
    }
    let mut failed = revalidate().await;
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    for (directory, reason) in activation_failed {
        if !failed.iter().any(|(f, _)| *f == directory) {
            failed.push((directory, reason));
        }
    }
    if placement_failed.is_empty() && failed.is_empty() {
        warm_cache().mark_supported(&endpoint, true, Some(&bootstrap));
    }
    for (directory, reason) in placement_failed {
        if !failed.iter().any(|(f, _)| *f == directory) {
            failed.push((directory, reason));
        }
    }
    reported.extend(ok);
    Ok(json!({"supported": true, "directories": with_failures(&reported, &failed)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_timeout_is_15s_inside_30s_snapshot_deadline() {
        assert_eq!(PENDING_PLUGIN_ACTIVATION_TIMEOUT, Duration::from_secs(15));
        assert_eq!(SNAPSHOT_TIMEOUT, Duration::from_secs(30));
        assert!(PENDING_PLUGIN_ACTIVATION_TIMEOUT < SNAPSHOT_TIMEOUT);
    }

    #[tokio::test]
    async fn warm_bootstrap_skips_plugin_poll_and_reactivates_once_on_rpc_unavailable() {
        use axum::{
            Router,
            extract::State as AxState,
            routing::{get, post},
        };

        #[derive(Default)]
        struct FakePending {
            plugin_calls: usize,
            snapshot_calls: usize,
            fail_once: bool,
            fail_always: bool,
        }

        let dir = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-warm-1807")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let st = Arc::new(Mutex::new(FakePending::default()));

        let d_plugin = dir_str.clone();
        let d_snap = dir_str.clone();
        let router = Router::new()
            .route(
                "/api/plugin",
                get(move |AxState(st): AxState<Arc<Mutex<FakePending>>>| {
                    let d = d_plugin.clone();
                    async move {
                        st.lock().unwrap().plugin_calls += 1;
                        Json(json!({
                            "location": { "directory": d },
                            "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                        }))
                    }
                }),
            )
            .route(
                "/api/rpc/codenomad.pending-requests/snapshot",
                post(move |AxState(st): AxState<Arc<Mutex<FakePending>>>| {
                    let d = d_snap.clone();
                    async move {
                        let mut g = st.lock().unwrap();
                        g.snapshot_calls += 1;
                        if g.fail_always {
                            return (
                                Status::BAD_REQUEST,
                                Json(json!({
                                    "_tag": "RpcError",
                                    "type": "rpc.unavailable",
                                    "message": "Missing RPC"
                                })),
                            );
                        }
                        if g.fail_once {
                            g.fail_once = false;
                            return (
                                Status::BAD_REQUEST,
                                Json(json!({
                                    "_tag": "RpcError",
                                    "type": "rpc.unavailable",
                                    "message": "Cold location"
                                })),
                            );
                        }
                        (
                            Status::OK,
                            Json(json!({
                                "output": {
                                    "originDirectory": d,
                                    "data": [{
                                        "directory": d,
                                        "status": "complete",
                                        "locations": [{
                                            "location": { "directory": d },
                                            "permissions": [],
                                            "forms": []
                                        }]
                                    }]
                                }
                            })),
                        )
                    }
                }),
            )
            .with_state(st.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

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
        let app = crate::App::new(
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
        let wid = uuid::Uuid::new_v4();
        let ws = Workspace {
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
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        let app = Arc::new(app);
        let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
        let submitted = vec![dir_str.clone()];

        // 1. Cold call activates plugin and marks bootstrap warm.
        let r1 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(r1["supported"], true);
        assert_eq!(st.lock().unwrap().plugin_calls, 1);

        // 2. Warm call dispatches directly without polling /api/plugin.
        let r2 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(r2["supported"], true);
        assert_eq!(st.lock().unwrap().plugin_calls, 1, "warm bootstrap skips plugin activation");

        // 3. Evicted warm bootstrap (400 rpc.unavailable) re-activates once and retries.
        st.lock().unwrap().fail_once = true;
        let r3 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(r3["supported"], true);
        assert_eq!(st.lock().unwrap().plugin_calls, 2, "evicted warm bootstrap re-activates once");

        // 4. Persistent 400 rpc.unavailable after re-activation returns supported: false and clears warm cache.
        st.lock().unwrap().fail_always = true;
        let r4 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(r4, json!({ "supported": false }));
        assert_eq!(st.lock().unwrap().plugin_calls, 3);
        let ep = app.native.endpoint().unwrap();
        assert!(!warm_cache().is_warm(&ep, &dir_str), "unsupported clears warm cache");
    }

    #[tokio::test]
    async fn stale_closed_workspace_on_rpc_unavailable_does_not_poison_shared_endpoint_warm_cache() {
        use axum::{
            Router,
            extract::State as AxState,
            routing::{get, post},
        };

        struct FakeShared {
            close_wid: Option<uuid::Uuid>,
            app_slot: Option<Arc<App>>,
        }

        let dir_a = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-fence-a")).unwrap();
        let dir_a_str = dir_a.to_string_lossy().into_owned();
        let dir_b = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-fence-b")).unwrap();
        let dir_b_str = dir_b.to_string_lossy().into_owned();
        let st = Arc::new(Mutex::new(FakeShared { close_wid: None, app_slot: None }));

        let router = Router::new()
            .route(
                "/api/plugin",
                get(|axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                    let d = q.get("location[directory]").cloned().unwrap_or_default();
                    Json(json!({
                        "location": { "directory": d },
                        "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                    }))
                }),
            )
            .route(
                "/api/rpc/codenomad.pending-requests/snapshot",
                post({
                    let dir_b_str = dir_b_str.clone();
                    move |AxState(st): AxState<Arc<Mutex<FakeShared>>>,
                          axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                        let dir_b_str = dir_b_str.clone();
                        async move {
                            let d = q.get("location[directory]").cloned().unwrap_or_default();
                            if d == dir_b_str {
                                let g = st.lock().unwrap();
                                if let (Some(wid), Some(app)) = (g.close_wid, &g.app_slot) {
                                    app.inner.lock().unwrap().workspaces.retain(|w| w.id != wid);
                                }
                                return (
                                    Status::BAD_REQUEST,
                                    Json(json!({
                                        "_tag": "RpcError",
                                        "type": "rpc.unavailable",
                                        "message": "Workspace closed"
                                    })),
                                );
                            }
                            (
                                Status::OK,
                                Json(json!({
                                    "output": {
                                        "originDirectory": d,
                                        "data": [{
                                            "directory": d,
                                            "status": "complete",
                                            "locations": [{
                                                "location": { "directory": d },
                                                "permissions": [],
                                                "forms": []
                                            }]
                                        }]
                                    }
                                })),
                            )
                        }
                    }
                }),
            )
            .with_state(st.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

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
            dir_a.join("config.yaml").to_str().unwrap(),
        ));
        let scope_root = dir_a.parent().unwrap().to_path_buf();
        let app = Arc::new(crate::App::new(
            auth,
            0,
            scope_root.clone(),
            scope_root,
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let wid_a = uuid::Uuid::new_v4();
        let ws_a = Workspace {
            id: wid_a,
            request_id: None,
            path: dir_a.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid_a}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir_a_str }),
            temporary: None,
        };
        let wid_b = uuid::Uuid::new_v4();
        let ws_b = Workspace {
            id: wid_b,
            request_id: None,
            path: dir_b.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid_b}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir_b_str }),
            temporary: None,
        };
        {
            let mut inner = app.inner.lock().unwrap();
            inner.workspaces.push(ws_a.clone());
            inner.workspaces.push(ws_b.clone());
        }
        {
            let mut g = st.lock().unwrap();
            g.close_wid = Some(wid_b);
            g.app_slot = Some(app.clone());
        }
        let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
        let ep = app.native.endpoint().unwrap();

        // Warm workspace A on the shared endpoint.
        let ok =
            read(&app, &wid_a.to_string(), &ws_a, std::slice::from_ref(&dir_a_str), &[], deadline()).await.unwrap();
        assert_eq!(ok["supported"], true);
        assert!(warm_cache().is_warm(&ep, &dir_a_str));

        // Workspace B closes mid-400 rpc.unavailable -> fails closed without poisoning A's warm cache.
        let closed = read(&app, &wid_b.to_string(), &ws_b, std::slice::from_ref(&dir_b_str), &[], deadline()).await;
        assert!(matches!(closed, Err(Err(Refusal::Unavailable))));
        assert!(
            warm_cache().is_warm(&ep, &dir_a_str),
            "stale/closed workspace must not poison shared endpoint warm_cache"
        );
    }

    #[tokio::test]
    async fn activate_bootstrap_aborts_on_endpoint_switch_without_polling_replacement() {
        use axum::{Router, extract::State as AxState, routing::get};

        let dir = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-pin-1807")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let replacement_polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let replacement_router = Router::new()
            .route(
                "/api/plugin",
                get(|AxState(cnt): AxState<Arc<std::sync::atomic::AtomicUsize>>| async move {
                    cnt.fetch_add(1, Relaxed);
                    Json(json!({ "location": { "directory": "" }, "data": [] }))
                }),
            )
            .with_state(replacement_polls.clone());
        let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = l2.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(l2, replacement_router).await.unwrap();
        });

        let app_slot: Arc<Mutex<Option<Arc<App>>>> = Arc::new(Mutex::new(None));
        let d1 = dir_str.clone();
        let primary_router = Router::new().route(
            "/api/plugin",
            get({
                let app_slot = app_slot.clone();
                move || {
                    let d1 = d1.clone();
                    let app_slot = app_slot.clone();
                    async move {
                        if let Some(app) = app_slot.lock().unwrap().as_ref() {
                            app.native.replace_test_endpoint(addr2);
                        }
                        // Return pending status so poll_plugin_until_mode loops to its next iteration.
                        Json(json!({
                            "location": { "directory": d1 },
                            "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "loading" } }]
                        }))
                    }
                }
            }),
        );
        let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = l1.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(l1, primary_router).await.unwrap();
        });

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
        let app = Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr1),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let wid = uuid::Uuid::new_v4();
        let ws = Workspace {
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
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        *app_slot.lock().unwrap() = Some(app.clone());

        let deadline = tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
        let res = read(&app, &wid.to_string(), &ws, std::slice::from_ref(&dir_str), &[], deadline).await;
        assert!(matches!(res, Err(Err(Refusal::Unavailable))));
        assert_eq!(
            replacement_polls.load(Relaxed),
            0,
            "activate_bootstrap must never redirect /api/plugin polls to a replacement endpoint"
        );
    }

    #[tokio::test]
    async fn transient_activation_revalidation_failure_reports_directory_error_and_skips_warm_cache() {
        use axum::{
            Router,
            extract::State as AxState,
            routing::{get, post},
        };

        let base = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-activation-reval")).unwrap();
        let repo = base.join("repo");
        let wt = base.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        assert_eq!(crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap().code, 0);
        assert_eq!(crate::git::run(&repo, &["config", "user.email", "test@example.com"], 4096).await.unwrap().code, 0);
        assert_eq!(crate::git::run(&repo, &["config", "user.name", "Test"], 4096).await.unwrap().code, 0);
        assert_eq!(crate::git::run(&repo, &["commit", "--allow-empty", "-m", "init"], 4096).await.unwrap().code, 0);
        assert_eq!(
            crate::git::run(&repo, &["worktree", "add", "--quiet", wt.to_str().unwrap(), "-b", "wt-branch"], 4096)
                .await
                .unwrap()
                .code,
            0
        );
        let repo = crate::fs_util::paths::canonicalize(&repo).unwrap();
        let wt = crate::fs_util::paths::canonicalize(&wt).unwrap();
        let repo_str = repo.to_string_lossy().into_owned();
        let wt_str = wt.to_string_lossy().into_owned();
        let wt_git = wt.join(".git");
        let wt_git_hidden = wt.join(".git.hidden");

        struct FakeState {
            hide_on_plugin: bool,
            fail_snapshot_once: bool,
            explicit_root: bool,
            snapshot_dirs: Vec<Vec<String>>,
        }
        let st = Arc::new(Mutex::new(FakeState {
            hide_on_plugin: true,
            fail_snapshot_once: false,
            explicit_root: false,
            snapshot_dirs: Vec::new(),
        }));

        let router = Router::new()
            .route(
                "/api/location",
                get({
                    let repo_str = repo_str.clone();
                    move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                        let repo_str = repo_str.clone();
                        let requested = q.get("location[directory]").cloned().unwrap_or_else(|| repo_str.clone());
                        async move {
                            Json(json!({
                                "directory": requested,
                                "project": { "id": "project_test", "directory": repo_str, "canonical": repo_str }
                            }))
                        }
                    }
                }),
            )
            .route(
                "/api/worktree",
                get({
                    let (repo_str, wt_str) = (repo_str.clone(), wt_str.clone());
                    move || {
                        let (repo_str, wt_str) = (repo_str.clone(), wt_str.clone());
                        async move { Json(json!([{ "directory": repo_str }, { "directory": wt_str }])) }
                    }
                }),
            )
            .route("/api/worktree/refresh", post(|| async { Status::NO_CONTENT }))
            .route(
                "/api/plugin",
                get({
                    let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                    move |AxState(st): AxState<Arc<Mutex<FakeState>>>| {
                        let (repo_str, wt_git, wt_git_hidden) =
                            (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                        async move {
                            if st.lock().unwrap().hide_on_plugin && wt_git.exists() {
                                std::fs::rename(&wt_git, &wt_git_hidden).unwrap();
                            }
                            Json(json!({
                                "location": { "directory": repo_str },
                                "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                            }))
                        }
                    }
                }),
            )
            .route(
                "/api/rpc/codenomad.pending-requests/snapshot",
                post({
                    let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                    move |AxState(st): AxState<Arc<Mutex<FakeState>>>, Json(body): Json<Value>| {
                        let (repo_str, wt_git, wt_git_hidden) =
                            (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                        async move {
                            let dirs: Vec<String> = body["input"]["directories"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|v| v.as_str().unwrap().to_owned())
                                .collect();
                            let mut g = st.lock().unwrap();
                            g.snapshot_dirs.push(dirs.clone());
                            if g.fail_snapshot_once {
                                g.fail_snapshot_once = false;
                                return (
                                    Status::BAD_REQUEST,
                                    Json(json!({
                                        "_tag": "RpcError",
                                        "type": "rpc.unavailable",
                                        "message": "Cold location"
                                    })),
                                );
                            }
                            if wt_git_hidden.exists() {
                                std::fs::rename(&wt_git_hidden, &wt_git).unwrap();
                            }
                            let mut data: Vec<Value> = dirs
                                .iter()
                                .map(|d| {
                                    json!({
                                        "directory": d,
                                        "status": "complete",
                                        "locations": [{
                                            "location": { "directory": d },
                                            "permissions": [],
                                            "forms": []
                                        }]
                                    })
                                })
                                .collect();
                            if g.explicit_root {
                                let root = data.iter_mut().find(|row| row["directory"] == repo_str).unwrap();
                                root["locations"].as_array_mut().unwrap().push(json!({
                                    "location": { "directory": repo_str, "workspaceID": "wrk_fixture" },
                                    "permissions": [], "forms": []
                                }));
                            }
                            let body = json!({ "output": { "originDirectory": repo_str, "data": data } });
                            assert!(crate::sessions::history::pending_valid(&body));
                            (Status::OK, Json(body))
                        }
                    }
                }),
            )
            .with_state(st.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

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
            base.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(crate::App::new(
            auth,
            0,
            base.clone(),
            base.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let wid = uuid::Uuid::new_v4();
        let ws = Workspace {
            id: wid,
            request_id: None,
            path: repo.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": repo_str }),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        let ep = app.native.endpoint().unwrap();
        let submitted = vec![repo_str.clone(), wt_str.clone()];
        let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;

        // 1. Cold activation: wt fails activate_bootstrap revalidate, then recovers before final revalidate.
        let cold = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(cold["supported"], true);
        let cold_dirs = cold["directories"].as_array().unwrap();
        assert_eq!(cold_dirs.len(), 2, "submitted worktree must not be dropped: {cold}");
        assert!(cold_dirs.iter().any(|d| d["directory"] == repo_str && d["status"] == "ok"));
        assert!(
            cold_dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "error" && d["reason"] == "changed"),
            "transient activation failure must be reported as error: {cold}"
        );
        assert!(!warm_cache().is_warm(&ep, &repo_str), "incomplete activation must not warm bootstrap cache");

        // 2. Warm bootstrap succeeds cleanly when nothing fails, warming the cache.
        st.lock().unwrap().hide_on_plugin = false;
        let warm = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(warm["supported"], true);
        assert!(warm_cache().is_warm(&ep, &repo_str));

        // 3. Evicted warm bootstrap retries activation; transient failure on retry is also carried forward.
        {
            let mut g = st.lock().unwrap();
            g.hide_on_plugin = true;
            g.fail_snapshot_once = true;
        }
        let retried = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
        assert_eq!(retried["supported"], true);
        let retried_dirs = retried["directories"].as_array().unwrap();
        assert_eq!(retried_dirs.len(), 2, "submitted worktree must not be dropped on retry: {retried}");
        assert!(
            retried_dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "error" && d["reason"] == "changed"),
            "transient retry activation failure must be reported as error: {retried}"
        );
        assert!(!warm_cache().is_warm(&ep, &repo_str), "incomplete retry activation must not warm bootstrap cache");

        // A second native Location at the root must leave the other directory covered.
        {
            let mut g = st.lock().unwrap();
            g.hide_on_plugin = false;
            g.explicit_root = true;
        }
        let mixed = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await;
        let _ = std::fs::remove_dir_all(&base);
        let mixed = mixed.expect("a workspaceID beside a directory-only Location must fail only its directory");
        assert_eq!(mixed["supported"], true);
        let dirs = mixed["directories"].as_array().unwrap();
        assert_eq!(dirs.len(), 2);
        assert!(
            dirs.iter().any(|d| d["directory"] == repo_str && d["status"] == "error" && d["reason"] == "not-owned")
        );
        assert!(dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "ok"));
        assert!(!warm_cache().is_warm(&ep, &repo_str));
    }
}
