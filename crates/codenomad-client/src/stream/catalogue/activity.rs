use super::super::Backend;
use super::signals::Signals;
use super::{SessionActivityHint, SessionActivityKind, pending_observation};
use crate::history::valid_id;
use serde_json::Value;

fn retry_is_quota(error: &Value, message: &str) -> bool {
    // Keep typed limits aligned with provider_usage/quota_marks/parse.rs. A 429 alone
    // can also mean short-term throttling. Never show the raw response body.
    if matches!(
        error["type"].as_str(),
        Some(
            "provider.quota"
                | "provider.free-limit"
                | "provider.go-limit"
                | "provider.chatgpt-limit"
                | "provider.chatgpt-workspace-limit"
                | "provider.budget-limit"
                | "provider.model-budget-limit"
        )
    ) {
        return true;
    }
    if error["status"].as_u64() != Some(429) {
        return false;
    }
    let quota = |text: &str| {
        let haystack = text.as_bytes();
        [
            &b"quota"[..],
            b"usage limit",
            b"usage_limit",
            b"out of credits",
            b"credit balance",
        ]
        .into_iter()
        .any(|needle| {
            haystack
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle))
        })
    };
    quota(message)
        || error["response"]["body"]
            .as_str()
            .is_some_and(|body| body.len() <= 16_384 && quota(body))
}

#[test]
fn recognizes_usage_limits_without_treating_every_throttle_as_quota() {
    use serde_json::json;
    assert!(retry_is_quota(&json!({"type":"provider.go-limit"}), ""));
    assert!(retry_is_quota(
        &json!({"status":429,"response":{"body":"insufficient_quota"}}),
        "Too many requests"
    ));
    assert!(retry_is_quota(
        &json!({"status":429}),
        "Usage Limit reached"
    ));
    assert!(retry_is_quota(
        &json!({"status":429,"response":{"body":"CREDIT BALANCE exhausted"}}),
        ""
    ));
    assert!(!retry_is_quota(&json!({"status":429}), "ok"));
    assert!(!retry_is_quota(
        &json!({"status":429}),
        "Rate limit reached"
    ));
}

fn event_timestamp(event: &Value) -> Option<u64> {
    event["created"]
        .as_u64()
        .or_else(|| {
            event["created"]
                .as_f64()
                .filter(|v| v.is_finite() && *v > 0.0 && *v <= u64::MAX as f64)
                .map(|v| v as u64)
        })
        .filter(|&at| at > 0)
}

impl Signals {
    pub(super) fn push_session_activity(
        &self,
        workspace: &str,
        session: &str,
        kind: SessionActivityKind,
        directory: Option<String>,
        updated: Option<u64>,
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
            updated,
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
                let message = Backend::extract_error_message(&data["error"]).unwrap_or_default();
                let details = super::RetryDetails {
                    next_ms,
                    assistant_id: data["assistantMessageID"]
                        .as_str()
                        .filter(|id| valid_id(id))
                        .map(str::to_owned),
                    quota: retry_is_quota(&data["error"], &message),
                    message,
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::Retrying { attempt, details },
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
                let Some(sid) = data["sessionID"]
                    .as_str()
                    .filter(|id| valid_id(id) && !id.starts_with("ses_cn_schedule_"))
                else {
                    return false;
                };
                let title = data["title"]
                    .as_str()
                    .map(|s| s.chars().take(512).collect())
                    .unwrap_or_default();
                let created = data["time"]["created"]
                    .as_u64()
                    .or_else(|| event["created"].as_u64())
                    .unwrap_or(0);
                let updated = data["time"]["updated"]
                    .as_u64()
                    .or_else(|| (created > 0).then_some(created))
                    .unwrap_or(0);
                // A fork names its source, but need not describe the copy.
                let kind = if event["type"] == "session.forked" {
                    SessionActivityKind::Forked
                } else if data["parentID"].is_null() {
                    SessionActivityKind::RootCreated {
                        title,
                        updated,
                        created,
                    }
                } else {
                    let Some(parent_id) = data["parentID"].as_str().filter(|id| {
                        valid_id(id) && !id.starts_with("ses_cn_schedule_") && *id != sid
                    }) else {
                        return false;
                    };
                    SessionActivityKind::ChildCreated {
                        parent_id: parent_id.to_owned(),
                        title,
                        updated,
                        created,
                    }
                };
                (Some(sid), kind)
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
        let location = if kind == SessionActivityKind::Moved {
            &data["location"]
        } else {
            &event["location"]
        };
        let directory = location["directory"]
            .as_str()
            .filter(|_| location.get("workspaceID").is_none())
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
        let updated = match event["type"].as_str() {
            Some(
                "session.execution.started"
                | "session.execution.succeeded"
                | "session.execution.failed"
                | "session.renamed",
            ) => event_timestamp(event),
            Some("session.execution.interrupted")
                if data["reason"].as_str() != Some("shutdown") =>
            {
                event_timestamp(event)
            }
            _ => None,
        };
        self.push_session_activity(workspace, session, kind, directory, updated);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::CatalogueWatch;
    use crate::backend::Backend;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn activity_events_carry_native_timestamps_only_at_exchange_boundaries() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        let mut events = vec![
            json!({"type": "session.execution.started", "created": 101, "data": {"sessionID": "s1"}}),
            json!({"type": "session.execution.succeeded", "created": 103, "data": {"sessionID": "s1"}}),
            json!({"type": "session.execution.failed", "created": 104, "data": {"sessionID": "s1"}}),
            json!({"type": "session.execution.interrupted", "created": 105, "data": {"sessionID": "s1"}}),
            json!({"type": "session.renamed", "created": 109, "data": {"sessionID": "s1", "title": "Title"}}),
            json!({"type": "session.execution.interrupted", "created": 110, "data": {"sessionID": "s1", "reason": "shutdown"}}),
            json!({"type": "session.compaction.started", "created": 106, "data": {"sessionID": "s1"}}),
            json!({"type": "session.compaction.ended", "created": 107, "data": {"sessionID": "s1"}}),
            json!({"type": "session.compaction.failed", "created": 108, "data": {"sessionID": "s1"}}),
            json!({"type": "session.execution.started", "data": {"sessionID": "s1"}}),
            json!({"type": "session.execution.started", "created": 0, "data": {"sessionID": "s1"}}),
            json!({"type": "session.archived", "created": 201, "data": {"sessionID": "s1"}}),
            json!({"type": "session.deleted", "created": 202, "data": {"sessionID": "s1"}}),
            json!({"type": "session.moved", "created": 203, "data": {"sessionID": "s1"}}),
            json!({"type": "permission.asked", "created": 204, "data": {"sessionID": "s1", "id": "p1"}}),
        ];
        for step in 0..20u64 {
            events.push(json!({"type": "session.step.started", "created": 300 + step, "data": {"sessionID": "s1"}}));
        }
        for event in &events {
            watch.signals.observe_session_activity("ws1", event);
        }
        let (_, hints) = watch.take_session_activity();
        let got: Vec<_> = hints.into_iter().map(|h| h.updated).collect();
        let mut expected = vec![
            Some(101),
            Some(103),
            Some(104),
            Some(105),
            Some(109),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        ];
        expected.extend(std::iter::repeat_n(None, 20));
        assert_eq!(got, expected);
    }
}
