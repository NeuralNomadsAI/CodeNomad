use crate::{
    Receiver,
    backend::{Backend, HistoryFence, read_bytes_limited, read_json_limited},
    catalog::require_success,
    history::{Result, valid_id},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, time::Duration};

mod cleanup;
pub use cleanup::{CleanupOutcome, CleanupPlan, CleanupSelection};

const DEADLINE: Duration = Duration::from_secs(15);
const COMPACT_DEADLINE: Duration = Duration::from_secs(60);
const BATCH_PRUNE_DEADLINE: Duration = Duration::from_secs(30);
const PRUNE_BATCH_SIZE: usize = 512;
const LEGACY_PRUNE_BATCH_SIZE: usize = 16;
const RECORD_LIMIT: usize = 256 * 1024;
const BATCH_PRUNE_LIMIT: usize = 512 * 1024;
const LIST_LIMIT: usize = 24 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPruneCandidate {
    pub message_id: String,
    pub revision: String,
    pub tool_count: u64,
    pub reasoning_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPrunePlan {
    pub candidates: Vec<SessionPruneCandidate>,
    pub tool_count: usize,
    pub reasoning_count: usize,
    pub skipped: usize,
}

#[derive(Debug)]
pub struct PruneBlocked(pub String);

impl std::fmt::Display for PruneBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PruneBlocked {}

#[derive(Debug)]
pub struct PruneUnavailable;

impl std::fmt::Display for PruneUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session pruning is unavailable")
    }
}

impl std::error::Error for PruneUnavailable {}

fn prune_response(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(PruneUnavailable.into());
    }
    Ok(response.error_for_status()?)
}

pub struct PrunePreview {
    connection: crate::http::Http,
    workspace: String,
    session: String,
    directory: Option<String>,
    message: String,
    revision: String,
    indexes: Vec<u64>,
    tools: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrunePartIdentity {
    Tool {
        id: String,
    },
    Reasoning {
        text: String,
        truncated_units: Option<usize>,
        created: Option<u64>,
        completed: Option<u64>,
    },
}

impl PrunePartIdentity {
    fn kind_str(&self) -> &'static str {
        match self {
            Self::Tool { .. } => "tool",
            Self::Reasoning { .. } => "reasoning",
        }
    }

    fn matches_native_part(&self, part: &Value) -> bool {
        match self {
            Self::Tool { id } => {
                part["type"].as_str() == Some("tool") && part["id"].as_str() == Some(id.as_str())
            }
            Self::Reasoning {
                text,
                truncated_units,
                created,
                completed,
            } => {
                if part["type"].as_str() != Some("reasoning") {
                    return false;
                }
                let server_text = part["text"].as_str().unwrap_or("");
                let text_matches = match truncated_units {
                    None => server_text == text.as_str(),
                    Some(total_units) => {
                        server_text.starts_with(text.as_str())
                            && server_text.encode_utf16().count() == *total_units
                    }
                };
                text_matches
                    && part["time"]["created"].as_u64() == *created
                    && part["time"]["completed"].as_u64() == *completed
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrunePartTarget {
    pub message_id: String,
    pub identity: PrunePartIdentity,
}

impl PrunePreview {
    pub fn message_id(&self) -> &str {
        &self.message
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.tools, self.indexes.len() - self.tools)
    }
}

fn verified_user_text(
    mut wire: Value,
    session: &str,
    message: &str,
    expected: [u8; 32],
) -> Result<String> {
    let foreign = |record: &Value| record.get("sessionID").is_some_and(|id| id != session);
    if foreign(&wire) {
        return Err("unexpected user message session".into());
    }
    let mut row = wire.get_mut("data").map(Value::take).unwrap_or(wire);
    if !row.is_object() || row["id"] != message || row["type"] != "user" || foreign(&row) {
        return Err("unexpected user message".into());
    }
    let Value::String(text) = row["text"].take() else {
        return Err("missing user message text".into());
    };
    if Sha256::digest(text.as_bytes())[..] != expected {
        return Err("user message changed".into());
    }
    Ok(text)
}

impl Backend {
    fn action_session(&self) -> Result<String> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid session action scope".into());
        }
        Ok(format!(
            "{}workspaces/{}/instance/api/session/{}",
            self.base, self.workspace, self.session
        ))
    }

    pub async fn user_message_text(&self, message: &crate::Message) -> Result<String> {
        if message.role != "user" || !valid_id(&message.id) {
            return Err("invalid user message target".into());
        }
        let Some(expected) = message.truncated_user_digest() else {
            return Ok(message.body.clone());
        };
        let fence = self.history_fence();
        if !fence.is_current() {
            return Err("user message scope expired".into());
        }
        let response = self
            .client
            .get(format!("{}/message/{}", self.action_session()?, message.id))
            .timeout(DEADLINE)
            .send()
            .await?;
        let response = require_success(response)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err("user message unavailable".into());
        }
        // The exact route can include the original attachments inline.
        let wire = read_json_limited(response, 2 * crate::prompt::MAX_BODY_BYTES).await?;
        let text = verified_user_text(wire, &self.session, &message.id, expected)?;
        if !fence.is_current() {
            return Err("user message scope expired".into());
        }
        Ok(text)
    }

