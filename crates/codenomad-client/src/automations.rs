//! Session `/automation` read and mutation client.
//!
//! Consumes:
//! - `GET /api/workspaces/{workspace}/sessions/{session}/automations`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/pause`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/resume`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/run`
//! - `DELETE /api/workspaces/{workspace}/sessions/{session}/automations/{id}`

use crate::{
    backend::{Backend, read_json, read_json_limited},
    history::valid_id,
};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

const MAX_ITEMS: usize = 512;
const LIST_BYTES: usize = 4 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const READ_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(not(target_arch = "wasm32"))]
const MUTATION_TIMEOUT: Duration = Duration::from_secs(12);
#[cfg(not(target_arch = "wasm32"))]
const RUN_TIMEOUT: Duration = Duration::from_secs(35);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationStatus {
    Active,
    Paused,
    Done,
}

impl AutomationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Done => "done",
        }
    }

    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Active => "instanceShell.automations.status.active",
            Self::Paused => "instanceShell.automations.status.paused",
            Self::Done => "instanceShell.automations.status.done",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationOutcome {
    Fired,
    Late,
    Skipped,
    Disabled,
    Failed,
    Expired,
}

impl AutomationOutcome {
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Fired => "instanceShell.automations.outcome.fired",
            Self::Late => "instanceShell.automations.outcome.late",
            Self::Skipped => "instanceShell.automations.outcome.skipped",
            Self::Disabled => "instanceShell.automations.outcome.disabled",
            Self::Failed => "instanceShell.automations.outcome.failed",
            Self::Expired => "instanceShell.automations.outcome.expired",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "fired" => Some(Self::Fired),
            "late" => Some(Self::Late),
            "skipped" => Some(Self::Skipped),
            "disabled" => Some(Self::Disabled),
            "failed" => Some(Self::Failed),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationTrigger {
    At { at: String, tz: Option<String> },
    Every { every: String, tz: Option<String> },
    Cron { cron: String, tz: Option<String> },
    Event { server: String, event: String },
}

impl AutomationTrigger {
    pub fn summary(&self) -> String {
        match self {
            Self::Every { every, .. } => every.clone(),
            Self::Cron { cron, .. } => cron.clone(),
            Self::At { at, .. } => at.clone(),
            Self::Event { server, event } => format!("{server}/{event}"),
        }
    }

