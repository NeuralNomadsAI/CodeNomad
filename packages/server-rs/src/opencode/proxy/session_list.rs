//! Session-list proxy authorization, continuation handles (`cn_sl_...`), live Git checks,
//! and response filtering / error sanitization (`packages/server/src/server/session-list-proxy.ts`).
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, LazyLock, Mutex, OnceLock},
    time::Duration,
};

use axum::{
    Json,
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use hmac::{Hmac, Mac};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::request::ParsedRequest;
use super::wait_workspace_closed;
use crate::opencode::{
    Endpoint, PROXY_IDLE, read_json,
    scope::{CursorScope, decode_cursor_token, parse_cursor},
    upstream_error,
};
use crate::{Error, Shared, Workspace, error, not_found};

const CONTINUATION_PREFIX: &str = "cn_sl_";
const MAX_CONTINUATION_HANDLES: usize = 4_096;
const MAX_SESSION_LIST_BYTES: usize = 8 * 1024 * 1024;
const HOST_GIT_CACHE_TTL: Duration = Duration::from_secs(10);
static HOST_GIT_PROBE_SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
static HOST_GIT_CACHE: LazyLock<Arc<HostGitCache>> = LazyLock::new(|| Arc::new(HostGitCache::new(HOST_GIT_CACHE_TTL)));

type HostGitProbeFlight =
    futures_util::future::Shared<futures_util::future::BoxFuture<'static, Option<Result<bool, ()>>>>;

#[derive(Clone, Copy)]
struct HostGitCacheEntry {
    available: bool,
    at: std::time::Instant,
}

struct HostGitCacheState {
    generation: u64,
    next_flight_id: u64,
    entry: Option<HostGitCacheEntry>,
    inflight: Option<(u64, HostGitProbeFlight)>,
}

impl HostGitCacheState {
    fn fresh(&self, ttl: Duration) -> Option<bool> {
        self.entry.filter(|e| e.at.elapsed() < ttl).map(|e| e.available)
    }
}

struct HostGitCache {
    ttl: Duration,
    state: Mutex<HostGitCacheState>,
}

enum HostGitLookup {
    Hit(bool),
    InFlight(HostGitProbeFlight),
}

impl HostGitCache {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            state: Mutex::new(HostGitCacheState { generation: 0, next_flight_id: 0, entry: None, inflight: None }),
        }
    }

    fn generation(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).generation
    }

    fn peek(&self) -> Option<bool> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).fresh(self.ttl)
    }

    fn record_available_if_current(&self, expected_gen: u64) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.generation == expected_gen {
            // A successful rev-parse supersedes any pending git --version probe.
            guard.inflight = None;
            guard.entry = Some(HostGitCacheEntry { available: true, at: std::time::Instant::now() });
        }
    }

    fn invalidate(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.entry = None;
        guard.inflight = None;
    }

    #[cfg(test)]
    fn cached(&self) -> Option<bool> {
        self.peek()
    }

    fn get_or_start<F, Fut>(self: &Arc<Self>, probe: F) -> HostGitLookup
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<bool, ()>> + Send + 'static,
    {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(available) = guard.fresh(self.ttl) {
            return HostGitLookup::Hit(available);
        }
        if let Some((_, existing)) = guard.inflight.as_ref() {
            return HostGitLookup::InFlight(existing.clone());
        }
        use futures_util::FutureExt;
        guard.next_flight_id = guard.next_flight_id.wrapping_add(1);
        let flight_id = guard.next_flight_id;
        let start_gen = guard.generation;
        let cache = Arc::clone(self);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let shared: HostGitProbeFlight = async move { rx.await.unwrap_or(Some(Err(()))) }.boxed().shared();
        struct FlightGuard {
            cache: Arc<HostGitCache>,
            flight_id: u64,
        }
        impl Drop for FlightGuard {
            fn drop(&mut self) {
                let mut guard = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.inflight.as_ref().is_some_and(|(id, _)| *id == self.flight_id) {
                    guard.inflight = None;
                }
            }
        }
        guard.inflight = Some((flight_id, shared.clone()));
        drop(guard);
        let flight_guard = FlightGuard { cache: Arc::clone(&cache), flight_id };

        tokio::spawn(async move {
            let _flight_guard = flight_guard;
            let outcome = probe().await;
            let published = {
                let mut guard = cache.state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation != start_gen {
                    None
                } else if guard.inflight.as_ref().is_some_and(|(id, _)| *id == flight_id) {
                    guard.inflight = None;
                    if let Ok(available) = outcome {
                        guard.entry = Some(HostGitCacheEntry { available, at: std::time::Instant::now() });
                    }
                    Some(outcome)
                } else {
                    guard.fresh(cache.ttl).map(Ok)
                }
            };
            let _ = tx.send(published);
        });
        HostGitLookup::InFlight(shared)
    }
}

