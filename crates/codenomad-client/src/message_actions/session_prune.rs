use super::{
    Backend, CleanupOutcome, DEADLINE, LIST_LIMIT, PruneBlocked, RECORD_LIMIT, Result,
    prune_response, read_json_limited, revision, valid_id,
};
use crate::backend::read_bytes_limited;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, time::Duration};

const BATCH_PRUNE_DEADLINE: Duration = Duration::from_secs(30);
const PRUNE_BATCH_SIZE: usize = 512;
const LEGACY_PRUNE_BATCH_SIZE: usize = 16;
const BATCH_PRUNE_LIMIT: usize = 512 * 1024;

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

impl Backend {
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
    pub(super) async fn execute_session_prune(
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
