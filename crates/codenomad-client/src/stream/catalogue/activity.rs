use super::super::Backend;
use super::signals::Signals;
use super::{SessionActivityHint, SessionActivityKind, pending_observation};
use crate::history::valid_id;
use serde_json::Value;

impl Signals {
    pub(super) fn push_session_activity(
        &self,
        workspace: &str,
        session: &str,
        kind: SessionActivityKind,
        directory: Option<String>,
    ) {
        const MAX_SESSION_ACTIVITY_HINTS: usize = 4096;
        let mut state = self.session_activity.lock().unwrap();
        if state.0.len() >= MAX_SESSION_ACTIVITY_HINTS {
            state.0.pop_front();
            state.1 = true;
        }
        state.0.push_back(SessionActivityHint {
            workspace: workspace.into(),
            session: session.into(),
            kind,
            observed: pending_observation(),
            directory,
        });
    }

    pub(super) fn observe_session_activity(&self, workspace: &str, event: &Value) -> bool {
        let data = &event["data"];
        let (session, kind) = match event["type"].as_str() {
            Some("session.execution.started" | "session.step.started") => {
                (data["sessionID"].as_str(), SessionActivityKind::Working)
            }
            Some("session.compaction.started") => {
                (data["sessionID"].as_str(), SessionActivityKind::Compacting)
            }
            Some("session.execution.interrupted") => {
                (data["sessionID"].as_str(), SessionActivityKind::Interrupted)
            }
            Some(
                "session.execution.succeeded"
                | "session.execution.failed"
                | "session.compaction.ended"
                | "session.compaction.failed",
            ) => (data["sessionID"].as_str(), SessionActivityKind::Idle),
            Some("session.retry.scheduled") => {
                let next_ms = data["at"]
                    .as_u64()
                    .or_else(|| {
                        data["at"]
                            .as_f64()
                            .filter(|v| v.is_finite() && *v >= 0.0)
                            .map(|v| v as u64)
                    })
                    .unwrap_or(0);
                let attempt = data["attempt"].as_u64().unwrap_or(1).min(u32::MAX as u64) as u32;
                let message = Backend::extract_error_message(&data["error"])
                    .unwrap_or_default()
                    .chars()
                    .take(512)
                    .collect();
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::Retrying {
                        next_ms,
                        attempt,
                        message,
                    },
                )
            }
            Some("permission.asked") => {
                let Some(id) = data
                    .get("id")
                    .and_then(Value::as_str)
                    .or_else(|| data["permissionID"].as_str())
                    .filter(|id| valid_id(id))
                else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::PermissionAsked(id.to_owned()),
                )
            }
            Some("permission.replied") => {
                let Some(id) = data
                    .get("requestID")
                    .and_then(Value::as_str)
                    .or_else(|| data["id"].as_str())
                    .filter(|id| valid_id(id))
                else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::PermissionReplied(id.to_owned()),
                )
            }
            Some("form.created") => {
                let form = &data["form"];
                let Some(id) = form["id"].as_str().filter(|id| valid_id(id)) else {
                    return false;
                };
                (
                    form["sessionID"].as_str(),
                    SessionActivityKind::FormCreated(id.to_owned()),
                )
            }
            Some("form.replied" | "form.cancelled") => {
                let Some(id) = data["id"].as_str().filter(|id| valid_id(id)) else {
                    return false;
                };
                // The bridge can route an ID-only settlement using the creation's Location.
                let owner = match data.get("sessionID") {
                    None => None,
                    Some(Value::String(sid)) => Some(sid.as_str()),
                    _ => return false,
                };
                (owner, SessionActivityKind::FormResolved(id.to_owned()))
            }
            Some("session.created" | "session.forked") => {
                if event["location"].get("workspaceID").is_some() {
                    return false;
                }
                let Some(parent_id) = data["parentID"]
                    .as_str()
                    .filter(|pid| valid_id(pid) && !pid.starts_with("ses_cn_schedule_"))
                else {
                    return false;
                };
                let Some(sid) = data["sessionID"].as_str().filter(|sid| {
                    valid_id(sid) && !sid.starts_with("ses_cn_schedule_") && *sid != parent_id
                }) else {
                    return false;
                };
                let title = data["title"]
                    .as_str()
                    .map(|s| s.chars().take(512).collect())
                    .unwrap_or_default();
                let updated = data["time"]["updated"]
                    .as_u64()
                    .or_else(|| data["time"]["created"].as_u64())
                    .or_else(|| event["created"].as_u64())
                    .unwrap_or(0);
                (
                    Some(sid),
                    SessionActivityKind::ChildCreated {
                        parent_id: parent_id.to_owned(),
                        title,
                        updated,
                    },
                )
            }
            Some("session.renamed") => {
                if event["location"].get("workspaceID").is_some() {
                    return false;
                }
                let Some(title) = data["title"].as_str() else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::Renamed(title.chars().take(512).collect()),
                )
            }
            Some("session.deleted") => (data["sessionID"].as_str(), SessionActivityKind::Deleted),
            Some("session.moved") => (data["sessionID"].as_str(), SessionActivityKind::Moved),
            Some("session.archived") => (data["sessionID"].as_str(), SessionActivityKind::Archived),
            Some("session.unarchived") => {
                (data["sessionID"].as_str(), SessionActivityKind::Unarchived)
            }
            _ => return false,
        };
        let directory = event["location"]["directory"]
            .as_str()
            .filter(|_| event["location"].get("workspaceID").is_none())
            .filter(|dir| crate::server_path::absolute(dir))
            .map(str::to_owned);
        let session = match (session, &kind) {
            (Some("global"), SessionActivityKind::FormCreated(_)) if directory.is_some() => "",
            (Some("global") | None, SessionActivityKind::FormResolved(_))
                if event["location"].get("workspaceID").is_none() =>
            {
                ""
            }
            (Some(id), _) if id != "global" && valid_id(id) => id,
            _ => return false,
        };
        self.push_session_activity(workspace, session, kind, directory);
        true
    }
}