    pub async fn staged_revert(&self) -> Result<Option<String>> {
        let response = self
            .client
            .get(self.action_session()?)
            .timeout(DEADLINE)
            .send()
            .await?;
        let record = read_json_limited(require_success(response)?, RECORD_LIMIT).await?;
        let record = record.get("data").unwrap_or(&record);
        if record["id"] != self.session {
            return Err("unexpected session in revert read".into());
        }
        match &record["revert"] {
            Value::Null => Ok(None),
            value => value["messageID"]
                .as_str()
                .filter(|id| valid_id(id))
                .map(|id| Some(id.into()))
                .ok_or_else(|| "invalid revert boundary".into()),
        }
    }

    fn action_experimental_session(&self) -> Result<String> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid session action scope".into());
        }
        Ok(format!(
            "{}workspaces/{}/instance/api/experimental/session/{}",
            self.base, self.workspace, self.session
        ))
    }

    async fn post_stage_message_revert(
        &self,
        url: &str,
        message: &str,
        timeout: Duration,
    ) -> Result<reqwest::Response> {
        Ok(self
            .client
            .post(url)
            .timeout(timeout)
            .json(&json!({"messageID": message}))
            .send()
            .await?)
    }

    pub async fn stage_message_revert(
        &self,
        message: &str,
        fence: &HistoryFence,
        cancelled: &Receiver<()>,
    ) -> Result<()> {
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let session_url = self.action_session()?;
        let stage_url = format!("{session_url}/revert/stage");
        let deadline = crate::runtime::Instant::now() + DEADLINE;
        // Check before every dispatch; a receipt already in flight must settle.
        let authorize = || -> Result<Duration> {
            if cancelled.is_closed() || !fence.is_current() {
                return Err("message action scope expired".into());
            }
            let left = deadline.saturating_duration_since(crate::runtime::Instant::now());
            if left.is_zero() {
                Err("message revert timed out".into())
            } else {
                Ok(left)
            }
        };
        let response = self
            .post_stage_message_revert(&stage_url, message, authorize()?)
            .await?;
        let response = if response.status() == reqwest::StatusCode::CONFLICT {
            let status = response.status();
            let err_url = response.url().clone();
            let body = read_json_limited(response, RECORD_LIMIT).await.ok();
            let is_session_busy = body.as_ref().is_some_and(|value| {
                value.get("_tag").and_then(Value::as_str) == Some("SessionBusyError")
                    || value
                        .get("error")
                        .and_then(|e| e.get("_tag"))
                        .and_then(Value::as_str)
                        == Some("SessionBusyError")
            });
            if !is_session_busy {
                return Err(format!("HTTP {status} for {err_url}").into());
            }
            // Match Solid `stageSessionRevert`: only interrupt when the server reports
            // `SessionBusyError`, wait for execution cleanup to settle, then retry once.
            let interrupt = self
                .client
                .post(format!("{session_url}/interrupt"))
                .timeout(authorize()?)
                .json(&json!({"resume": false}))
                .send()
                .await?;
            require_success(interrupt)?;
            let wait = self
                .client
                .post(format!("{}/wait", self.action_experimental_session()?))
                .timeout(authorize()?)
                .send()
                .await?;
            require_success(wait)?;
            self.post_stage_message_revert(&stage_url, message, authorize()?)
                .await?
        } else {
            response
        };
        let record = read_json_limited(require_success(response)?, RECORD_LIMIT).await?;
        if record["data"]["messageID"] != message {
            return Err("unexpected staged revert receipt".into());
        }
        Ok(())
    }

    pub async fn clear_message_revert(&self) -> Result<()> {
        let response = self
            .client
            .delete(format!("{}/revert", self.action_session()?))
            .timeout(DEADLINE)
            .send()
            .await?;
        if require_success(response)?.status().as_u16() != 204 {
            return Err("unexpected clear revert receipt".into());
        }
        Ok(())
    }

    pub async fn compact_session(&self) -> Result<()> {
        let response = self
            .client
            .post(format!("{}/compact", self.action_session()?))
            .timeout(COMPACT_DEADLINE)
            .json(&json!({}))
            .send()
            .await?;
        crate::catalog::require_success(response)?;
        Ok(())
    }

    pub async fn fork_after_message(&self, message: &str, cancel: &Receiver<()>) -> Result<String> {
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let url = self.action_session()?;
        let deadline = crate::runtime::Instant::now() + DEADLINE;
        let mut successor: Option<String> = None;
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            if cancel.is_closed() {
                return Err("fork selection expired".into());
            }
            let mut request = self
                .client
                .get(format!("{url}/message"))
                .timeout(deadline.saturating_duration_since(crate::runtime::Instant::now()))
                .query(&[("limit", "200")]);
            request = match &cursor {
                Some(cursor) => request.query(&[("cursor", cursor)]),
                None => request.query(&[("order", "desc")]),
            };
            let page =
                read_json_limited(request.send().await?.error_for_status()?, LIST_LIMIT).await?;
            for row in page["data"]
                .as_array()
                .filter(|rows| rows.len() <= 200)
                .ok_or("invalid fork page")?
            {
                let id = row["id"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or("invalid fork message id")?;
                if id == message {
                    if cancel.is_closed()
                        || row["type"] == "assistant" && row["time"]["completed"].is_null()
                    {
                        return Err("fork selection no longer available".into());
                    }
                    if crate::runtime::Instant::now() >= deadline {
                        return Err("fork read timed out".into());
                    }
                    let body = successor
                        .as_ref()
                        .map_or_else(|| json!({}), |id| json!({"before":id}));
                    let response = self
                        .client
                        .post(format!("{url}/fork"))
                        .timeout(DEADLINE)
                        .json(&body)
                        .send()
                        .await?;
                    let reply =
                        read_json_limited(response.error_for_status()?, RECORD_LIMIT).await?;
                    let fork = &reply["data"];
                    let id = fork["id"]
                        .as_str()
                        .filter(|id| *id != self.session && valid_id(id))
                        .ok_or("invalid fork receipt")?;
                    let (boundary_kind, boundary_id) = successor
                        .as_deref()
                        .map_or(("through", message), |id| ("before", id));
                    if fork["fork"]["sessionID"] != self.session {
                        return Err("unexpected fork receipt".into());
                    }
                    if fork["fork"]["boundary"]["type"] != boundary_kind
                        || fork["fork"]["boundary"]["messageID"] != boundary_id
                    {
                        self.client
                            .delete(format!(
                                "{}workspaces/{}/instance/api/session/{id}",
                                self.base, self.workspace
                            ))
                            .timeout(DEADLINE)
                            .send()
                            .await?
                            .error_for_status()?;
                        return Err("fork boundary changed".into());
                    }
                    return Ok(id.into());
                }
                successor = Some(id.into());
            }
            let next = page["cursor"]["next"]
                .as_str()
                .filter(|next| !next.is_empty() && next.len() <= 4096)
                .ok_or("fork target not found")?;
            if seen.len() >= 64
                || !seen.insert(next.to_owned())
                || crate::runtime::Instant::now() >= deadline
            {
                return Err("fork page budget reached".into());
            }
            cursor = Some(next.to_owned());
        }
    }

    pub async fn preview_message_prune(&self, message: &str) -> Result<PrunePreview> {
        self.action_session()?;
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let url = format!(
            "{}api/workspaces/{}/session-pruning/preview",
            self.base, self.workspace
        );
        let response = self
            .client
            .post(url)
            .timeout(DEADLINE)
            .json(&json!({"sessionID":self.session,"messageID":message}))
            .send()
            .await?;
        let reply = read_json_limited(prune_response(response)?, LIST_LIMIT).await?;
        if reply["status"] != "preview" || reply["liveMutation"] != true {
            return Err("pruning unavailable".into());
        }
        let revision = revision(&reply).ok_or("invalid prune revision")?;
        let mut indexes = HashSet::new();
        let mut tools = 0;
        for part in reply["parts"]
            .as_array()
            .filter(|parts| !parts.is_empty() && parts.len() <= 100_001)
            .ok_or("invalid prune parts")?
        {
            let index = part["index"]
                .as_u64()
                .filter(|index| *index <= 100_000)
                .ok_or("invalid prune index")?;
            if !matches!(part["type"].as_str(), Some("tool" | "reasoning"))
                || !indexes.insert(index)
            {
                return Err("invalid prune selection".into());
            }
            tools += usize::from(part["type"] == "tool");
        }
        let mut indexes: Vec<_> = indexes.into_iter().collect();
        indexes.sort_unstable();
        Ok(PrunePreview {
            connection: self.client.clone(),
            workspace: self.workspace.clone(),
            session: self.session.clone(),
            directory: self.session_directory.clone(),
            message: message.into(),
            revision: revision.into(),
            indexes,
            tools,
        })
    }

    pub async fn prune_message(&self, preview: PrunePreview) -> Result<()> {
        self.action_session()?;
        if !preview.connection.same_connection(&self.client)
            || preview.workspace != self.workspace
            || preview.session != self.session
            || preview.directory != self.session_directory
        {
            return Err("pruning preview belongs to another conversation".into());
        }
        let url = format!(
            "{}api/workspaces/{}/session-pruning/prune",
            self.base, self.workspace
        );
        let response = self.client.post(url).timeout(DEADLINE)
            .json(&json!({"sessionID":self.session,"messageID":preview.message,"revision":preview.revision,"indexes":preview.indexes}))
            .send().await?;
        let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
        if reply["status"] != "pruned"
            || reply["messageID"] != preview.message
            || reply["removedCount"].as_u64() != Some(preview.indexes.len() as u64)
            || revision(&reply).is_none()
        {
            return Err("pruning not confirmed".into());
        }
        Ok(())
    }

    pub async fn prune_selected_parts(
        &self,
        targets: &[PrunePartTarget],
        cancel: &Receiver<()>,
    ) -> Result<()> {
        let session_url = self.action_session()?;
        if targets.is_empty() {
            return Err("invalid prune selection".into());
        }
        let mut ordered_messages: Vec<String> = Vec::new();
        let mut by_message: std::collections::HashMap<String, Vec<PrunePartIdentity>> =
            std::collections::HashMap::new();
        for target in targets {
            if !valid_id(&target.message_id) {
                return Err("invalid message action target".into());
            }
            if let PrunePartIdentity::Tool { id } = &target.identity
                && id.is_empty()
            {
                return Err("invalid message action target".into());
            }
            let entry = by_message
                .entry(target.message_id.clone())
                .or_insert_with(|| {
                    ordered_messages.push(target.message_id.clone());
                    Vec::new()
                });
            if !entry.contains(&target.identity) {
                entry.push(target.identity.clone());
            }
        }
        let preview_url = format!(
            "{}api/workspaces/{}/session-pruning/preview",
            self.base, self.workspace
        );
        for message_id in ordered_messages {
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            let wanted = by_message.remove(&message_id).unwrap_or_default();
            // Capture the authoritative CAS revision before reading the native message:
            // if the message mutates between preview and read (or before prune), the
            // server CAS check on `rev` rejects the write fail-closed.
            let response = self
                .client
                .post(&preview_url)
                .timeout(DEADLINE)
                .json(&json!({"sessionID": self.session, "messageID": message_id}))
                .send()
                .await?;
            let reply = read_json_limited(prune_response(response)?, LIST_LIMIT).await?;
            if reply["status"] != "preview" || reply["liveMutation"] != true {
                return Err("pruning unavailable".into());
            }
            let rev = revision(&reply).ok_or("invalid prune revision")?;
            let mut available = std::collections::HashMap::new();
            for part in reply["parts"]
                .as_array()
                .filter(|parts| !parts.is_empty() && parts.len() <= 100_001)
                .ok_or("invalid prune parts")?
            {
                let index = part["index"]
                    .as_u64()
                    .filter(|index| *index <= 100_000)
                    .ok_or("invalid prune index")?;
                let kind = part["type"]
                    .as_str()
                    .filter(|kind| matches!(*kind, "tool" | "reasoning"))
                    .ok_or("invalid prune selection")?;
                if available.insert(index, kind).is_some() {
                    return Err("invalid prune selection".into());
                }
            }
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            let message_response = self
                .client
                .get(format!("{session_url}/message/{message_id}"))
                .timeout(DEADLINE)
                .send()
                .await?;
            let message_record =
                read_json_limited(message_response.error_for_status()?, LIST_LIMIT).await?;
            let message = message_record.get("data").unwrap_or(&message_record);
            if message["type"].as_str() != Some("assistant")
                || message["time"]["completed"].is_null()
            {
                return Err("pruning selection changed".into());
            }
            let content = message["content"]
                .as_array()
                .filter(|parts| parts.len() <= 100_001)
                .ok_or("invalid message content")?;
            let mut observed = std::collections::HashMap::new();
            for (index, part) in content.iter().enumerate() {
                if let Some(kind) = part["type"]
                    .as_str()
                    .filter(|kind| matches!(*kind, "tool" | "reasoning"))
                {
                    observed.insert(index as u64, kind);
                }
            }
            if observed != available {
                return Err("pruning selection changed".into());
            }
            let mut indexes = Vec::with_capacity(wanted.len());
            let mut seen_indexes = HashSet::with_capacity(wanted.len());
            let mut tools = 0usize;
            for identity in &wanted {
                let mut found: Option<u64> = None;
                for (index, part) in content.iter().enumerate() {
                    if identity.matches_native_part(part) {
                        if found.is_some() {
                            return Err("pruning selection changed".into());
                        }
                        found = Some(index as u64);
                    }
                }
                let Some(index) = found else {
                    return Err("pruning selection changed".into());
                };
                if available.get(&index).copied() != Some(identity.kind_str())
                    || !seen_indexes.insert(index)
                {
                    return Err("pruning selection changed".into());
                }
                indexes.push(index);
                tools += usize::from(identity.kind_str() == "tool");
            }
            indexes.sort_unstable();
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            self.prune_message(PrunePreview {
                connection: self.client.clone(),
                workspace: self.workspace.clone(),
                session: self.session.clone(),
                directory: self.session_directory.clone(),
                message: message_id,
                revision: rev.into(),
                indexes,
                tools,
            })
            .await?;
        }
        Ok(())
    }

    /// Walk `POST /api/workspaces/:id/session-history/query` (`purpose: "prune"`) across the
    /// entire session to plan technical-part pruning, matching Solid's `planSessionTechnicalPartDeletion`.
    pub async fn plan_session_prune(&self) -> Result<SessionPrunePlan> {
        self.action_session()?;
        let url = format!(
            "{}api/workspaces/{}/session-history/query",
            self.base, self.workspace
        );
        let mut candidates = Vec::new();
        let mut tool_count = 0usize;
        let mut reasoning_count = 0usize;
        let mut skipped = 0usize;
        let mut cursor: Option<String> = None;
        let mut seen_cursors = HashSet::new();
        // A page can contain just one expensive row. Charge the retained plan
        // and cursor fingerprints, not the directory repeated in each token.
        let mut remaining = LIST_LIMIT;
        loop {
            let mut body = json!({
                "sessionID": self.session,
                "purpose": "prune",
                "query": "",
                "includeTechnical": true,
            });
            if let Some(c) = &cursor {
                body["cursor"] = Value::String(c.clone());
            }
            let response = self
                .client
                .post(&url)
                .timeout(DEADLINE)
                .json(&body)
                .send()
                .await?;
            let bytes = read_bytes_limited(prune_response(response)?, RECORD_LIMIT).await?;
            let reply: Value = serde_json::from_slice(&bytes)?;
            match reply["status"].as_str() {
                Some("page") => {
                    let token_len = reply["cursor"].as_str().map_or(0, str::len);
                    remaining = remaining
                        .checked_sub(bytes.len() - token_len)
                        .ok_or("session prune plan too large")?;
                    skipped =
                        skipped.saturating_add(reply["skipped"].as_u64().unwrap_or(0) as usize);
                    if let Some(items) = reply["candidates"].as_array() {
                        for item in items {
                            let message_id = item["messageID"]
                                .as_str()
                                .filter(|id| valid_id(id))
                                .ok_or("invalid prune candidate message id")?;
                            let rev = revision(item).ok_or("invalid prune candidate revision")?;
                            let tools = item["toolCount"].as_u64().unwrap_or(0);
                            let reasoning = item["reasoningCount"].as_u64().unwrap_or(0);
                            if tools + reasoning > 0 {
                                tool_count = tool_count.saturating_add(tools as usize);
                                reasoning_count =
                                    reasoning_count.saturating_add(reasoning as usize);
                                candidates.push(SessionPruneCandidate {
                                    message_id: message_id.to_owned(),
                                    revision: rev.to_owned(),
                                    tool_count: tools,
                                    reasoning_count: reasoning,
                                });
                            }
                        }
                    }
                    match reply.get("cursor") {
                        Some(Value::String(next_cursor)) if !next_cursor.is_empty() => {
                            let fingerprint = Sha256::digest(next_cursor.as_bytes());
                            remaining = remaining
                                .checked_sub(fingerprint.len())
                                .ok_or("session prune plan too large")?;
                            if !seen_cursors.insert(fingerprint) {
                                return Err(PruneBlocked("conflict".into()).into());
                            }
                            cursor = Some(next_cursor.clone());
                        }
                        Some(Value::Null) => {
                            return Ok(SessionPrunePlan {
                                candidates,
                                tool_count,
                                reasoning_count,
                                skipped,
                            });
                        }
                        _ => return Err("invalid session prune cursor".into()),
                    }
                }
                Some("blocked") => {
                    let reason = reply["reason"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("unavailable");
                    return Err(PruneBlocked(reason.to_owned()).into());
                }
                _ => return Err("unexpected session prune plan response".into()),
            }
        }
    }

    /// Execute `POST /api/workspaces/:id/session-history/prune` in bounded batches of up to 512
    /// candidates (falling back to 16-candidate chunks if an older server rejects the larger batch),
    /// recording each verified batch even if a later request fails.
    async fn execute_session_prune(
        &self,
        candidates: &[SessionPruneCandidate],
        only: Option<&str>,
        outcome: &mut CleanupOutcome,
    ) -> Result<()> {
        self.action_session()?;
        let url = format!(
            "{}api/workspaces/{}/session-history/prune",
            self.base, self.workspace
        );
        let mut batch_size = PRUNE_BATCH_SIZE;
        let mut offset = 0usize;
        while offset < candidates.len() {
            let end = (offset + batch_size).min(candidates.len());
            let chunk = &candidates[offset..end];
            let payload: Vec<Value> = chunk
                .iter()
                .map(|c| {
                    json!({
                        "messageID": c.message_id,
                        "revision": c.revision,
                        "toolCount": c.tool_count,
                        "reasoningCount": c.reasoning_count,
                    })
                })
                .collect();
            let mut body = json!({ "sessionID": self.session, "candidates": payload });
            if let Some(kind) = only {
                body["only"] = json!(kind);
            }
            let response = self
                .client
                .post(&url)
                .timeout(BATCH_PRUNE_DEADLINE)
                .json(&body)
                .send()
                .await?;
            if matches!(
                response.status(),
                reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::PAYLOAD_TOO_LARGE
            ) && only.is_none()
                && chunk.len() > LEGACY_PRUNE_BATCH_SIZE
            {
                batch_size = LEGACY_PRUNE_BATCH_SIZE;
                continue;
            }
            let reply = read_json_limited(prune_response(response)?, BATCH_PRUNE_LIMIT).await?;
            let results = reply["results"]
                .as_array()
                .ok_or("invalid batch prune response")?;
            if results.len() != chunk.len() {
                return Err("incomplete batch prune response".into());
            }
            let mut failed = 0;
            for (entry, candidate) in results.iter().zip(chunk) {
                if entry["messageID"] != candidate.message_id {
                    return Err("unexpected batch prune receipt".into());
                }
                let res = &entry["result"];
                if res["status"].as_str() == Some("blocked") {
                    failed += 1;
                } else if res["status"] != "pruned" || res["messageID"] != candidate.message_id {
                    return Err("unexpected batch prune result".into());
                }
            }
            outcome.failed += failed;
            outcome.pruned += chunk.len() - failed;
            offset = end;
        }
        Ok(())
    }
}

