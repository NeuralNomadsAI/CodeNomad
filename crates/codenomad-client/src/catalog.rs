//! Thin, bounded adapter for CodeNomad workspace and native session contracts.
use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use futures_lite::StreamExt;
use serde_json::{Value, json};

mod binding;
mod inventory;
pub use inventory::{InventoryPage, InventoryScope, Member};

#[derive(Clone)]
pub struct FilterCursor {
    directories: std::collections::VecDeque<String>,
    pending_cursors: std::collections::VecDeque<(String, String)>,
    cursor: Option<String>,
    seen: std::collections::HashSet<String>,
}

impl FilterCursor {
    #[doc(hidden)]
    pub fn fixture_next() -> Self {
        Self {
            directories: std::collections::VecDeque::new(),
            pending_cursors: std::collections::VecDeque::new(),
            cursor: Some("fixture-next".into()),
            seen: std::collections::HashSet::new(),
        }
    }
}

const MAX_WORKTREE_INVENTORY: usize = 4096;
const WORKTREE_INVENTORY_BYTES: usize = 8 * 1024 * 1024;
const FILTER_DIRECTORY_CONCURRENCY: usize = 8;
const FILTER_MAX_BATCHES_PER_CALL: usize = 32;
const MAX_ACTIVE_SESSIONS: usize = 4096;

pub struct FilterPage {
    pub rows: Vec<Member>,
    pub next: Option<FilterCursor>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveSessions {
    pub ids: std::collections::HashSet<String>,
    pub complete: bool,
    pub next_cursor: Option<String>,
    pub had_unresolved: bool,
}

#[derive(Debug)]
pub struct ActiveCursorRejected;
impl std::fmt::Display for ActiveCursorRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("active session continuation cursor rejected")
    }
}
impl std::error::Error for ActiveCursorRejected {}

#[derive(Debug)]
pub struct CreationRefused;
impl std::fmt::Display for CreationRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("workspace creation refused before publication")
    }
}
impl std::error::Error for CreationRefused {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAbsence {
    NotFound,
    LocatedElsewhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionMissing {
    reason: SessionAbsence,
}

impl SessionMissing {
    pub const fn not_found() -> Self {
        Self {
            reason: SessionAbsence::NotFound,
        }
    }

    pub const fn located_elsewhere() -> Self {
        Self {
            reason: SessionAbsence::LocatedElsewhere,
        }
    }

    pub const fn absence(self) -> SessionAbsence {
        self.reason
    }

    pub const fn is_deleted(self) -> bool {
        matches!(self.reason, SessionAbsence::NotFound)
    }
}

impl std::fmt::Display for SessionMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native session is no longer available in the workspace")
    }
}
impl std::error::Error for SessionMissing {}

#[derive(Debug)]
pub struct LocationUnavailable;
impl std::fmt::Display for LocationUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worktree location does not belong to workspace")
    }
}
impl std::error::Error for LocationUnavailable {}

#[derive(Debug)]
pub struct CreateRejected;
impl std::fmt::Display for CreateRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session creation rejected before admission")
    }
}
impl std::error::Error for CreateRejected {}

