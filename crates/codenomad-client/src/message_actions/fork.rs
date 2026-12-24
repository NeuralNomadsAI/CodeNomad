//! Forking a conversation after a message. OpenCode copies every message before it answers, so the
//! fork has a long deadline, and a lost answer is settled by reading the conversations.
use super::{Backend, DEADLINE, LIST_LIMIT, RECORD_LIMIT, Result, read_json_limited, valid_id};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

/// For OpenCode to copy or delete a conversation, past the server's own bound.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Between two looks at the conversations once the answer to a fork is lost.
const SETTLE_PAUSE: Duration = Duration::from_secs(2);
/// Looks in a row that may tell nothing, the server or OpenCode gone, before the fork has failed.
const SETTLE_BLIND: usize = 30;

impl Backend {
    pub async fn fork_after_message(&self, message: &str) -> Result<String> {
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let url = self.action_session()?;
        let found = self.ask_fork(Some(message)).await;
        // The server's clock, which is OpenCode's: the copy is created after it.
        let since = found.as_ref().and_then(|found| found["time"].as_u64());
        let successor = match following_message(found)? {
            Some(successor) => successor,
            None => self.paged_following_message(message).await?,
        };
        let (kind, boundary) = successor
            .as_deref()
            .map_or(("through", message), |id| ("before", id));
        let body = successor
            .as_ref()
            .map_or_else(|| json!({}), |id| json!({"before":id}));
        let sent = self
            .client
            .post(format!("{url}/fork"))
            .timeout(WRITE_TIMEOUT)
            .json(&body)
            .send();
        let reply = match sent.await {
            Ok(response)
                if response.status().is_client_error()
                    && response.status() != reqwest::StatusCode::REQUEST_TIMEOUT =>
            {
                return Err(format!("HTTP {} for {}", response.status(), response.url()).into());
            }
            Ok(response) if response.status().is_success() => {
                read_json_limited(response, RECORD_LIMIT).await.ok()
            }
            _ => None,
        };
        let Some(reply) = reply else {
            let since = since.ok_or("fork failed")?;
            return self.adopt_copy(kind, boundary, since).await;
        };
        let fork = &reply["data"];
        let id = fork["id"]
            .as_str()
            .filter(|id| *id != self.session && valid_id(id))
            .ok_or("invalid fork receipt")?;
        if fork["fork"]["sessionID"] != self.session {
            return Err("unexpected fork receipt".into());
        }
        if fork["fork"]["boundary"]["type"] != kind
            || fork["fork"]["boundary"]["messageID"] != boundary
        {
            self.client
                .delete(format!(
                    "{}workspaces/{}/instance/api/session/{id}",
                    self.base, self.workspace
                ))
                .timeout(WRITE_TIMEOUT)
                .send()
                .await?
                .error_for_status()?;
            return Err("fork boundary changed".into());
        }
        Ok(id.into())
    }

    /// `message` names what follows it; without it, whether this conversation is being copied.
    /// `None` when the server cannot say.
    async fn ask_fork(&self, message: Option<&str>) -> Option<Value> {
        let mut body = json!({"sessionID": self.session});
        if let Some(message) = message {
            body["messageID"] = message.into();
        }
        let response = self
            .client
            .post(format!(
                "{}api/workspaces/{}/session-history/fork",
                self.base, self.workspace
            ))
            .timeout(DEADLINE)
            .json(&body)
            .send()
            .await
            .ok()?;
        read_json_limited(response.error_for_status().ok()?, RECORD_LIMIT)
            .await
            .ok()
    }

    /// [`following_message`] through OpenCode's message list, from the newest backwards.
    async fn paged_following_message(&self, message: &str) -> Result<Option<String>> {
        let url = self.action_session()?;
        let deadline = crate::runtime::Instant::now() + DEADLINE;
        let mut successor: Option<String> = None;
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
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
                    if row["type"] == "assistant" && row["time"]["completed"].is_null() {
                        return Err("fork selection no longer available".into());
                    }
                    return Ok(successor);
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

    /// A conversation created at `since` or later that copies this one up to this boundary, among
    /// the most recently updated.
    async fn copy_since(&self, kind: &str, boundary: &str, since: u64) -> Result<Option<String>> {
        let mut request = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/session",
                self.base, self.workspace
            ))
            .timeout(DEADLINE)
            .query(&[("limit", "200"), ("order", "desc")]);
        if let Some(directory) = &self.session_directory {
            request = request.query(&[("directory", directory)]);
        }
        let page = read_json_limited(request.send().await?.error_for_status()?, LIST_LIMIT).await?;
        Ok(page["data"]
            .as_array()
            .ok_or("invalid session list")?
            .iter()
            .filter(|row| {
                row["fork"]["sessionID"] == self.session
                    && row["fork"]["boundary"]["type"] == kind
                    && row["fork"]["boundary"]["messageID"] == boundary
                    && row["time"]["created"].as_u64() >= Some(since)
            })
            .find_map(|row| row["id"].as_str().filter(|id| valid_id(id)))
            .map(Into::into))
    }

    /// The answer was lost, not necessarily the fork: a copy created since then is ours.
    async fn adopt_copy(&self, kind: &str, boundary: &str, since: u64) -> Result<String> {
        let mut blind = 0;
        loop {
            // Asked first: a copy made after this answer shows in the list read below.
            let forking = self
                .ask_fork(None)
                .await
                .and_then(|answer| answer["forking"].as_bool());
            let copy = self.copy_since(kind, boundary, since).await;
            if let Ok(Some(id)) = &copy {
                return Ok(id.clone());
            }
            match forking {
                Some(true) => blind = 0,
                Some(false) if copy.is_ok() => break,
                _ => blind += 1,
            }
            if blind >= SETTLE_BLIND {
                break;
            }
            crate::runtime::sleep(SETTLE_PAUSE).await;
        }
        Err("fork failed".into())
    }
}

/// The message the server read after the selected one, `Some(None)` when that one is the last.
/// `None` where the server cannot say.
fn following_message(found: Option<Value>) -> Result<Option<Option<String>>> {
    let Some(found) = found else {
        return Ok(None);
    };
    match found["status"].as_str() {
        Some("found") if found["next"].is_null() => Ok(Some(None)),
        Some("found") => {
            let next = found["next"].as_str().filter(|id| valid_id(id));
            Ok(Some(Some(next.ok_or("invalid fork message id")?.into())))
        }
        Some("missing" | "unfinished") => Err("fork selection no longer available".into()),
        _ => Ok(None),
    }
}