/// Immediately clears the cached `host_git_available` probe result (for example when any Git
/// invocation observes `ErrorKind::NotFound`).
pub(crate) fn invalidate_host_git_cache() {
    HOST_GIT_CACHE.invalidate();
}

/// Snapshot the current `HOST_GIT_CACHE` generation before running a Git probe so its completion
/// can populate the cache only if no invalidation occurred in the meantime.
pub(crate) fn host_git_cache_generation() -> u64 {
    HOST_GIT_CACHE.generation()
}

/// Populate `HOST_GIT_CACHE` as available when a Git probe in `worktrees/inventory` succeeded
/// without an intervening invalidation, avoiding a redundant `git --version` spawn.
pub(crate) fn record_host_git_available_if_current(expected_gen: u64) {
    HOST_GIT_CACHE.record_available_if_current(expected_gen);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SessionListFilter {
    pub project_id: String,
    pub requires_git: bool,
    pub directory: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct SessionListContinuation {
    pub workspace_id: Uuid,
    pub native_cursor: String,
    pub filter: SessionListFilter,
}

pub(super) struct ParsedSessionCursor {
    pub scope: CursorScope,
    pub inherited: Option<SessionListContinuation>,
}

pub(super) struct SessionListAuth {
    pub filter: Option<SessionListFilter>,
    pub explicit: bool,
}

struct SessionListContinuationStore {
    key: Option<[u8; 32]>,
    entries: Mutex<VecDeque<(String, SessionListContinuation)>>,
}

impl SessionListContinuationStore {
    fn new() -> Self {
        let mut key = [0u8; 32];
        let key = getrandom::fill(&mut key).ok().map(|()| key);
        Self { key, entries: Mutex::new(VecDeque::new()) }
    }

    fn issue(&self, entry: SessionListContinuation) -> Option<String> {
        let key = self.key.as_ref()?;
        // Stable within this server and scope so inventory readers can detect loops.
        let identity = serde_json::to_string(&json!([
            entry.workspace_id.to_string(),
            entry.filter.project_id,
            entry.filter.directory,
            entry.filter.requires_git,
            entry.native_cursor,
        ]))
        .ok()?;
        let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
        mac.update(identity.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut handle = String::with_capacity(CONTINUATION_PREFIX.len() + 32);
        handle.push_str(CONTINUATION_PREFIX);
        for b in &bytes[..16] {
            use std::fmt::Write;
            let _ = write!(&mut handle, "{b:02x}");
        }
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|(k, _)| k == &handle) {
            guard.remove(pos);
        }
        if guard.len() >= MAX_CONTINUATION_HANDLES {
            guard.pop_front();
        }
        guard.push_back((handle.clone(), entry));
        Some(handle)
    }

    fn read(&self, handle: &str, workspace_id: Uuid) -> Option<SessionListContinuation> {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let pos = guard.iter().position(|(k, _)| k == handle)?;
        if guard[pos].1.workspace_id != workspace_id {
            return None;
        }
        let (key, entry) = guard.remove(pos)?;
        guard.push_back((key, entry.clone()));
        Some(entry)
    }
}

fn continuations() -> &'static SessionListContinuationStore {
    static STORE: OnceLock<SessionListContinuationStore> = OnceLock::new();
    STORE.get_or_init(SessionListContinuationStore::new)
}

pub(super) fn invalid() -> Error {
    error(Status::BAD_REQUEST, "Session list does not belong to workspace")
}

pub(super) fn foreign() -> Error {
    error(Status::FORBIDDEN, "Session list does not belong to workspace")
}

pub(super) fn allow_global_directory_session_list(
    project_id: &str,
    seen_literal_directory: bool,
    subpath: Option<&str>,
    has_cursor: bool,
) -> bool {
    project_id == "global" && seen_literal_directory && subpath.is_none() && !has_cursor
}

pub(super) struct PreparedSessionIntake {
    pub cursor: Option<ParsedSessionCursor>,
    pub git_available: Option<bool>,
}

/// Runs before location admission on `GET /api/session`: decodes `cn_sl_` or native
/// cursors (stripping caller-supplied selectors), validates non-cursor query shape
/// and statically forbidden `project` forms before probing Git or warming worktree
/// admission, and enforces live Git availability for non-exact-root directory
/// selectors so cold-cache `MissingGit` returns 403 rather than 502.
pub(super) async fn prepare_intake(app: &Shared, req: &mut ParsedRequest) -> Result<PreparedSessionIntake, Error> {
    let pairs: Vec<(String, String)> = req.target.query_pairs().into_owned().collect();
    let mut cursors = pairs.iter().filter(|(k, _)| k == "cursor");
    if let Some((_, raw_cursor)) = cursors.next() {
        if cursors.next().is_some() {
            return Err(invalid());
        }
        let parsed = if raw_cursor.starts_with(CONTINUATION_PREFIX) {
            let inherited = continuations().read(raw_cursor, req.workspace.id).ok_or_else(foreign)?;
            let scope = decode_cursor_token(&inherited.native_cursor)?;
            let native_cursor = inherited.native_cursor.clone();
            req.target.set_query(None);
            req.target
                .query_pairs_mut()
                .extend_pairs(pairs.iter().filter(|(k, _)| {
                    !matches!(k.as_str(), "directory" | "location[directory]" | "project" | "subpath" | "cursor")
                }))
                .append_pair("cursor", &native_cursor);
            ParsedSessionCursor { scope, inherited: Some(inherited) }
        } else {
            let Some(scope) = parse_cursor(&mut req.target)? else {
                return Err(invalid());
            };
            ParsedSessionCursor { scope, inherited: None }
        };
        // Cursor continuations carry the complete native scope; discard caller-supplied
        // directory selectors before admission so they cannot override or block the cursor.
        req.requested_dirs.clear();
        req.requested = None;
        return Ok(PreparedSessionIntake { cursor: Some(parsed), git_available: None });
    }
    let mut project: Option<&str> = None;
    let mut subpath: Option<&str> = None;
    let mut has_literal_dir = false;
    let mut has_location_dir = false;
    for (key, value) in &pairs {
        match key.as_str() {
            "directory" => has_literal_dir = true,
            "location[directory]" => has_location_dir = true,
            "project" => {
                if value.is_empty() || project.replace(value.as_str()).is_some() {
                    return Err(invalid());
                }
            }
            "subpath" => {
                if !crate::opencode::scope::safe_subpath(value) || subpath.replace(value.as_str()).is_some() {
                    return Err(invalid());
                }
            }
            _ => {}
        }
    }
    if (subpath.is_some() && project.is_none()) || (project.is_none() && has_location_dir) {
        return Err(invalid());
    }
    if let Some(project_id) = project {
        if project_id == "global" {
            if !allow_global_directory_session_list("global", has_literal_dir, subpath, false) {
                return Err(foreign());
            }
        } else if subpath.is_some_and(|p| !matches!(p, "" | ".")) || !crate::opencode::valid_id(project_id) {
            return Err(foreign());
        }
    }
    if has_literal_dir && has_location_dir {
        return Err(foreign());
    }
    let git_available = if req.requested_dirs.iter().any(|req_dir| !is_exact_root_query_dir(&req.opened, req_dir)) {
        if !host_git_available(app, &req.endpoint, &req.principal, &req.id, &req.workspace).await? {
            return Err(foreign());
        }
        Some(true)
    } else {
        None
    };
    Ok(PreparedSessionIntake { cursor: None, git_available })
}

/// Matches `worktrees::owns_proof`'s Git-free fast path (`dir == opened`).
fn is_exact_root_query_dir(opened: &str, dir: &str) -> bool {
    dir == opened
}

async fn matches_authorized_service_directory(
    app: &Shared,
    workspace: &Workspace,
    opened: &str,
    cursor_dir: &str,
) -> Result<bool, Error> {
    if cursor_dir == opened {
        return Ok(true);
    }
    match crate::worktrees::owns_proof(app, workspace, cursor_dir).await {
        Ok(Some(crate::worktrees::OwnedProof::Root { directory, .. })) => Ok(directory == cursor_dir),
        Ok(Some(crate::worktrees::OwnedProof::Linked { tree, .. })) => Ok(tree.service == cursor_dir),
        Ok(None) => Ok(false),
        Err(()) => Err(upstream_error()),
    }
}

async fn owns_project_without_git(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    id: &str,
    workspace: &Workspace,
    project_id: &str,
) -> Result<bool, Error> {
    let url = endpoint.url.join("/api/project").map_err(|_| upstream_error())?;
    let request = app.native.client.request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = tokio::time::timeout(PROXY_IDLE, request.send()) => {
            res.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
        }
    };
    if !response.status().is_success() {
        return Err(upstream_error());
    }
    let payload: Value = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = tokio::time::timeout(PROXY_IDLE, read_json(response, MAX_SESSION_LIST_BYTES)) => {
            res.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
        }
    };
    let projects = payload.as_array().ok_or_else(|| upstream_error())?;
    let Some(canonical_raw) = projects
        .iter()
        .find(|candidate| candidate["id"].as_str() == Some(project_id))
        .and_then(|candidate| candidate["canonical"].as_str())
        .map(str::to_owned)
    else {
        return Ok(false);
    };
    let expected = workspace.path.clone();
    let scope = app.scope.clone();
    Ok(tokio::task::spawn_blocking(move || {
        let normalized = crate::fs_util::paths::normalize_git_output(&canonical_raw);
        crate::fs_util::paths::admits_for(&scope, &expected, &normalized)
            && crate::bench::checked_fixture_path(std::path::Path::new(normalized.as_ref()))
                .and_then(crate::fs_util::paths::canonicalize)
                .ok()
                .as_ref()
                == Some(&expected)
    })
    .await
    .unwrap_or(false))
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static TEST_GIT_AVAILABLE: Option<bool>;
    pub(super) static TEST_GIT_PROBE_COUNT: Arc<std::sync::atomic::AtomicUsize>;
}

