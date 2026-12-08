//! Session-list proxy authorization, continuation handles (`cn_sl_...`), live Git checks,
//! and response filtering / error sanitization (`packages/server/src/server/session-list-proxy.ts`).
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, LazyLock, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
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
use crate::worktrees::{OwnedProof, linked::Catalogue, ownership::DirectoryAuthority};
use crate::{Error, Shared, Workspace, error, not_found};

const CONTINUATION_PREFIX: &str = "cn_sl_";
const MAX_CONTINUATION_HANDLES: usize = 4_096;
const MAX_SESSION_LIST_BYTES: usize = 8 * 1024 * 1024;
const LIST_PROOF_MAX_AGE: Duration = Duration::from_secs(10);
static HOST_GIT_PROBE_SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

#[derive(Clone)]
enum ListProof {
    Directory(Arc<OwnedProof>),
    Project(Weak<Catalogue>, DirectoryAuthority),
}

impl ListProof {
    fn current(&self, app: &crate::App) -> bool {
        match self {
            Self::Directory(proof) => proof.live(app),
            Self::Project(catalogue, authority) => catalogue.strong_count() > 0 && authority.current(app),
        }
    }
}

#[derive(Clone)]
pub(super) struct SessionListFilter {
    project_id: Option<String>,
    directory: Option<String>,
    proof: ListProof,
    verified_at: Instant,
}

impl SessionListFilter {
    fn accepts_cursor(&self, scope: &CursorScope) -> bool {
        match scope {
            CursorScope::Directory { directory, global } => {
                self.directory.as_ref() == Some(directory) && (!global || self.project_id.as_deref() == Some("global"))
            }
            CursorScope::Project(project) => self.project_id.as_ref() == Some(project),
        }
    }

