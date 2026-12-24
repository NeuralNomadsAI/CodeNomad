use super::{
    Backend, COMPACT_DEADLINE, DEADLINE, RECORD_LIMIT, Result, read_json_limited, valid_id,
};
use crate::{Receiver, backend::HistoryFence, catalog::require_success};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub(super) fn verified_user_text(
    mut wire: Value,
    session: &str,
    message: &str,
    expected: Option<[u8; 32]>,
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
    if expected.is_some_and(|expected| Sha256::digest(text.as_bytes())[..] != expected) {
        return Err("user message changed".into());
    }
    Ok(text)
}

impl Backend {
    pub async fn user_message_text(&self, message: &crate::Message) -> Result<String> {
        if message.role != "user" || !valid_id(&message.id) {
            return Err("invalid user message target".into());
        }
        if !message.text_is_partial() {
            return Ok(message.body.clone());
        }
        // A message too large to be sent comes with no digest to check against.
        let expected = message.truncated_user_digest();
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
}