#[cfg(test)]
static TEST_HOST_GIT_SPAWN_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(super) fn test_host_git_spawn_count() -> usize {
    TEST_HOST_GIT_SPAWN_COUNT.load(std::sync::atomic::Ordering::SeqCst)
}

async fn probe_host_git_binary() -> Result<bool, ()> {
    let permit = Arc::clone(&HOST_GIT_PROBE_SLOTS).acquire_owned().await.map_err(|_| ())?;
    #[cfg(test)]
    TEST_HOST_GIT_SPAWN_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (spawn_res, _permit) = tokio::task::spawn_blocking(move || {
        let cwd = crate::bench::fixture_root()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let mut cmd = crate::bench::command("git");
        cmd.arg("-C")
            .arg(cwd)
            .arg("--version")
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        (crate::bench::spawn(&mut cmd), permit)
    })
    .await
    .map_err(|_| ())?;
    let mut child = match spawn_res {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(()),
    };
    let out = child.stdout.take().ok_or(())?;
    let err = child.stderr.take().ok_or(())?;
    let (stdout, _stderr, status) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(crate::shared::read_capped(out, 4096), crate::shared::read_capped(err, 4096), child.wait())
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    if !status.success() {
        return Err(());
    }
    let text = String::from_utf8_lossy(&stdout);
    let first = text.strip_suffix('\n').unwrap_or(&text).trim_end_matches('\r');
    let valid =
        first.strip_prefix("git version ").is_some_and(|rest| rest.chars().next().is_some_and(|c| !c.is_whitespace()));
    if valid { Ok(true) } else { Err(()) }
}

