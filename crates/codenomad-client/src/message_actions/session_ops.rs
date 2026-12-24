use super::{
    Backend, COMPACT_DEADLINE, DEADLINE, LIST_LIMIT, RECORD_LIMIT, Result, read_json_limited,
    valid_id,
};
use crate::{Receiver, backend::HistoryFence, catalog::require_success};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, time::Duration};

pub(super) fn verified_user_text(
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

    /// Where a staged undo cuts this conversation, as far as lists, events and commands told,
    /// without any request.
    pub fn known_undo(&self) -> Option<String> {
        self.client
            .sse_hub()
            .undo_boundary(&self.workspace, &self.session)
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
        self.client
            .sse_hub()
            .note_undo(&self.workspace, &self.session, Some(message));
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
        self.client
            .sse_hub()
            .note_undo(&self.workspace, &self.session, None);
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
}