async fn creation_response(response: reqwest::Response) -> Result<Value> {
    if response.status() != reqwest::StatusCode::BAD_REQUEST {
        return read_json(response.error_for_status()?).await;
    }
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 512 {
            return Err("workspace creation rejection unavailable".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let message = std::str::from_utf8(&bytes)?;
    // These terminal validations precede record publication in the shared servers.
    if matches!(
        message,
        "Workspace directory is not authorized"
            | "OpenCode location is unavailable"
            | "Workspace folder changed during opening"
            | "Too many open workspaces"
            | "Too many workspace creations are already in progress"
            | "Workspace directory is being removed"
            | "Workspace manager is shutting down"
    ) {
        return Err(CreationRefused.into());
    }
    Err("workspace creation rejected with uncertain ownership".into())
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub path: String,
    pub temporary: bool,
}
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
}
pub struct Sessions {
    pub rows: Vec<Session>,
    pub next: Option<String>,
}

/// Match Solid `projectSessionFamilies` ("activity"): updated desc, then id desc.
fn sort_root_sessions(sessions: &mut [(u64, Session)]) {
    sessions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
}

struct MetaProbe {
    id: String,
    capabilities: Vec<String>,
    meta: Value,
    same_gen: bool,
    generation: u64,
    seq: u64,
    drop_epoch: u64,
}

impl Backend {
    async fn probe_server_meta(&self) -> Result<MetaProbe> {
        let (generation, seq, drop_epoch) = self.client.begin_meta_probe();
        let request = self
            .client
            .get(format!("{}api/meta", self.base))
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request.send().await?;
        let status = response.status();
        let response = if self.client.relayed() && status == reqwest::StatusCode::BAD_GATEWAY {
            crate::settings::servers::check_relayed_response(self, response, true).await?
        } else {
            response
        };
        let response = match response.error_for_status() {
            Ok(response) => response,
            Err(err) => {
                if self.client.server_identity().is_some()
                    && !status.is_server_error()
                    && status != reqwest::StatusCode::REQUEST_TIMEOUT
                    && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                if self.client.relayed()
                    && let Some(relay) =
                        crate::settings::servers::relay_response_failure(status, None, true)
                {
                    return Err(Box::new(relay));
                }
                return Err(err.into());
            }
        };
        let meta = match read_json(response).await {
            Ok(meta) => meta,
            Err(err) => {
                if self.client.server_identity().is_some() {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                return Err(err);
            }
        };
        let id = match server_id(&meta) {
            Ok(id) => id,
            Err(err) => {
                if self.client.server_identity().is_some() {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                return Err(err);
            }
        };
        if self
            .client
            .server_identity()
            .is_some_and(|current| current != id)
        {
            self.client.record_server_identity_mismatch(generation, seq);
            return Ok(MetaProbe {
                id,
                capabilities: Vec::new(),
                meta,
                same_gen: false,
                generation,
                seq,
                drop_epoch,
            });
        }
        let capabilities: Vec<String> = meta["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let same_gen = self.client.drop_generation() == generation;
        if same_gen {
            self.client.observe_capabilities_at(
                generation,
                seq,
                capabilities.iter().any(|cap| cap == "service-usage"),
                capabilities
                    .iter()
                    .any(|cap| cap == "settings-atomic-patches"),
            );
        }
        Ok(MetaProbe {
            id,
            capabilities,
            meta,
            same_gen,
            generation,
            seq,
            drop_epoch,
        })
    }

    pub async fn server_id(&self) -> Result<String> {
        self.probe_server_meta().await.map(|probe| probe.id)
    }

    pub async fn attest_server(&self) -> Result<String> {
        self.attest_server_meta().await.map(|(id, _)| id)
    }

    pub async fn attest_server_meta(&self) -> Result<(String, Value)> {
        self.client.require_attestation();
        for attempt in 0..4 {
            let MetaProbe {
                id,
                capabilities,
                meta,
                same_gen,
                generation,
                seq,
                drop_epoch,
            } = self.probe_server_meta().await?;
            if self
                .client
                .server_identity()
                .is_some_and(|current| current != id)
            {
                return Err("Server identity changed".into());
            }
            if !same_gen {
                // Re-probe when a concurrent voluntary stream handoff (such as switching sessions)
                // advances drop_generation without a transport drop or identity mismatch.
                if attempt < 3
                    && self.client.stream_drop_epoch() == drop_epoch
                    && !self.client.server_identity_mismatch()
                {
                    continue;
                }
                return Err("Transport changed during server attestation".into());
            }
            if self
                .client
                .verify_server_identity_at(&id, capabilities, generation, seq)
            {
                self.client.mark_drop_epoch_attested(drop_epoch);
                return Ok((id, meta));
            }
            return Err("Server identity changed".into());
        }
        Err("Transport changed during server attestation".into())
    }
    /// Creates an independent occurrence; the request retains cleanup ownership until released.
    pub async fn create_project(&self, path: &str, request_id: &str) -> Result<Project> {
        if !crate::server_path::absolute(path) {
            return Err(CreationRefused.into());
        }
        let request_id = claim(request_id)?;
        let data = creation_response(
            self.client
                .post(format!("{}api/workspaces", self.base))
                .json(&json!({"path":path,"requestId":request_id}))
                .send()
                .await?,
        )
        .await?;
        if data["requestId"].as_str() != Some(request_id) {
            return Err("workspace creation claim mismatch".into());
        }
        project(&data)
    }
    pub async fn cancel_project_creation(&self, request_id: &str) -> Result<()> {
        let request_id = claim(request_id)?;
        no_content(
            self.client
                .post(format!("{}api/workspaces/creation/cancel", self.base))
                .json(&json!({"requestId":request_id}))
                .send()
                .await?,
        )
    }
    pub async fn release_project_creation(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<()> {
        if !valid_id(workspace_id) {
            return Err("invalid workspace id".into());
        }
        let request_id = claim(request_id)?;
        no_content(
            self.client
                .post(format!(
                    "{}api/workspaces/{workspace_id}/creation/release",
                    self.base
                ))
                .json(&json!({"requestId":request_id}))
                .send()
                .await?,
        )
    }
    /// Removes only the logical record; ordinary DELETE retains its physical folder.
    pub async fn release_project(&self, workspace_id: &str) -> Result<()> {
        if !valid_id(workspace_id) {
            return Err("invalid workspace id".into());
        }
        no_content(
            self.client
                .delete(format!("{}api/workspaces/{workspace_id}", self.base))
                .send()
                .await?,
        )
    }
    pub async fn projects(&self) -> Result<Vec<Project>> {
        let data = read_json(
            self.client
                .get(format!("{}api/workspaces", self.base))
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        data.as_array()
            .filter(|v| v.len() <= 128)
            .ok_or("invalid workspace inventory")?
            .iter()
            .map(|item| {
                let p = project(item)?;
                if let Some(name) = item["name"].as_str() {
                    self.client.record_workspace_name(&p.id, name);
                }
                Ok(p)
            })
            .collect()
    }
    pub async fn open_project(&self, path: &str) -> Result<Project> {
        if !crate::server_path::absolute(path) {
            return Err("absolute folder required".into());
        }
        // Reuse an already-open physical folder without creating another server occurrence.
        if let Some(found) = self
            .projects()
            .await?
            .into_iter()
            .find(|p| crate::server_path::same(&p.path, path))
        {
            return Ok(found);
        }
        project(
            &read_json(
                self.client
                    .post(format!("{}api/workspaces", self.base))
                    .json(&json!({"path":path}))
                    .send()
                    .await?
                    .error_for_status()?,
            )
            .await?,
        )
    }
    pub async fn sessions(&self, project: &Project, cursor: Option<&str>) -> Result<Sessions> {
        self.session_page(project, &project.path, cursor).await
    }
    pub async fn linked_session_directories(&self, project: &Project) -> Result<Vec<String>> {
        Ok(self
            .session_directories(project)
            .await?
            .into_iter()
            .skip(1)
            .collect())
    }
    pub async fn linked_session_page(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
    ) -> Result<Sessions> {
        self.session_page(project, directory, cursor).await
    }
    pub async fn workspace_missing(&self, id: &str) -> Result<bool> {
        Ok(self
            .projects()
            .await?
            .into_iter()
            .all(|workspace| workspace.id != id))
    }
    async fn session_page(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
    ) -> Result<Sessions> {
        // Desktop hosts follow page 1 with a full workspace inventory; web browsers stay on
        // bounded directory pages, so omit `parentID=null` on wasm32 to learn child sessions.
        self.session_page_with_mode(
            project,
            directory,
            cursor,
            cfg!(not(target_arch = "wasm32")),
        )
        .await
    }

    pub(crate) async fn session_page_with_mode(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
        roots_only: bool,
    ) -> Result<Sessions> {
        let archive_read = self.client.begin_session_archive_read();
        let page = self
            .read_session_page(project, directory, None, cursor, roots_only, None)
            .await?;
        let mut sessions = vec![];
        for member in &page.members {
            if member.parent.is_none() && !member.session.id.starts_with("ses_cn_schedule_") {
                sessions.push((member.updated, member.session.clone()));
            }
        }
        inventory::record_page_archived(&self.client, &project.id, &page.members, &archive_read);
        inventory::record_page_interrupted(&self.client, &project.id, &page.members);
        inventory::record_page_children(&self.client, &project.id, &page.members);
        inventory::record_page_meta(&self.client, &project.id, &page.members);
        sort_root_sessions(&mut sessions);
        Ok(Sessions {
            rows: sessions.into_iter().map(|(_, row)| row).collect(),
            next: page.next,
        })
    }

    async fn read_session_page(
        &self,
        project: &Project,
        directory: &str,
        search: Option<&str>,
        cursor: Option<&str>,
        roots_only: bool,
        archived: Option<bool>,
    ) -> Result<inventory::InventoryPage> {
        let request = self.client.get(format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        ));
        let request = match cursor {
            Some(cursor) => {
                let request = request.query(&[("cursor", cursor), ("limit", "200")]);
                if crate::server_path::same(directory, &project.path) {
                    request
                } else {
                    // The proxy authorizes the location before forwarding the cursor.
                    request.query(&[("directory", directory)])
                }
            }
            None => {
                let request = request.query(&[("directory", directory)]);
                let request = match search {
                    Some(search) => {
                        request.query(&[("limit", "200"), ("order", "desc"), ("search", search)])
                    }
                    None if roots_only => {
                        request.query(&[("parentID", "null"), ("limit", "200"), ("order", "desc")])
                    }
                    None => request.query(&[("limit", "200"), ("order", "desc")]),
                };
                match archived {
                    Some(archived) => request.query(&[("archived", archived)]),
                    None => request,
                }
            }
        };
        let response = request.send().await?;
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(LocationUnavailable.into());
        }
        let data = read_json(response.error_for_status()?).await?;
        let page = inventory::decode_page(&data)?;
        if page
            .members
            .iter()
            .any(|member| !crate::server_path::same(&member.directory, directory))
        {
            return Err("foreign session location".into());
        }
        Ok(page)
    }
    async fn session_directories(&self, project: &Project) -> Result<Vec<String>> {
        self.session_directories_with_fresh(project, false).await
    }
    async fn session_directories_with_fresh(
        &self,
        project: &Project,
        fresh: bool,
    ) -> Result<Vec<String>> {
        let url = if fresh {
            format!(
                "{}api/workspaces/{}/worktrees?fresh=true",
                self.base, project.id
            )
        } else {
            format!("{}api/workspaces/{}/worktrees", self.base, project.id)
        };
        let data = crate::backend::read_json_limited(
            self.client.get(url).send().await?.error_for_status()?,
            WORKTREE_INVENTORY_BYTES,
        )
        .await?;
        if fresh
            && (data["isGitRepo"].as_bool() != Some(true)
                || data["gitAvailable"].as_bool() == Some(false))
        {
            return Err("inconclusive worktree inventory".into());
        }
        let trees = data["worktrees"]
            .as_array()
            .filter(|trees| trees.len() <= MAX_WORKTREE_INVENTORY)
            .ok_or("invalid worktree inventory")?;
        let mut directories = vec![project.path.clone()];
        for tree in trees {
            if tree["nestedFolderMissing"].as_bool() == Some(true) {
                continue;
            }
            let directory = tree["serviceDirectory"]
                .as_str()
                .or_else(|| tree["directory"].as_str())
                .filter(|d| crate::server_path::absolute(d))
                .ok_or("invalid worktree directory")?;
            if !directories
                .iter()
                .any(|d| crate::server_path::same(d, directory))
            {
                directories.push(directory.into());
            }
        }
        Ok(directories)
    }
    /// Reads currently active (running) session IDs owned by `project` from `/api/session/active`.
    pub async fn active_sessions(&self, project: &Project) -> Result<ActiveSessions> {
        self.active_sessions_from(project, None).await
    }

    /// Reads paginated active session IDs starting after an optional server continuation cursor.
    pub async fn active_sessions_from(
        &self,
        project: &Project,
        initial_after: Option<&str>,
    ) -> Result<ActiveSessions> {
        const ACTIVE_SESSIONS_BUDGET: std::time::Duration = std::time::Duration::from_secs(45);
        const ACTIVE_SESSIONS_MAX_PAGES: usize = 16;
        let deadline = crate::runtime::Instant::now() + ACTIVE_SESSIONS_BUDGET;
        let mut ids = std::collections::HashSet::new();
        let mut seen_cursors = std::collections::HashSet::new();
        let mut had_unresolved = false;
        let mut after: Option<String> = initial_after.map(str::to_owned);
        if let Some(ref cursor) = after {
            seen_cursors.insert(cursor.clone());
        }
        let mut resume_cursor: Option<String> = None;
        for page_idx in 0..ACTIVE_SESSIONS_MAX_PAGES {
            let remaining = deadline.saturating_duration_since(crate::runtime::Instant::now());
            if remaining.is_zero() {
                if page_idx == 0 {
                    return Err("active session read timed out".into());
                }
                resume_cursor = after.take();
                break;
            }
            let url = format!(
                "{}workspaces/{}/instance/api/session/active",
                self.base, project.id
            );
            let mut req = self
                .client
                .get(url)
                .query(&[("paginated", "1")])
                .timeout(remaining);
            if let Some(cursor) = after.as_deref() {
                req = req.query(&[("after", cursor)]);
            }
            let response = match req.send().await {
                Ok(resp) => resp,
                Err(err) => {
                    if page_idx == 0 {
                        return Err(err.into());
                    }
                    // Preserve the cursor for the timed-out/failed later page so the caller
                    // can continue instead of restarting from page 1.
                    resume_cursor = after.take();
                    break;
                }
            };
            let status = response.status();
            if !status.is_success() {
                if page_idx == 0 {
                    if status.as_u16() == 400 && initial_after.is_some() {
                        return Err(Box::new(ActiveCursorRejected));
                    }
                    return Err(response.error_for_status().unwrap_err().into());
                }
                if status.as_u16() == 400 {
                    // Server rejected/evicted the cursor: force a fresh pass from page 1.
                    had_unresolved = true;
                    resume_cursor = None;
                } else {
                    resume_cursor = after.take();
                }
                break;
            }
            let body = match read_json(response).await {
                Ok(body) => body,
                Err(err) => {
                    if page_idx == 0 {
                        return Err(err);
                    }
                    resume_cursor = after.take();
                    break;
                }
            };
            let Some(active) = body.get("data").unwrap_or(&body).as_object() else {
                if page_idx == 0 {
                    return Err("invalid active session map".into());
                }
                had_unresolved = true;
                resume_cursor = None;
                break;
            };
            // Require explicit pagination acknowledgment (`paginated: true`) before treating a
            // response as authoritative for absence pruning; unacknowledged proxies (e.g. servers
            // that ignore `?paginated=1`) and malformed pagination fields stay positive-only.
            let acknowledged = body.get("paginated").and_then(Value::as_bool) == Some(true);
            if !acknowledged {
                had_unresolved = true;
            }
            // Always preserve unresolved ownership from any page even when pagination continues.
            let incomplete_flag = !matches!(
                body.get("incomplete"),
                None | Some(Value::Null) | Some(Value::Bool(false))
            );
            if incomplete_flag {
                had_unresolved = true;
            }
            let mut cursor_malformed = false;
            let next_cursor = match body.get("nextCursor") {
                None | Some(Value::Null) => None,
                Some(Value::String(c)) if !c.is_empty() && c.len() <= 256 => Some(c.clone()),
                _ => {
                    cursor_malformed = true;
                    had_unresolved = true;
                    None
                }
            };
            let mut overflowed = false;
            for id in active.keys() {
                if valid_id(id) && !id.starts_with("ses_cn_schedule_") {
                    if !ids.contains(id) && ids.len() >= MAX_ACTIVE_SESSIONS {
                        overflowed = true;
                        had_unresolved = true;
                        break;
                    }
                    ids.insert(id.clone());
                }
            }
            if overflowed || !acknowledged || cursor_malformed {
                resume_cursor = None;
                break;
            }
            if let Some(cursor) = next_cursor {
                if !seen_cursors.insert(cursor.clone()) {
                    had_unresolved = true;
                    resume_cursor = None;
                    break;
                }
                if page_idx + 1 >= ACTIVE_SESSIONS_MAX_PAGES {
                    resume_cursor = Some(cursor);
                    break;
                }
                after = Some(cursor);
                continue;
            }
            resume_cursor = None;
            break;
        }
        let complete = !had_unresolved && resume_cursor.is_none();
        Ok(ActiveSessions {
            ids,
            complete,
            next_cursor: resume_cursor,
            had_unresolved,
        })
    }
    async fn confirm_linked_directory_removed(
        &self,
        project: &Project,
        directory: &str,
        wave_fresh_dirs: &mut Option<Vec<String>>,
    ) -> bool {
        if crate::server_path::same(directory, &project.path) {
            return false;
        }
        let fresh = match wave_fresh_dirs {
            Some(dirs) => dirs,
            None => match self.session_directories_with_fresh(project, true).await {
                Ok(dirs) => wave_fresh_dirs.insert(dirs),
                Err(_) => return false,
            },
        };
        !fresh
            .iter()
            .any(|known| crate::server_path::same(known, directory))
    }
    pub async fn filter_sessions(
        &self,
        project: &Project,
        query: Option<&str>,
        directory: Option<&str>,
        archived: Option<bool>,
        continuation: Option<FilterCursor>,
    ) -> Result<FilterPage> {
        use std::collections::HashSet;
        if query.is_some_and(|query| query.is_empty() || query.len() > 4096) {
            return Err("invalid session search query".into());
        }
        let scoped_directory = directory.is_some();
        let mut rows = Vec::new();
        let mut ids = HashSet::new();
        let mut next = match continuation {
            Some(cursor) => cursor,
            None => FilterCursor {
                directories: match directory {
                    Some(directory) => vec![directory.to_owned()],
                    None => self.session_directories(project).await?,
                }
                .into(),
                pending_cursors: std::collections::VecDeque::new(),
                cursor: None,
                seen: HashSet::new(),
            },
        };
        let max_steps = if scoped_directory {
            10
        } else {
            FILTER_MAX_BATCHES_PER_CALL
        };
        for _ in 0..max_steps {
            if next.cursor.is_none()
                && next.directories.is_empty()
                && let Some((dir, cursor)) = next.pending_cursors.pop_front()
            {
                next.directories.push_front(dir);
                next.seen.clear();
                next.seen.insert(cursor.clone());
                next.cursor = Some(cursor);
            }
            if next.directories.is_empty() {
                break;
            }
            if !scoped_directory && next.cursor.is_none() && next.directories.len() > 2 {
                let mut batch = Vec::with_capacity(FILTER_DIRECTORY_CONCURRENCY);
                while batch.len() < FILTER_DIRECTORY_CONCURRENCY {
                    let Some(dir) = next.directories.pop_front() else {
                        break;
                    };
                    batch.push(dir);
                }
                let fetches: Vec<_> = batch
                    .iter()
                    .map(|dir| self.read_session_page(project, dir, query, None, false, archived))
                    .collect();
                let pages = crate::runtime::join_all(fetches).await;
                let mut wave_fresh_dirs: Option<Vec<String>> = None;
                for (dir, result) in batch.into_iter().zip(pages) {
                    let page = match result {
                        Ok(page) => page,
                        Err(err)
                            if err.is::<LocationUnavailable>()
                                && self
                                    .confirm_linked_directory_removed(
                                        project,
                                        &dir,
                                        &mut wave_fresh_dirs,
                                    )
                                    .await =>
                        {
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    rows.extend(page.members.into_iter().filter(|r| {
                        !r.session.id.starts_with("ses_cn_schedule_")
                            && ids.insert(r.session.id.clone())
                    }));
                    if let Some(cursor) = page.next {
                        next.pending_cursors.push_back((dir, cursor));
                    }
                }
                if rows.len() >= 200 {
                    break;
                }
                continue;
            }
            let Some(dir) = next.directories.front().cloned() else {
                break;
            };
            let page = match self
                .read_session_page(
                    project,
                    &dir,
                    query,
                    next.cursor.as_deref(),
                    false,
                    archived,
                )
                .await
            {
                Ok(page) => page,
                Err(err)
                    if !scoped_directory
                        && err.is::<LocationUnavailable>()
                        && self
                            .confirm_linked_directory_removed(project, &dir, &mut None)
                            .await =>
                {
                    next.directories.pop_front();
                    next.seen.clear();
                    next.cursor = None;
                    continue;
                }
                Err(err) => return Err(err),
            };
            rows.extend(page.members.into_iter().filter(|r| {
                !r.session.id.starts_with("ses_cn_schedule_") && ids.insert(r.session.id.clone())
            }));
            if let Some(cursor) = page.next {
                if next.seen.len() >= 128 || !next.seen.insert(cursor.clone()) {
                    return Err("invalid or excessive session search cursors".into());
                }
                next.cursor = Some(cursor);
            } else {
                next.directories.pop_front();
                next.seen.clear();
                next.cursor = None;
            }
            if !scoped_directory && rows.len() >= 200 && next.cursor.is_none() {
                break;
            }
        }
        Ok(FilterPage {
            rows,
            next: (!next.directories.is_empty() || !next.pending_cursors.is_empty())
                .then_some(next),
        })
    }

    /// Publish metadata only after the search owner accepts this query's complete result.
    pub fn publish_session_search(
        &self,
        project_id: &str,
        rows: &[inventory::Member],
        archive_read: &crate::http::SessionArchiveRead,
    ) {
        inventory::record_page_archived(&self.client, project_id, rows, archive_read);
        inventory::record_page_children(&self.client, project_id, rows);
        inventory::record_page_meta(&self.client, project_id, rows);
    }

    async fn primary_agent_model(
        &self,
        project: &Project,
        directory: Option<&str>,
    ) -> Option<Value> {
        let mut request = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/agent",
                self.base, project.id
            ))
            .timeout(std::time::Duration::from_secs(1));
        if let Some(dir) = directory.filter(|d| !crate::server_path::same(&project.path, d)) {
            request = request.query(&[("directory", dir)]);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = crate::backend::read_json_limited(response, 512 * 1024)
            .await
            .ok()?;
        let agents = body.get("data").unwrap_or(&body).as_array()?;
        let primary = agents.iter().find(|agent| {
            agent["mode"].as_str() != Some("subagent")
                && !agent["hidden"].as_bool().unwrap_or(false)
        })?;
        model_reference(&primary["model"])
    }
    pub async fn default_model(&self, project: &Project, directory: Option<&str>) -> Option<Value> {
        if let Some(model) = self.primary_agent_model(project, directory).await {
            return Some(model);
        }
        let mut request = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/model/default",
                self.base, project.id
            ))
            .timeout(std::time::Duration::from_secs(1));
        if let Some(dir) = directory.filter(|d| !crate::server_path::same(&project.path, d)) {
            request = request.query(&[("directory", dir)]);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = crate::backend::read_json_limited(response, 256 * 1024)
            .await
            .ok()?;
        model_reference(body.get("data").unwrap_or(&body))
    }
    pub async fn create_session(&self, project: &Project, title: &str) -> Result<Session> {
        self.create_session_with_model(project, title, None).await
    }
    pub async fn create_session_with_model(
        &self,
        project: &Project,
        title: &str,
        model: Option<&Value>,
    ) -> Result<Session> {
        if title.trim().is_empty() || title.len() > 512 {
            return Err("session title required".into());
        }
        let url = format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        );
        let mut body = json!({"title":title.trim(),"location":{"directory":project.path}});
        if let Some(model) = model {
            body["model"] = model.clone();
        }
        let mut response = self.client.post(&url).json(&body).send().await?;
        if model.is_some() && response.status() == reqwest::StatusCode::BAD_REQUEST {
            body.as_object_mut().map(|map| map.remove("model"));
            response = self.client.post(&url).json(&body).send().await?;
        }
        if matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(CreateRejected.into());
        }
        let data = read_json(response.error_for_status()?).await?;
        session(&data["data"], project)
    }
    pub async fn create_untitled_session(
        &self,
        project: &Project,
        directory: &str,
    ) -> Result<Session> {
        self.create_untitled_session_with_model(project, directory, None)
            .await
    }
    pub async fn create_untitled_session_with_model(
        &self,
        project: &Project,
        directory: &str,
        model: Option<&Value>,
    ) -> Result<Session> {
        let same_root = crate::server_path::same(&project.path, directory);
        let location = if same_root {
            project.path.as_str()
        } else {
            directory
        };
        let url = format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        );
        let mut body = json!({"location":{"directory":location}});
        if let Some(model) = model {
            body["model"] = model.clone();
        }
        let build = |body: &Value| {
            let mut request = self.client.post(&url);
            if !same_root {
                request = request.query(&[("directory", location)]);
            }
            request.json(body)
        };
        let mut response = build(&body).send().await?;
        if model.is_some() && response.status() == reqwest::StatusCode::BAD_REQUEST {
            body.as_object_mut().map(|map| map.remove("model"));
            response = build(&body).send().await?;
        }
        if matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(CreateRejected.into());
        }
        let data = read_json(response.error_for_status()?).await?;
        session_at(&data["data"], location)
    }
}
fn model_reference(data: &Value) -> Option<Value> {
    let id = data["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)?;
    let provider = data["providerID"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)?;
    Some(json!({"providerID": provider, "id": id}))
}
fn server_id(data: &Value) -> Result<String> {
    let id = data["serverId"].as_str().ok_or("invalid server identity")?;
    if data["apiContract"].as_u64() != Some(1)
        || id.trim().is_empty()
        || id.encode_utf16().count() > 512
        || id.chars().any(char::is_control)
    {
        return Err("invalid server identity".into());
    }
    Ok(id.to_owned())
}
fn claim(request_id: &str) -> Result<&str> {
    let request_id = request_id.trim();
    if request_id.is_empty() || request_id.encode_utf16().count() > 128 {
        return Err("invalid workspace creation request".into());
    }
    Ok(request_id)
}
fn no_content(response: reqwest::Response) -> Result<()> {
    let response = response.error_for_status()?;
    if response.status() != reqwest::StatusCode::NO_CONTENT {
        return Err("invalid workspace release acknowledgement".into());
    }
    Ok(())
}
fn project(data: &Value) -> Result<Project> {
    let id = data["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .ok_or("invalid workspace id")?;
    let path = data["location"]["directory"]
        .as_str()
        .filter(|v| crate::server_path::absolute(v))
        .ok_or("invalid workspace location")?;
    if data["location"].get("workspaceID").is_some() {
        return Err("foreign workspace location".into());
    }
    Ok(Project {
        id: id.into(),
        path: path.into(),
        temporary: data["temporary"].as_bool().unwrap_or(false),
    })
}
fn session(data: &Value, project: &Project) -> Result<Session> {
    session_at(data, &project.path)
}
fn session_at(data: &Value, directory: &str) -> Result<Session> {
    let id = data["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .ok_or("invalid session id")?;
    if !data["location"]["directory"]
        .as_str()
        .is_some_and(|p| crate::server_path::same(p, directory))
        || data["location"].get("workspaceID").is_some()
    {
        return Err("foreign session location".into());
    }
    let title = data["title"].as_str().unwrap_or("");
    if title.len() > 4096 {
        return Err("oversized session title".into());
    }
    Ok(Session {
        id: id.into(),
        title: title.into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_admits_windows_and_posix_locations_without_client_os_assumptions() {
        for path in [r"D:\Project", r"\\Server\Share\Project", "/Project"] {
            let project =
                project(&json!({"id":"workspace", "location":{"directory":path}})).unwrap();
            assert!(
                session(
                    &json!({"id":"session", "location":{"directory":path}}),
                    &project
                )
                .is_ok()
            );
        }
        let project = Project {
            id: "workspace".into(),
            path: r"D:\Project".into(),
            temporary: false,
        };
        assert!(
            session(
                &json!({"id":"session", "location":{"directory":"d:/PROJECT/"}}),
                &project
            )
            .is_ok()
        );
    }
    #[test]
    fn foreign_locations_and_native_workspace_scopes_are_rejected() {
        let project = Project {
            id: "workspace".into(),
            path: "/Project".into(),
            temporary: false,
        };
        for path in [
            "/project",
            "/Project/nested",
            "/other",
            r"C:\Project",
            "relative",
        ] {
            assert!(
                session(
                    &json!({"id":"session", "location":{"directory":path}}),
                    &project
                )
                .is_err()
            );
        }
        for workspace in [json!("foreign"), Value::Null] {
            let location = json!({"directory":"/Project", "workspaceID":workspace});
            assert!(session(&json!({"id":"session", "location":location}), &project).is_err());
            assert!(super::project(&json!({"id":"workspace", "location":location})).is_err());
        }
        assert!(
            super::project(&json!({"id":"workspace", "location":{"directory":"relative"}}))
                .is_err()
        );
    }

    #[test]
    fn project_decodes_temporary_flag_with_false_default() {
        let temp = project(&json!({
            "id": "ws-temp",
            "location": {"directory": "/tmp/ws"},
            "temporary": true
        }))
        .unwrap();
        assert!(temp.temporary);
        let normal = project(&json!({
            "id": "ws-normal",
            "location": {"directory": "/tmp/ws"}
        }))
        .unwrap();
        assert!(!normal.temporary);
        let malformed = project(&json!({
            "id": "ws-bad",
            "location": {"directory": "/tmp/ws"},
            "temporary": "yes"
        }))
        .unwrap();
        assert!(!malformed.temporary);
    }

    #[test]
    fn inventory_decode_extracts_latest_session_activity_timestamp() {
        let page = inventory::decode_page(&json!({
            "data": [
                {
                    "id": "ses_long",
                    "title": "Long synthetic history",
                    "location": {"directory": "/tmp/ws"},
                    "time": {"created": 1, "busy": 0, "idle": 1}
                },
                {
                    "id": "ses_short",
                    "title": "Short conversation",
                    "location": {"directory": "/tmp/ws"},
                    "time": {"created": 1, "busy": 0, "idle": 1}
                },
                {
                    "id": "ses_recent",
                    "title": "Recent activity",
                    "location": {"directory": "/tmp/ws"},
                    "time": {"created": 1, "updated": 500}
                }
            ],
            "cursor": {}
        }))
        .unwrap();
        let mut rows: Vec<_> = page
            .members
            .into_iter()
            .map(|m| (m.updated, m.session))
            .collect();
        sort_root_sessions(&mut rows);
        let ordered: Vec<_> = rows.into_iter().map(|(ts, s)| (ts, s.id)).collect();
        assert_eq!(
            ordered,
            vec![
                (500, "ses_recent".into()),
                (1, "ses_short".into()),
                (1, "ses_long".into()),
            ]
        );
    }
}