async fn host_git_available_uncached_or_cached(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    id: &str,
    workspace: &Workspace,
) -> Result<bool, Error> {
    let unavailable =
        || error(Status::SERVICE_UNAVAILABLE, "Git availability could not be checked. Retry the operation.");
    for _ in 0..4 {
        if principal.0.is_cancelled() {
            return Err(crate::auth_types::unauthorized());
        }
        if !app.native.current(endpoint) {
            return Err(upstream_error());
        }
        if !app.workspace(id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
            return Err(not_found());
        }
        let flight = match HOST_GIT_CACHE.get_or_start(probe_host_git_binary) {
            HostGitLookup::Hit(available) => return Ok(available),
            HostGitLookup::InFlight(flight) => flight,
        };
        let outcome = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
            _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
            outcome = flight => outcome,
        };
        match outcome {
            Some(Ok(available)) => return Ok(available),
            Some(Err(())) => return Err(unavailable()),
            None => continue,
        }
    }
    Err(unavailable())
}

pub(super) async fn host_git_available(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    id: &str,
    workspace: &Workspace,
) -> Result<bool, Error> {
    #[cfg(test)]
    let _ = TEST_GIT_PROBE_COUNT.try_with(|count| count.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    #[cfg(test)]
    if let Ok(Some(available)) = TEST_GIT_AVAILABLE.try_with(|v| *v) {
        return Ok(available);
    }
    host_git_available_uncached_or_cached(app, endpoint, principal, id, workspace).await
}

/// Authorizes a project-scoped session list while avoiding a redundant sequential `git --version`
/// spawn when `HOST_GIT_CACHE` is cold and a fresh `worktrees::inventory` scan can prove host Git
/// availability and project ownership in one pass.
/// Returns `Ok(true)` when Git is available and `project_id` is owned, `Ok(false)` when host Git
/// is unavailable (so callers can apply Git-absent fallback or reject cursors), or `Err(...)` on
/// foreign project / cancellation / upstream errors.
async fn authorize_project_with_git_check(
    prechecked_git: Option<bool>,
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    id: &str,
    workspace: &Workspace,
    project_id: &str,
) -> Result<bool, Error> {
    if let Some(available) = prechecked_git {
        if !available {
            return Ok(false);
        }
        if !crate::worktrees::native_project(app, workspace, project_id).await? {
            return Err(foreign());
        }
        return Ok(true);
    }
    #[cfg(test)]
    let _ = TEST_GIT_PROBE_COUNT.try_with(|count| count.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    #[cfg(test)]
    if let Ok(Some(available)) = TEST_GIT_AVAILABLE.try_with(|v| *v) {
        if !available {
            return Ok(false);
        }
        if !crate::worktrees::native_project(app, workspace, project_id).await? {
            return Err(foreign());
        }
        return Ok(true);
    }
    if principal.0.is_cancelled() {
        return Err(crate::auth_types::unauthorized());
    }
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    if !app.workspace(id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
        return Err(not_found());
    }
    match HOST_GIT_CACHE.peek() {
        Some(true) => {
            if !crate::worktrees::native_project(app, workspace, project_id).await? {
                return Err(foreign());
            }
            return Ok(true);
        }
        Some(false) => return Ok(false),
        None => {}
    }
    let status = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        status = crate::worktrees::native_project_with_git_status(app, workspace, project_id) => status,
    };
    match status {
        crate::worktrees::NativeProjectStatus::FreshMatched => Ok(true),
        crate::worktrees::NativeProjectStatus::FreshForeign => Err(foreign()),
        crate::worktrees::NativeProjectStatus::FreshMissingGit => Ok(false),
        crate::worktrees::NativeProjectStatus::NeedsHostGitProbe { cached_match } => {
            if !host_git_available_uncached_or_cached(app, endpoint, principal, id, workspace).await? {
                return Ok(false);
            }
            if cached_match == Some(true) { Ok(true) } else { Err(foreign()) }
        }
    }
}

pub(super) struct AuthorizeArgs<'a> {
    pub app: &'a Shared,
    pub endpoint: &'a Arc<Endpoint>,
    pub principal: &'a crate::auth_types::Principal,
    pub id: &'a str,
    pub workspace: &'a Workspace,
    pub opened: &'a str,
    pub directory: &'a str,
    pub cursor: Option<&'a ParsedSessionCursor>,
    pub git_available: Option<bool>,
    pub project: Option<&'a str>,
    pub subpath: Option<&'a str>,
    pub seen_directory: bool,
    pub seen_literal_directory: bool,
    pub explicit: bool,
    pub target: &'a mut Url,
}

