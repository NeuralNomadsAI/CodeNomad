use crate::{
    Receiver,
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

const DEADLINE: Duration = Duration::from_secs(15);
const COMPACT_DEADLINE: Duration = Duration::from_secs(60);
const BATCH_PRUNE_DEADLINE: Duration = Duration::from_secs(30);
const MAX_PRUNE_PAGES: usize = 512;
const RECORD_LIMIT: usize = 256 * 1024;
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

impl PrunePreview {
    pub fn counts(&self) -> (usize, usize) {
        (self.tools, self.indexes.len() - self.tools)
    }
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

    pub async fn staged_revert(&self) -> Result<Option<String>> {
        let response = self
            .client
            .get(self.action_session()?)
            .timeout(DEADLINE)
            .send()
            .await?;
        let record = read_json_limited(response.error_for_status()?, RECORD_LIMIT).await?;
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

    pub async fn stage_message_revert(&self, message: &str) -> Result<()> {
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let response = self
            .client
            .post(format!("{}/revert/stage", self.action_session()?))
            .timeout(DEADLINE)
            .json(&json!({"messageID": message}))
            .send()
            .await?;
        let record = read_json_limited(response.error_for_status()?, RECORD_LIMIT).await?;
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
            .await?
            .error_for_status()?;
        if response.status().as_u16() != 204 {
            return Err("unexpected clear revert receipt".into());
        }
        Ok(())
    }

    pub async fn compact_session(&self) -> Result<()> {
        self.client
            .post(format!("{}/compact", self.action_session()?))
            .timeout(COMPACT_DEADLINE)
            .json(&json!({}))
            .send()
            .await?
            .error_for_status()?;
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
        for _ in 0..MAX_PRUNE_PAGES {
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
            let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
            match reply["status"].as_str() {
                Some("page") => {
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
                    let next = reply["cursor"]
                        .as_str()
                        .filter(|c| !c.is_empty())
                        .map(str::to_owned);
                    match next {
                        Some(next_cursor) => {
                            if !seen_cursors.insert(next_cursor.clone()) {
                                return Err(PruneBlocked("conflict".into()).into());
                            }
                            cursor = Some(next_cursor);
                        }
                        None => {
                            return Ok(SessionPrunePlan {
                                candidates,
                                tool_count,
                                reasoning_count,
                                skipped,
                            });
                        }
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
        Err(PruneBlocked("conflict".into()).into())
    }

    /// Execute `POST /api/workspaces/:id/session-history/prune` in chunks of 16 candidates,
    /// returning blocked reason codes for any messages that could not be pruned.
    pub async fn execute_session_prune(
        &self,
        candidates: &[SessionPruneCandidate],
    ) -> Result<Vec<String>> {
        self.action_session()?;
        let url = format!(
            "{}api/workspaces/{}/session-history/prune",
            self.base, self.workspace
        );
        let mut blocked_reasons = Vec::new();
        for chunk in candidates.chunks(16) {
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
            let response = self
                .client
                .post(&url)
                .timeout(BATCH_PRUNE_DEADLINE)
                .json(&json!({ "sessionID": self.session, "candidates": payload }))
                .send()
                .await?;
            let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
            let results = reply["results"]
                .as_array()
                .ok_or("invalid batch prune response")?;
            for entry in results {
                let res = &entry["result"];
                if res["status"].as_str() == Some("blocked") {
                    let reason = res["reason"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("unavailable");
                    blocked_reasons.push(reason.to_owned());
                }
            }
        }
        Ok(blocked_reasons)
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