    async fn requalify(
        &mut self,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        principal: &crate::auth::Principal,
        id: &str,
        workspace: &Workspace,
    ) -> Result<(), Error> {
        let project = self.project_id.as_deref().filter(|p| *p != "global");
        if (project.is_some() || self.directory.as_deref().is_some_and(|d| workspace.location["directory"] != d))
            && !host_git_available(app, endpoint, principal, id, workspace).await?
        {
            return Err(foreign());
        }
        self.proof = match project {
            Some(project) => {
                if let Some(directory) = &self.directory {
                    directory_proof(app, workspace, directory, false).await?;
                }
                project_proof(app, workspace, project).await?
            }
            None => directory_proof(app, workspace, self.directory.as_deref().ok_or_else(foreign)?, false).await?,
        };
        self.verified_at = Instant::now();
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct SessionListContinuation {
    workspace_id: Uuid,
    endpoint: Weak<Endpoint>,
    native_cursor: String,
    filter: SessionListFilter,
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
            entry.endpoint.as_ptr() as usize,
            entry.filter.project_id,
            entry.filter.directory,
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

/// Runs before location admission on `GET /api/session`: decodes `cn_sl_` or native
/// cursors (stripping caller-supplied selectors), validates non-cursor query shape
/// and statically forbidden `project` forms before probing Git or warming worktree
/// admission, and enforces live Git availability for non-exact-root directory
/// selectors so cold-cache `MissingGit` returns 403 rather than 502.
pub(super) async fn prepare_intake(
    app: &Shared,
    req: &mut ParsedRequest,
) -> Result<Option<ParsedSessionCursor>, Error> {
    let pairs: Vec<(String, String)> = req.target.query_pairs().into_owned().collect();
    let mut cursors = pairs.iter().filter(|(k, _)| k == "cursor");
    if let Some((_, raw_cursor)) = cursors.next() {
        if cursors.next().is_some() {
            return Err(invalid());
        }
        let parsed = if raw_cursor.starts_with(CONTINUATION_PREFIX) {
            let inherited = continuations()
                .read(raw_cursor, req.workspace.id)
                .filter(|entry| entry.endpoint.ptr_eq(&Arc::downgrade(&req.endpoint)))
                .ok_or_else(foreign)?;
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
        return Ok(Some(parsed));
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
    if req.requested_dirs.iter().any(|req_dir| !is_exact_root_query_dir(&req.opened, req_dir))
        && !host_git_available(app, &req.endpoint, &req.principal, &req.id, &req.workspace).await?
    {
        return Err(foreign());
    }
    Ok(None)
}

/// Matches `worktrees::owns_proof`'s Git-free fast path (`dir == opened`).
fn is_exact_root_query_dir(opened: &str, dir: &str) -> bool {
    dir == opened
}

async fn directory_proof(
    app: &Shared,
    workspace: &Workspace,
    cursor_dir: &str,
    exact: bool,
) -> Result<ListProof, Error> {
    let proof = crate::worktrees::owns_proof(app, workspace, cursor_dir).await.map_err(|_| upstream_error())?;
    let proof = proof.filter(|proof| {
        !exact
            || match proof {
                OwnedProof::Root { directory, .. } => directory == cursor_dir,
                OwnedProof::Linked { tree, .. } => tree.service == cursor_dir,
            }
    });
    Ok(ListProof::Directory(Arc::new(proof.ok_or_else(foreign)?)))
}

async fn project_proof(app: &Shared, workspace: &Workspace, project: &str) -> Result<ListProof, Error> {
    for _ in 0..2 {
        let authority = DirectoryAuthority::capture(app, workspace);
        let catalogue = crate::worktrees::project_catalogue(app, workspace, project).await?;
        if authority.current(app) {
            return Ok(ListProof::Project(Arc::downgrade(&catalogue.ok_or_else(foreign)?), authority));
        }
    }
    Err(upstream_error())
}

async fn owns_project_without_git(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth::Principal,
    id: &str,
    workspace: &Workspace,
    project_id: &str,
) -> Result<bool, Error> {
    let url = endpoint.url.join("/api/project").map_err(|_| upstream_error())?;
    let request = app.native.client.request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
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
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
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
    Ok(tokio::task::spawn_blocking(move || {
        crate::bench::checked_fixture_path(std::path::Path::new(&canonical_raw))
            .and_then(dunce::canonicalize)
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
}

pub(super) async fn host_git_available(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth::Principal,
    id: &str,
    workspace: &Workspace,
) -> Result<bool, Error> {
    #[cfg(test)]
    if let Ok(Some(available)) = TEST_GIT_AVAILABLE.try_with(|v| *v) {
        return Ok(available);
    }
    let unavailable =
        || error(Status::SERVICE_UNAVAILABLE, "Git availability could not be checked. Retry the operation.");
    let permit = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        permit = Arc::clone(&HOST_GIT_PROBE_SLOTS).acquire_owned() => permit.map_err(|_| unavailable())?,
    };
    let probe = async move {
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
        .map_err(|_| unavailable())?;
        let mut child = match spawn_res {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(unavailable()),
        };
        let out = child.stdout.take().ok_or_else(unavailable)?;
        let err = child.stderr.take().ok_or_else(unavailable)?;
        let (stdout, _stderr, status) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(crate::shared::read_capped(out, 4096), crate::shared::read_capped(err, 4096), child.wait())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        if !status.success() {
            return Err(unavailable());
        }
        let text = String::from_utf8_lossy(&stdout);
        let first = text.strip_suffix('\n').unwrap_or(&text).trim_end_matches('\r');
        let valid = first
            .strip_prefix("git version ")
            .is_some_and(|rest| rest.chars().next().is_some_and(|c| !c.is_whitespace()));
        if valid { Ok(true) } else { Err(unavailable()) }
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => Err(crate::auth::unauthorized()),
        _ = app.native.wait_retired(endpoint) => Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => Err(not_found()),
        result = probe => result,
    }
}

pub(super) struct AuthorizeArgs<'a> {
    pub app: &'a Shared,
    pub endpoint: &'a Arc<Endpoint>,
    pub principal: &'a crate::auth::Principal,
    pub id: &'a str,
    pub workspace: &'a Workspace,
    pub opened: &'a str,
    pub directory: &'a str,
    pub cursor: Option<&'a ParsedSessionCursor>,
    pub project: Option<&'a str>,
    pub subpath: Option<&'a str>,
    pub seen_directory: bool,
    pub seen_literal_directory: bool,
    pub explicit: bool,
    pub target: &'a mut Url,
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
        project,
        subpath,
        seen_directory,
        seen_literal_directory,
        explicit,
        target,
    } = args;

    let git_available = || host_git_available(app, endpoint, principal, id, workspace);
    if let Some(parsed) = cursor {
        if let Some(entry) = &parsed.inherited {
            let mut filter = entry.filter.clone();
            if filter.verified_at.elapsed() >= LIST_PROOF_MAX_AGE || !filter.proof.current(app) {
                filter.requalify(app, endpoint, principal, id, workspace).await?;
            }
            return Ok(SessionListAuth { filter: Some(filter), explicit: true });
        }
        if parsed.scope.requires_git(opened) && !git_available().await? {
            return Err(foreign());
        }
        let (project_id, directory, proof) = match &parsed.scope {
            CursorScope::Directory { directory, global } if directory == opened && !global => {
                return Ok(SessionListAuth { filter: None, explicit: true });
            }
            CursorScope::Directory { directory, global } => (
                global.then(|| "global".to_owned()),
                Some(directory.to_owned()),
                directory_proof(app, workspace, directory, true).await?,
            ),
            CursorScope::Project(project) => {
                (Some(project.to_owned()), None, project_proof(app, workspace, project).await?)
            }
        };
        let filter = SessionListFilter { project_id, directory, proof, verified_at: Instant::now() };
        return Ok(SessionListAuth { filter: Some(filter), explicit: true });
    }

    if let Some(project_id) = project {
        if project_id == "global" {
            if !allow_global_directory_session_list(project_id, seen_literal_directory, subpath, false) {
                return Err(foreign());
            }
            return Ok(SessionListAuth {
                filter: Some(SessionListFilter {
                    project_id: Some("global".to_owned()),
                    directory: Some(directory.to_owned()),
                    proof: directory_proof(app, workspace, directory, false).await?,
                    verified_at: Instant::now(),
                }),
                explicit: true,
            });
        }
        if subpath.is_some_and(|p| !matches!(p, "" | ".")) || !crate::opencode::valid_id(project_id) {
            return Err(foreign());
        }
        if seen_directory && directory != opened {
            directory_proof(app, workspace, directory, false).await?;
        }
        if (!seen_directory || directory == opened) && !git_available().await? {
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
                project_id: Some(project_id.to_owned()),
                directory: seen_literal_directory.then(|| directory.to_owned()),
                proof: project_proof(app, workspace, project_id).await?,
                verified_at: Instant::now(),
            }),
            explicit: true,
        });
    }

    let filter = if seen_literal_directory && directory != opened {
        Some(SessionListFilter {
            project_id: None,
            directory: Some(directory.to_owned()),
            proof: directory_proof(app, workspace, directory, false).await?,
            verified_at: Instant::now(),
        })
    } else {
        None
    };
    Ok(SessionListAuth { filter, explicit })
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
    principal: &crate::auth::Principal,
    response: reqwest::Response,
    mut filter: SessionListFilter,
) -> Result<Response, Error> {
    let status = response.status();
    if !is_json_media_type(response.headers()) {
        drop(response);
        return Ok(invalid_list_response());
    }
    let payload_res = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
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
    let Some(cursor_obj) = obj.get("cursor").and_then(Value::as_object).filter(|_| payload["data"].is_array()) else {
        return Ok(invalid_list_response());
    };
    for key in ["previous", "next"] {
        if let Some(value) = cursor_obj.get(key)
            && !value.is_null()
            && !value
                .as_str()
                .and_then(|raw| decode_cursor_token(raw).ok())
                .is_some_and(|scope| filter.accepts_cursor(&scope))
        {
            return Ok(invalid_list_response());
        }
    }
    let cursor_obj = cursor_obj.clone();
    if !filter.proof.current(app) {
        filter.requalify(app, endpoint, principal, id, workspace).await?;
    }
    let mut payload = payload;
    let Value::Array(rows) = payload["data"].take() else { return Ok(invalid_list_response()) };
    let rows = Arc::new(rows);
    let (first, missed) = filter_rows(app, workspace, &filter, rows.clone()).await?;
    let data = if let Some(project) = filter.project_id.as_deref().filter(|_| missed) {
        drop(first);
        // A newly registered checkout can first appear in a later native page.
        // Qualify that page before publishing any rows or continuation from it.
        crate::worktrees::linked::http_read(app, workspace, crate::worktrees::linked::ReadMode::Fresh).await?;
        filter.proof = project_proof(app, workspace, project).await?;
        filter_rows(app, workspace, &filter, rows).await?.0
    } else {
        first
    };
    let mut cursor = serde_json::Map::new();
    for key in ["previous", "next"] {
        match cursor_obj.get(key) {
            Some(Value::String(native_cursor)) => {
                let Some(handle) = continuations().issue(SessionListContinuation {
                    workspace_id: workspace.id,
                    endpoint: Arc::downgrade(endpoint),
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
    if !app.native.current(endpoint) || !filter.proof.current(app) {
        return Err(upstream_error());
    }
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "data": data, "cursor": cursor }))).into_response())
}

async fn filter_rows(
    app: &Shared,
    workspace: &Workspace,
    filter: &SessionListFilter,
    rows: Arc<Vec<Value>>,
) -> Result<(Vec<Value>, bool), Error> {
    let (owned_app, filter, opened) = (app.clone(), filter.clone(), workspace.path.clone());
    tokio::task::spawn_blocking(move || {
        let mut ownership = HashMap::<String, bool>::new();
        let mut data = Vec::new();
        let mut missed = false;
        if !filter.proof.current(&owned_app) {
            return Err(());
        }
        let catalogue = match &filter.proof {
            ListProof::Directory(_) => None,
            ListProof::Project(cat, _) => Some(cat.upgrade().filter(|cat| cat.root_live_for(&opened)).ok_or(())?),
        };
        for item in rows.iter() {
            let loc = &item["location"];
            let Some(dir) = loc["directory"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            if loc.get("workspaceID").is_some()
                || filter.project_id.as_deref().is_some_and(|project| item["projectID"] != project)
                || filter.directory.as_deref().is_some_and(|expected| dir != expected)
            {
                continue;
            }
            if let Some(cat) = &catalogue {
                let owned = match ownership.get(dir) {
                    Some(&owned) => owned,
                    None => {
                        let eligible = crate::files::paths::local_absolute(dir)
                            && crate::files::paths::under(&owned_app.scope, std::path::Path::new(dir));
                        let owned = eligible && cat.classify_directory(dir)?.is_some();
                        missed |= eligible && !owned;
                        ownership.insert(dir.to_owned(), owned);
                        owned
                    }
                };
                if !owned {
                    continue;
                }
            }
            data.push(item.clone());
        }
        Ok((data, missed))
    })
    .await
    .map_err(|_| upstream_error())?
    .map_err(|()| upstream_error())
}

#[cfg(test)]
#[path = "session_list_tests.rs"]
mod session_list_tests;