async fn resolve_git_available(
    prechecked: Option<bool>,
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    id: &str,
    workspace: &Workspace,
) -> Result<bool, Error> {
    match prechecked {
        Some(available) => Ok(available),
        None => host_git_available(app, endpoint, principal, id, workspace).await,
    }
}

pub(super) async fn authorize(args: AuthorizeArgs<'_>) -> Result<SessionListAuth, Error> {
    let AuthorizeArgs {
        app,
        endpoint,
        principal,
        id,
        workspace,
        opened,
        directory,
        cursor,
        git_available,
        project,
        subpath,
        seen_directory,
        seen_literal_directory,
        explicit,
        target,
    } = args;

    if let Some(parsed) = cursor {
        let inherited = parsed.inherited.as_ref();
        let scope_requires_git = parsed.scope.requires_git(opened);
        match &parsed.scope {
            CursorScope::Directory { directory: cursor_dir, global } => {
                let requires_git = inherited.is_some_and(|c| c.filter.requires_git) || scope_requires_git;
                if requires_git
                    && !resolve_git_available(git_available, app, endpoint, principal, id, workspace).await?
                {
                    return Err(foreign());
                }
                if !matches_authorized_service_directory(app, workspace, opened, cursor_dir).await? {
                    return Err(foreign());
                }
                let project_id =
                    inherited.map(|c| c.filter.project_id.clone()).or_else(|| global.then(|| "global".to_owned()));
                let filter = project_id.map(|project_id| SessionListFilter {
                    project_id,
                    requires_git,
                    directory: Some(
                        inherited.and_then(|c| c.filter.directory.clone()).unwrap_or_else(|| cursor_dir.clone()),
                    ),
                });
                return Ok(SessionListAuth { filter, explicit: true });
            }
            CursorScope::Project(project_id) => {
                if scope_requires_git {
                    if !authorize_project_with_git_check(
                        git_available,
                        app,
                        endpoint,
                        principal,
                        id,
                        workspace,
                        project_id,
                    )
                    .await?
                    {
                        return Err(foreign());
                    }
                } else if !crate::worktrees::native_project(app, workspace, project_id).await? {
                    return Err(foreign());
                }
                let filter = SessionListFilter {
                    project_id: inherited.map(|c| c.filter.project_id.clone()).unwrap_or_else(|| project_id.clone()),
                    requires_git: true,
                    directory: inherited.and_then(|c| c.filter.directory.clone()),
                };
                return Ok(SessionListAuth { filter: Some(filter), explicit: true });
            }
        }
    }

    if let Some(project_id) = project {
        if project_id == "global" {
            if !allow_global_directory_session_list(project_id, seen_literal_directory, subpath, false) {
                return Err(foreign());
            }
            let is_exact_root = is_exact_root_query_dir(opened, directory);
            if !is_exact_root && !resolve_git_available(git_available, app, endpoint, principal, id, workspace).await? {
                return Err(foreign());
            }
            return Ok(SessionListAuth {
                filter: Some(SessionListFilter {
                    project_id: "global".to_owned(),
                    requires_git: !is_exact_root,
                    directory: Some(directory.to_owned()),
                }),
                explicit: true,
            });
        }
        if subpath.is_some_and(|p| !matches!(p, "" | ".")) || !crate::opencode::valid_id(project_id) {
            return Err(foreign());
        }
        if !authorize_project_with_git_check(git_available, app, endpoint, principal, id, workspace, project_id).await?
        {
            if !owns_project_without_git(app, endpoint, principal, id, workspace, project_id).await? {
                return Err(foreign());
            }
            if seen_directory && !is_exact_root_query_dir(opened, directory) {
                return Err(foreign());
            }
            // Narrow the initial project query to the exact root directory, preserving native
            // directory-scoped pagination when Git is unavailable (`session-list-proxy.ts`).
            let kept: Vec<(String, String)> = target
                .query_pairs()
                .into_owned()
                .filter(|(k, _)| !matches!(k.as_str(), "project" | "subpath" | "directory" | "location[directory]"))
                .collect();
            target.query_pairs_mut().clear().extend_pairs(kept).append_pair("directory", opened);
            return Ok(SessionListAuth { filter: None, explicit: true });
        }
        return Ok(SessionListAuth {
            filter: Some(SessionListFilter {
                project_id: project_id.to_owned(),
                requires_git: true,
                directory: seen_literal_directory.then(|| directory.to_owned()),
            }),
            explicit: true,
        });
    }

    if seen_literal_directory
        && !is_exact_root_query_dir(opened, directory)
        && !resolve_git_available(git_available, app, endpoint, principal, id, workspace).await?
    {
        return Err(foreign());
    }
    Ok(SessionListAuth { filter: None, explicit })
}

