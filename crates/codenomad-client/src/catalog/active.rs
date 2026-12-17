//! Paginated active-session polling for a workspace.
use super::{Backend, Project, Result, read_json, valid_id};
use serde_json::Value;

const MAX_ACTIVE_SESSIONS: usize = 4096;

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

impl Backend {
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
            if response.status() == reqwest::StatusCode::BAD_REQUEST && after.is_some() {
                if page_idx == 0 {
                    return Err(Box::new(ActiveCursorRejected));
                }
                // Server rejected/evicted the cursor: force a fresh pass from page 1.
                had_unresolved = true;
                resume_cursor = None;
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
}