fn revision(value: &Value) -> Option<&str> {
    value["revision"].as_str().filter(|rev| {
        rev.len() == 64
            && rev
                .bytes()
                .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[test]
    fn user_text_refuses_another_prompt_or_a_changed_suffix() {
        let expected = Sha256::digest(b"prefix:original").into();
        let row = json!({"id":"m","type":"user","sessionID":"s","text":"prefix:original"});
        let read = |value| verified_user_text(value, "s", "m", expected);
        assert_eq!(read(row.clone()).unwrap(), "prefix:original");
        for invalid in [
            Value::Null,
            json!({"data":null}),
            json!({"data":[]}),
            json!({"data":1}),
        ] {
            assert!(read(invalid).is_err());
        }
        for (key, value) in [
            ("id", "other"),
            ("sessionID", "other"),
            ("type", "assistant"),
            ("text", "prefix:"),
            ("text", "prefix:modified"),
        ] {
            let mut changed = row.clone();
            changed[key] = json!(value);
            assert!(read(json!({"data":changed})).is_err());
        }
    }

    fn candidates(count: usize) -> Vec<SessionPruneCandidate> {
        let rev = "a".repeat(64);
        (0..count)
            .map(|i| SessionPruneCandidate {
                message_id: format!("m-{i}"),
                revision: rev.clone(),
                tool_count: 1,
                reasoning_count: 1,
            })
            .collect()
    }

    async fn read_request_json(stream: &mut tokio::net::TcpStream) -> Value {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = std::str::from_utf8(&buf[..header_end]).unwrap();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_length {
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
        }
        serde_json::from_slice(&buf[header_end..header_end + content_length]).unwrap()
    }

    async fn write_json(stream: &mut tokio::net::TcpStream, status: u16, body: &Value) {
        let bytes = serde_json::to_vec(body).unwrap();
        let head = format!(
            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&bytes).await.unwrap();
    }

    #[test]
    fn session_prune_includes_candidates_beyond_512_pages() {
        let route = "POST /api/workspaces/workspace/session-history/query HTTP/1.1";
        let mut request = json!({
            "sessionID":"session", "query":"", "includeTechnical":true, "purpose":"prune"
        });
        let mut steps = Vec::new();
        for page in 0..=512 {
            let next = (page < 512).then(|| format!("cursor-{}", page + 1));
            let reply = json!({
                "status":"page", "scanned":32, "skipped":1, "cursor":next,
                "candidates":[{"messageID":format!("m-{page}"), "revision":"a".repeat(64),
                    "toolCount":1, "reasoningCount":1}]
            });
            steps.push((route, Some(request.clone()), reply, false));
            request["cursor"] = json!(next);
        }
        crate::timeline::tests::http_probe(steps, async |backend, _| {
            let plan = backend.plan_session_prune().await.unwrap();
            assert_eq!(plan.candidates, candidates(513));
            assert_eq!(
                (plan.tool_count, plan.reasoning_count, plan.skipped),
                (513, 513, 513)
            );
        });
    }

    #[test]
    fn cleanup_keeps_confirmed_prunes_when_the_next_batch_is_unauthorized() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(read_request_json(&mut stream).await["scope"], "older");
                write_json(&mut stream, 404, &Value::Null).await;

                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(read_request_json(&mut stream).await["purpose"], "prune");
                let rows: Vec<_> = (0..513)
                    .map(|i| {
                        json!({"messageID":format!("m-{i}"), "revision":"a".repeat(64),
                        "toolCount":1, "reasoningCount":0})
                    })
                    .collect();
                let page = json!({"status":"page","cursor":null,"candidates":rows});
                write_json(&mut stream, 200, &page).await;

                let (mut stream, _) = listener.accept().await.unwrap();
                let first = read_request_json(&mut stream).await;
                assert_eq!(first["only"], "tool");
                assert_eq!(first["candidates"], json!(&rows[..512]));
                let results: Vec<_> = rows[..512]
                    .iter()
                    .map(|row| {
                        let id = &row["messageID"];
                        json!({"messageID":id,"result":{"status":"pruned","messageID":id,
                        "removedCount":1,"revision":"b".repeat(64)}})
                    })
                    .collect();
                write_json(&mut stream, 200, &json!({"results":results})).await;

                let (mut stream, _) = listener.accept().await.unwrap();
                let last = read_request_json(&mut stream).await;
                assert_eq!(last["only"], "tool");
                assert_eq!(last["candidates"], json!(&rows[512..]));
                write_json(&mut stream, 401, &Value::Null).await;
            });
            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let plan = backend.preview_cleanup().await.unwrap();
            let choice = CleanupSelection {
                reasoning: false,
                ..Default::default()
            };
            let outcome = backend.apply_cleanup(plan, choice).await;
            server.await.unwrap();
            assert!(crate::http::is_unauthorized(
                outcome.error.as_ref().unwrap()
            ));
            assert_eq!((outcome.pruned, outcome.failed), (512, 0));
        });
    }

    #[test]
    fn execute_session_prune_sends_single_batch_and_falls_back_on_legacy_cap() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // 1. Single request for 25 candidates.
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let req = read_request_json(&mut stream).await;
                let items = req["candidates"].as_array().unwrap();
                assert_eq!(items.len(), 25);
                let results: Vec<Value> = items
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        if i == 5 {
                            json!({ "messageID": c["messageID"], "result": { "status": "blocked", "reason": "conflict" } })
                        } else {
                            json!({ "messageID": c["messageID"], "result": { "status": "pruned", "messageID": c["messageID"], "revision": "b".repeat(64), "removedCount": 2 } })
                        }
                    })
                    .collect();
                write_json(&mut stream, 200, &json!({ "results": results })).await;
            });
            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "ws_1".into();
            backend.session = "ses_1".into();
            let mut outcome = CleanupOutcome::default();
            backend.execute_session_prune(&candidates(25), None, &mut outcome).await.unwrap();
            assert_eq!((outcome.pruned, outcome.failed), (24, 1));
            server.await.unwrap();

            // 2. Legacy server rejecting >16 candidates with 413 falls back to 16-candidate chunks.
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let mut seen = Vec::new();
                for _ in 0..3 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let req = read_request_json(&mut stream).await;
                    let items = req["candidates"].as_array().unwrap();
                    seen.push(items.len());
                    if items.len() > 16 {
                        write_json(&mut stream, 413, &json!({ "error": "too large" })).await;
                    } else {
                        let results: Vec<Value> = items
                            .iter()
                            .map(|c| {
                                json!({ "messageID": c["messageID"], "result": { "status": "pruned", "messageID": c["messageID"], "revision": "b".repeat(64), "removedCount": 2 } })
                            })
                            .collect();
                        write_json(&mut stream, 200, &json!({ "results": results })).await;
                    }
                }
                seen
            });
            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "ws_1".into();
            backend.session = "ses_1".into();
            let mut outcome = CleanupOutcome::default();
            backend.execute_session_prune(&candidates(25), None, &mut outcome).await.unwrap();
            assert_eq!((outcome.pruned, outcome.failed), (25, 0));
            assert_eq!(server.await.unwrap(), vec![25, 16, 9]);
        });
    }
}