fn is_json_media_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.split(';').next().is_some_and(|m| m.trim_end().eq_ignore_ascii_case("application/json")))
}

fn invalid_list_response() -> Response {
    (
        Status::BAD_GATEWAY,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": "Invalid upstream session list response" })),
    )
        .into_response()
}

pub(super) async fn read_filtered_session_list(
    app: &Shared,
    id: &str,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    response: reqwest::Response,
    filter: SessionListFilter,
) -> Result<Response, Error> {
    let status = response.status();
    if !is_json_media_type(response.headers()) {
        drop(response);
        return Ok(invalid_list_response());
    }
    let payload_res = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = tokio::time::timeout(PROXY_IDLE, read_json(response, MAX_SESSION_LIST_BYTES)) => res,
    };
    let Ok(Ok(payload)) = payload_res else {
        return Ok(invalid_list_response());
    };
    let Some(obj) = payload.as_object() else {
        return Ok(invalid_list_response());
    };
    if !status.is_success() {
        let tag = obj.get("_tag").and_then(Value::as_str);
        if obj.get("message").and_then(Value::as_str).is_some() && !obj.contains_key("data") {
            if status == Status::BAD_REQUEST && tag == Some("InvalidCursorError") {
                return Ok((
                    Status::BAD_REQUEST,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({ "_tag": "InvalidCursorError", "message": "Invalid session list cursor" })),
                )
                    .into_response());
            }
            if status == Status::UNAUTHORIZED && tag == Some("UnauthorizedError") {
                return Ok((
                    Status::UNAUTHORIZED,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({ "_tag": "UnauthorizedError", "message": "Unauthorized" })),
                )
                    .into_response());
            }
        }
        return Ok(invalid_list_response());
    }
    let (Some(rows), Some(cursor_obj)) =
        (obj.get("data").and_then(Value::as_array), obj.get("cursor").and_then(Value::as_object))
    else {
        return Ok(invalid_list_response());
    };
    for key in ["previous", "next"] {
        if let Some(value) = cursor_obj.get(key)
            && !value.is_null()
            && !value.as_str().is_some_and(|raw| decode_cursor_token(raw).is_ok())
        {
            return Ok(invalid_list_response());
        }
    }
    if filter.project_id != "global" && !crate::worktrees::native_project(app, workspace, &filter.project_id).await? {
        return Err(foreign());
    }
    let mut ownership: HashMap<String, bool> = HashMap::new();
    let mut data: Vec<Value> = Vec::with_capacity(rows.len());
    for item in rows {
        let Some(row) = item.as_object() else { continue };
        if row.get("projectID").and_then(Value::as_str) != Some(filter.project_id.as_str()) {
            continue;
        }
        let Some(loc) = row.get("location").and_then(Value::as_object) else { continue };
        if loc.contains_key("workspaceID") {
            continue;
        }
        let Some(dir) = loc.get("directory").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if filter.directory.as_deref().is_some_and(|expected| dir != expected) {
            continue;
        }
        let owned = if let Some(&cached) = ownership.get(dir) {
            cached
        } else {
            let check = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
                res = crate::worktrees::owns_checked(app, workspace, dir) => res,
            };
            let Ok(owned) = check else {
                return Ok(invalid_list_response());
            };
            ownership.insert(dir.to_owned(), owned);
            owned
        };
        if owned {
            data.push(item.clone());
        }
    }
    let mut cursor = serde_json::Map::new();
    for key in ["previous", "next"] {
        match cursor_obj.get(key) {
            Some(Value::String(native_cursor)) => {
                let Some(handle) = continuations().issue(SessionListContinuation {
                    workspace_id: workspace.id,
                    native_cursor: native_cursor.clone(),
                    filter: filter.clone(),
                }) else {
                    return Ok(invalid_list_response());
                };
                cursor.insert(key.into(), Value::String(handle));
            }
            Some(Value::Null) => {
                cursor.insert(key.into(), Value::Null);
            }
            _ => {}
        }
    }
    app.workspace(id)?;
    principal.live()?;
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "data": data, "cursor": cursor }))).into_response())
}

#[cfg(test)]
#[path = "session_list_tests.rs"]
mod session_list_tests;