    pub fn is_event(&self) -> bool {
        matches!(self, Self::Event { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationAction {
    Prompt {
        prompt: String,
        target_session: Option<String>,
        target_subagent: Option<String>,
        target_model: Option<String>,
    },
    Code {
        code: String,
    },
    Shell {
        command: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionAutomation {
    pub id: String,
    pub name: String,
    pub status: AutomationStatus,
    pub trigger: AutomationTrigger,
    pub tz: String,
    pub action: AutomationAction,
    pub run_count: u64,
    pub next_due_at: Option<f64>,
    pub last_run_at: Option<f64>,
    pub last_outcome: Option<AutomationOutcome>,
    pub last_output: Option<String>,
    pub expires: Option<f64>,
    pub timeout: Option<String>,
    pub state_json: Option<String>,
    /// A run is in progress (OpenCode 2.4.6 and later report it).
    pub running: bool,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pause,
    Resume,
    Run,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListOutcome {
    Ok {
        items: Vec<SessionAutomation>,
        can_run_now: bool,
    },
    Unsupported,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MutationOutcome {
    Ok(Option<Box<SessionAutomation>>),
    Error {
        message: Option<String>,
        upstream: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteDoneOutcome {
    Ok {
        deleted: usize,
        failed: usize,
    },
    Error {
        message: Option<String>,
        upstream: bool,
    },
}

pub fn valid_automation_id(id: &str) -> bool {
    id.strip_prefix("aut_").is_some_and(|rest| {
        (1..=256).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

pub fn sort_live(items: &mut [SessionAutomation]) {
    items.sort_by(|left, right| {
        let left_failed = u8::from(left.last_outcome != Some(AutomationOutcome::Failed));
        let right_failed = u8::from(right.last_outcome != Some(AutomationOutcome::Failed));
        if left_failed != right_failed {
            return left_failed.cmp(&right_failed);
        }
        let left_paused = u8::from(left.status == AutomationStatus::Paused);
        let right_paused = u8::from(right.status == AutomationStatus::Paused);
        if left_paused != right_paused {
            return left_paused.cmp(&right_paused);
        }
        if left.status == AutomationStatus::Active && right.status == AutomationStatus::Active {
            let left_due = left.next_due_at.unwrap_or(f64::INFINITY);
            let right_due = right.next_due_at.unwrap_or(f64::INFINITY);
            if let Some(ord) = left_due.partial_cmp(&right_due)
                && ord != std::cmp::Ordering::Equal
            {
                return ord;
            }
        }
        right
            .updated_at
            .partial_cmp(&left.updated_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
}

pub fn sort_done(items: &mut [SessionAutomation]) {
    items.sort_by(|left, right| {
        let left_at = left.last_run_at.unwrap_or(left.updated_at);
        let right_at = right.last_run_at.unwrap_or(right.updated_at);
        right_at
            .partial_cmp(&left_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
}

pub async fn list(backend: &Backend, workspace: &str, session: &str) -> ListOutcome {
    if !valid_id(workspace) || !valid_id(session) || session.starts_with("ses_cn_schedule_") {
        return ListOutcome::Unsupported;
    }
    let url = format!(
        "{}api/workspaces/{workspace}/sessions/{session}/automations",
        backend.base
    );
    let request = backend
        .client
        .get(&url)
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(READ_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return ListOutcome::Unavailable;
    };
    let status = response.status().as_u16();
    if status == 404 || status == 405 {
        return ListOutcome::Unsupported;
    }
    if !(200..300).contains(&status) {
        return ListOutcome::Unavailable;
    }
    let Ok(value) = read_json_limited(response, LIST_BYTES).await else {
        return ListOutcome::Unavailable;
    };
    parse_list_response(&value)
}

async fn mutation_reply(response: reqwest::Response) -> Result<Value, (Option<String>, bool)> {
    let success = response.status().is_success();
    let body = read_json(response).await.map_err(|_| (None, false))?;
    if success && body["status"] == "ok" {
        return Ok(body);
    }
    let message = body["error"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Err((message, body["upstream"].as_bool().unwrap_or(false)))
}

pub async fn mutate(
    backend: &Backend,
    workspace: &str,
    session: &str,
    automation_id: &str,
    action: Action,
) -> MutationOutcome {
    if !valid_id(workspace) || !valid_id(session) || !valid_automation_id(automation_id) {
        return MutationOutcome::Error {
            message: None,
            upstream: false,
        };
    }
    let request = match action {
        Action::Pause => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/pause",
            backend.base
        )),
        Action::Resume => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/resume",
            backend.base
        )),
        Action::Run => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/run",
            backend.base
        )),
        Action::Delete => backend.client.delete(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}",
            backend.base
        )),
    }
    .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(if action == Action::Run {
        RUN_TIMEOUT
    } else {
        MUTATION_TIMEOUT
    });
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return MutationOutcome::Error {
            message: None,
            upstream: false,
        };
    };
    let body = match mutation_reply(response).await {
        Ok(body) => body,
        Err((message, upstream)) => return MutationOutcome::Error { message, upstream },
    };
    let Some(row) = body.get("automation") else {
        return MutationOutcome::Ok(None);
    };
    match parse_automation(row) {
        Some(item) if item.id == automation_id => MutationOutcome::Ok(Some(Box::new(item))),
        _ => MutationOutcome::Error {
            message: None,
            upstream: false,
        },
    }
}

#[cfg(not(target_arch = "wasm32"))]
const BULK_DELETE_TIMEOUT: Duration = Duration::from_secs(35);

pub async fn delete_done(
    backend: &Backend,
    workspace: &str,
    session: &str,
    fallback_ids: &[String],
) -> DeleteDoneOutcome {
    if !valid_id(workspace) || !valid_id(session) || session.starts_with("ses_cn_schedule_") {
        return DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        };
    }
    let request = backend
        .client
        .delete(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/done",
            backend.base
        ))
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(BULK_DELETE_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        };
    };
    let status = response.status().as_u16();
    if status == 404 || status == 405 {
        let mut deleted = 0usize;
        let mut failed = 0usize;
        for id in fallback_ids {
            match mutate(backend, workspace, session, id, Action::Delete).await {
                MutationOutcome::Ok(_) => deleted += 1,
                MutationOutcome::Error { .. } => failed += 1,
            }
        }
        return if deleted > 0 || failed == 0 {
            DeleteDoneOutcome::Ok { deleted, failed }
        } else {
            DeleteDoneOutcome::Error {
                message: None,
                upstream: false,
            }
        };
    }
    let body = match mutation_reply(response).await {
        Ok(body) => body,
        Err((message, upstream)) => return DeleteDoneOutcome::Error { message, upstream },
    };
    let count = |key: &str| usize::try_from(body[key].as_u64()?).ok();
    match (count("deleted"), count("failed")) {
        (Some(deleted), Some(failed)) => DeleteDoneOutcome::Ok { deleted, failed },
        _ => DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        },
    }
}

pub fn parse_list_response(value: &Value) -> ListOutcome {
    match value["status"].as_str() {
        Some("ok") => {
            let Some(rows) = value["automations"].as_array() else {
                return ListOutcome::Unavailable;
            };
            if rows.len() > MAX_ITEMS {
                return ListOutcome::Unavailable;
            }
            let Some(items) = rows
                .iter()
                .map(parse_automation)
                .collect::<Option<Vec<_>>>()
            else {
                return ListOutcome::Unavailable;
            };
            let can_run_now = value["canRunNow"].as_bool().unwrap_or(false);
            ListOutcome::Ok { items, can_run_now }
        }
        Some("unsupported") => ListOutcome::Unsupported,
        _ => ListOutcome::Unavailable,
    }
}

pub fn parse_automation(value: &Value) -> Option<SessionAutomation> {
    let id = value["id"].as_str().filter(|id| valid_automation_id(id))?;
    let name = value["name"].as_str()?;
    let status = AutomationStatus::parse(value["status"].as_str()?)?;
    let tz = value["tz"].as_str().unwrap_or_default();
    let run_count = value["runCount"].as_u64().or_else(|| {
        value["runCount"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= u64::MAX as f64)
            .map(|n| n.trunc() as u64)
    })?;
    let created_at = value["createdAt"].as_f64().filter(|n| n.is_finite())?;
    let updated_at = value["updatedAt"].as_f64().filter(|n| n.is_finite())?;

    let trig = &value["trigger"];
    let trigger = match trig["type"].as_str()? {
        "at" => AutomationTrigger::At {
            at: trig["at"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "every" => AutomationTrigger::Every {
            every: trig["every"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "cron" => AutomationTrigger::Cron {
            cron: trig["cron"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "event" => AutomationTrigger::Event {
            server: trig["server"].as_str()?.to_owned(),
            event: trig["event"].as_str()?.to_owned(),
        },
        _ => return None,
    };

    let act = &value["action"];
    let action = match act["type"].as_str()? {
        "prompt" => AutomationAction::Prompt {
            prompt: act["prompt"].as_str()?.to_owned(),
            target_session: act["target"]["session"].as_str().map(str::to_owned),
            target_subagent: act["target"]["subagent"].as_str().map(str::to_owned),
            target_model: act["target"]["model"].as_str().map(str::to_owned),
        },
        "code" => AutomationAction::Code {
            code: act["code"].as_str()?.to_owned(),
        },
        "shell" => AutomationAction::Shell {
            command: act["command"].as_str()?.to_owned(),
        },
        _ => return None,
    };

    Some(SessionAutomation {
        id: id.to_owned(),
        name: name.to_owned(),
        status,
        trigger,
        tz: tz.to_owned(),
        action,
        run_count,
        next_due_at: value["nextDueAt"].as_f64().filter(|n| n.is_finite()),
        last_run_at: value["lastRunAt"].as_f64().filter(|n| n.is_finite()),
        last_outcome: value["lastOutcome"]
            .as_str()
            .and_then(AutomationOutcome::parse),
        last_output: value["lastOutput"].as_str().map(str::to_owned),
        expires: value["expires"].as_f64().filter(|n| n.is_finite()),
        timeout: value["timeout"].as_str().map(str::to_owned),
        state_json: value["stateJson"].as_str().map(str::to_owned),
        running: value["running"].as_bool().unwrap_or(false),
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn finished_rows(count: usize, output: &str) -> Value {
        let rows: Vec<_> = (0..count)
            .map(|i| {
                json!({
                    "id": format!("aut_{i}"), "name": "Check", "status": "done",
                    "trigger": {"type":"at", "at":"2026-12-01T10:00:00Z"}, "tz":"UTC",
                    "action": {"type":"prompt", "prompt":"Check"}, "lastOutput": output,
                    "runCount": 1, "createdAt": 1000, "updatedAt": 2000
                })
            })
            .collect();
        json!({"status":"ok","automations":rows})
    }

    #[test]
    fn clear_done_never_gets_a_partial_count_from_a_successful_list() {
        let mut reply = finished_rows(513, "");
        assert_eq!(parse_list_response(&reply), ListOutcome::Unavailable);
        reply["automations"].as_array_mut().unwrap().pop();
        assert!(
            matches!(parse_list_response(&reply), ListOutcome::Ok { items, .. } if items.len() == 512)
        );
        reply["automations"][0]["id"] = Value::Null;
        assert_eq!(parse_list_response(&reply), ListOutcome::Unavailable);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn list_accepts_projected_outputs_between_two_and_four_mib() {
        let route = "GET /api/workspaces/workspace/sessions/session/automations HTTP/1.1";
        let reply = finished_rows(32, &"x".repeat(64 * 1024));
        let result =
            crate::timeline::tests::http_probe(vec![(route, None, reply, false)], async |b, _| {
                list(&b, &b.workspace, &b.session).await
            });
        assert!(matches!(result, ListOutcome::Ok { items, .. } if items.len() == 32));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn run_never_publishes_a_snapshot_for_a_different_automation() {
        let route =
            "POST /api/workspaces/workspace/sessions/session/automations/aut_target/run HTTP/1.1";
        let reply = json!({"status":"ok","automation":finished_rows(1, "")["automations"][0]});
        let result =
            crate::timeline::tests::http_probe(vec![(route, None, reply, false)], async |b, _| {
                mutate(&b, &b.workspace, &b.session, "aut_target", Action::Run).await
            });
        assert!(matches!(result, MutationOutcome::Error { .. }));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clear_done_requires_a_confirmed_deletion_summary() {
        let route = "DELETE /api/workspaces/workspace/sessions/session/automations/done HTTP/1.1";
        for reply in [
            json!({"status":"error"}),
            json!({"status":"error","deleted":1,"failed":0}),
            json!({"status":"ok","deleted":1}),
            json!({"status":"ok","deleted":-1,"failed":0}),
        ] {
            let result = crate::timeline::tests::http_probe(
                vec![(route, None, reply, false)],
                async |b, _| delete_done(&b, &b.workspace, &b.session, &["aut_1".into()]).await,
            );
            assert!(
                matches!(result, DeleteDoneOutcome::Error { .. }),
                "{result:?}"
            );
        }
    }

    fn sample(
        id: &str,
        status: &str,
        due: Option<f64>,
        outcome: Option<&str>,
    ) -> SessionAutomation {
        parse_automation(&json!({
            "id": id,
            "name": format!("Task {id}"),
            "status": status,
            "trigger": { "type": "every", "every": "15 minutes" },
            "tz": "Europe/Paris",
            "action": { "type": "prompt", "prompt": "Ping", "target": { "subagent": "reviewer", "model": "google/gemini-helium" } },
            "timeout": "90 seconds",
            "runCount": 3,
            "nextDueAt": due,
            "lastOutcome": outcome,
            "createdAt": 1000.0,
            "updatedAt": 2000.0,
        }))
        .unwrap()
    }

    #[test]
    fn parses_list_variants_and_sorts_like_solid() {
        assert_eq!(
            parse_list_response(&json!({ "status": "unsupported" })),
            ListOutcome::Unsupported
        );
        assert_eq!(
            parse_list_response(&json!({ "status": "unavailable" })),
            ListOutcome::Unavailable
        );
        let mut live = vec![
            sample("aut_paused", "paused", None, None),
            sample("aut_late", "active", Some(200.0), None),
            sample("aut_soon", "active", Some(100.0), None),
            sample("aut_fail", "active", Some(500.0), Some("failed")),
        ];
        sort_live(&mut live);
        let ids: Vec<&str> = live.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["aut_fail", "aut_soon", "aut_late", "aut_paused"]);
        assert_eq!(live[0].timeout.as_deref(), Some("90 seconds"));
        assert!(
            matches!(&live[0].action, AutomationAction::Prompt { target_model: Some(m), .. } if m == "google/gemini-helium")
        );
    }

    #[test]
    fn model_included_matches_solid_missing_or_zero_cost() {
        let parsed = crate::agent_api::models(&json!({
            "data": [
                { "id": "sub-missing", "providerID": "agy-agent", "name": "Missing", "enabled": true },
                { "id": "sub-empty", "providerID": "agy-agent", "name": "Empty", "enabled": true, "cost": [] },
                { "id": "sub-zero", "providerID": "agy-agent", "name": "Zero", "enabled": true, "cost": [{"input": 0, "output": 0}] },
                { "id": "paid", "providerID": "anthropic", "name": "Paid", "enabled": true, "cost": [{"input": 3.0, "output": 15.0}] }
            ]
        }))
        .unwrap();
        let included_of = |id: &str| {
            parsed
                .iter()
                .find(|m| m.reference["id"] == id)
                .expect(id)
                .included
        };
        assert!(included_of("sub-missing"));
        assert!(included_of("sub-empty"));
        assert!(included_of("sub-zero"));
        assert!(!included_of("paid"));
    }

    #[test]
    fn parses_float_run_count_from_json_number() {
        let float_count = json!({
            "id": "aut_float_1",
            "name": "Veille Rune Android",
            "status": "active",
            "tz": "Europe/Paris",
            "runCount": 363.0,
            "createdAt": 1_700_000_000_000.0,
            "updatedAt": 1_700_000_001_000.0,
            "trigger": { "type": "every", "every": "5 minutes" },
            "action": { "type": "prompt", "prompt": "Ping" }
        });
        let parsed = parse_automation(&float_count).expect("float runCount must parse");
        assert_eq!(parsed.run_count, 363);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn delete_done_uses_bulk_endpoint_and_falls_back_on_404() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let mut paths = Vec::new();
                for (status, body) in [
                    ("200 OK", r#"{"status":"ok","deleted":3,"failed":0}"#),
                    ("404 Not Found", r#"{"error":"not found"}"#),
                    ("200 OK", r#"{"status":"ok"}"#),
                    ("200 OK", r#"{"status":"ok"}"#),
                    ("404 Not Found", r#"{"error":"not found"}"#),
                    ("200 OK", r#"{"status":"#),
                ] {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap();
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    paths.push(first);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                }
                paths
            });

            let backend = Backend::connect(&format!("http://{addr}/"), "").await.unwrap();
            let bulk = delete_done(&backend, "ws1", "ses1", &[]).await;
            assert_eq!(bulk, DeleteDoneOutcome::Ok { deleted: 3, failed: 0 });

            let fallback = delete_done(
                &backend,
                "ws1",
                "ses1",
                &["aut_d1".into(), "aut_d2".into()],
            )
            .await;
            assert_eq!(fallback, DeleteDoneOutcome::Ok { deleted: 2, failed: 0 });

            let incomplete = delete_done(&backend, "ws1", "ses1", &["aut_d3".into()]).await;
            let paths = server.await.unwrap();
            assert!(paths[0].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/done "));
            assert!(paths[1].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/done "));
            assert!(paths[2].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/aut_d1 "));
            assert!(paths[3].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/aut_d2 "));
            assert!(matches!(incomplete, DeleteDoneOutcome::Error { .. }), "{incomplete:?}");
        });
    }

    #[test]
    fn parses_can_run_now_flag_with_false_default() {
        assert_eq!(
            parse_list_response(&json!({ "status": "ok", "automations": [] })),
            ListOutcome::Ok {
                items: Vec::new(),
                can_run_now: false,
            }
        );
        assert_eq!(
            parse_list_response(&json!({ "status": "ok", "automations": [], "canRunNow": true })),
            ListOutcome::Ok {
                items: Vec::new(),
                can_run_now: true,
            }
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn run_action_posts_to_run_endpoint() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap();
                let first = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let body = r#"{"status":"ok"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                first
            });
            let backend = Backend::connect(&format!("http://{addr}/"), "").await.unwrap();
            let outcome = mutate(&backend, "ws1", "ses1", "aut_run1", Action::Run).await;
            assert_eq!(outcome, MutationOutcome::Ok(None));
            let line = server.await.unwrap();
            assert!(line.starts_with("POST /api/workspaces/ws1/sessions/ses1/automations/aut_run1/run "));
        });
    }
}
