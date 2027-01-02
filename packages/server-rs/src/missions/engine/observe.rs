//! What a coordinator conversation is doing, read from OpenCode.
use std::time::Duration;

use axum::http::{Method, StatusCode as Status};
use codenomad_missions::{Ending, Observed, Stop};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    App,
    opencode_wire::{self, Endpoint},
};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BYTES: usize = 1024 * 1024;
const MAX_DESCRIBED_JOBS: usize = 8;

pub(super) struct Rest {
    pub observed: Observed,
    pub quiet_jobs: String,
}

#[derive(Debug)]
pub(super) enum Unread {
    /// The conversation was deleted.
    Gone,
    /// The server is shutting down.
    Stopped,
    Failed(String),
}

pub(super) async fn latest_stop(
    app: &App,
    endpoint: &Endpoint,
    stop: &CancellationToken,
    session: &str,
) -> Result<Option<Stop>, Unread> {
    if !opencode_wire::valid_id(session) {
        return Err(Unread::Gone);
    }
    let path = format!("/api/session/{session}/message?type=idle&order=desc&limit=1");
    let data = read(app, endpoint, stop, session, &path).await?;
    let rows = data.as_array().ok_or_else(|| unexpected(&path))?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let ending = match row["outcome"].as_str() {
        Some("succeeded") => Ending::Succeeded,
        Some("failed") => Ending::Failed,
        Some("interrupted") => Ending::Interrupted,
        _ => return Err(unexpected(&path)),
    };
    match (row["type"].as_str(), row["id"].as_str(), row["time"]["created"].as_i64()) {
        (Some("idle"), Some(id), Some(at)) => Ok(Some(Stop { id: id.to_owned(), ending, at })),
        _ => Err(unexpected(&path)),
    }
}

/// Where the conversation runs.
pub(super) async fn directory(
    app: &App,
    endpoint: &Endpoint,
    stop: &CancellationToken,
    session: &str,
) -> Result<String, Unread> {
    if !opencode_wire::valid_id(session) {
        return Err(Unread::Gone);
    }
    let path = format!("/api/session/{session}");
    let record = read(app, endpoint, stop, session, &path).await?;
    record["location"]["directory"].as_str().map(str::to_owned).ok_or_else(|| unexpected(&path))
}

/// The reads that follow `stop`, in the order `Observed` requires. Any missing answer is an error: never guess idle.
/// A shell command started before the pass was `opened`, or marked `persistent`, is not work the pass waits for.
pub(super) async fn rest(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    session: &str,
    stop: Option<Stop>,
    opened: Option<i64>,
) -> Result<Rest, Unread> {
    let jobs_path = format!("/api/experimental/job?sessionID={session}&descendants=true&status=running");
    let jobs_value = read(app, endpoint, cancel, session, &jobs_path).await?;
    let holding: Vec<&Value> = jobs_value
        .as_array()
        .ok_or_else(|| unexpected(&jobs_path))?
        .iter()
        .filter(|job| job_holds_pass(job, opened))
        .collect();
    let jobs = holding.len();
    let latest_job_started = holding.iter().filter_map(|job| job["time"]["started"].as_i64()).max();
    let inbox_path = format!("/api/session/{session}/inbox");
    let inbox = read(app, endpoint, cancel, session, &inbox_path)
        .await?
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| unexpected(&inbox_path))?;
    let path = "/api/session/active";
    let active_value = read(app, endpoint, cancel, session, path).await?;
    let active_map = active_value.as_object().ok_or_else(|| unexpected(path))?;
    let active = active_map.contains_key(session);
    let jobs_active = holding.iter().any(|job| job_session_active(job, active_map));
    let stop_again = latest_stop(app, endpoint, cancel, session).await?;
    let now = super::now();
    let quiet_jobs = describe_jobs(&holding, session, now);
    Ok(Rest {
        observed: Observed { stop, jobs, jobs_active, latest_job_started, inbox, active, stop_again, now },
        quiet_jobs,
    })
}

const MAX_PENDING_CHECK_SESSIONS: usize = 16;

/// Checks whether the coordinator conversation or any open running task subagent holds a live
/// OpenCode permission or form request. Fails closed (`Err`) on read errors so callers never
/// falsely assume an input wait cleared or appeared.
pub(super) async fn has_pending_input(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    coordinator: &str,
    task_sessions: &[String],
) -> Result<bool, Unread> {
    if !opencode_wire::valid_id(coordinator) {
        return Err(Unread::Gone);
    }
    let mut sessions = Vec::with_capacity(1 + task_sessions.len().min(MAX_PENDING_CHECK_SESSIONS - 1));
    sessions.push(coordinator);
    for sid in task_sessions {
        if sessions.len() >= MAX_PENDING_CHECK_SESSIONS {
            break;
        }
        if opencode_wire::valid_id(sid) && !sessions.contains(&sid.as_str()) {
            sessions.push(sid.as_str());
        }
    }
    for (index, sid) in sessions.into_iter().enumerate() {
        for suffix in ["permission", "form"] {
            let path = format!("/api/session/{sid}/{suffix}");
            match read(app, endpoint, cancel, sid, &path).await {
                Ok(data) => {
                    let rows = data.as_array().ok_or_else(|| unexpected(&path))?;
                    if !rows.is_empty() {
                        return Ok(true);
                    }
                }
                Err(Unread::Gone) if index > 0 => break,
                Err(err) => return Err(err),
            }
        }
    }
    Ok(false)
}

async fn read(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    session: &str,
    path: &str,
) -> Result<Value, Unread> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Unread::Stopped),
        res = app.native.request_at(endpoint, Method::GET, path).timeout(READ_TIMEOUT).send() => {
            res.map_err(|_| Unread::Failed("OpenCode did not answer".to_owned()))?
        }
    };
    let status = response.status();
    if status == Status::NOT_FOUND {
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Unread::Stopped),
            res = opencode_wire::read_json(response, MAX_BYTES) => res.ok(),
        };
        if body.is_some_and(|body| body["_tag"] == "SessionNotFoundError" && body["sessionID"] == session) {
            return Err(Unread::Gone);
        }
        return Err(Unread::Failed(format!("OpenCode answered HTTP 404 to {path}")));
    }
    if status != Status::OK {
        return Err(Unread::Failed(format!("OpenCode answered HTTP {} to {path}", status.as_u16())));
    }
    let mut body = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Unread::Stopped),
        res = opencode_wire::read_json(response, MAX_BYTES) => res.map_err(|_| unexpected(path))?,
    };
    Ok(body["data"].take())
}

fn job_holds_pass(job: &Value, opened: Option<i64>) -> bool {
    if !job["status"].as_str().is_none_or(|status| status == "running") {
        return false;
    }
    if job["kind"] == "shell" {
        if job["persistent"].as_bool() == Some(true) {
            return false;
        }
        let started = job["time"]["started"].as_i64();
        if opened.is_none_or(|opened| started.is_some_and(|started| started < opened)) {
            return false;
        }
    }
    true
}

fn job_session_active(job: &Value, active: &serde_json::Map<String, Value>) -> bool {
    let ids = [
        job["sessionID"].as_str(),
        job["childSessionID"].as_str(),
        (job["kind"] == "subagent").then(|| job["id"].as_str()).flatten(),
    ];
    ids.into_iter().flatten().any(|id| active.contains_key(id))
}

fn clean_field(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().filter(|ch| !ch.is_control()).take(max_chars).collect::<String>().trim().to_owned()
}

fn describe_jobs(holding: &[&Value], session: &str, now: i64) -> String {
    let mut parts: Vec<String> = holding
        .iter()
        .take(MAX_DESCRIBED_JOBS)
        .map(|job| {
            let id = job["id"]
                .as_str()
                .map(|s| clean_field(s, 64))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".into());
            let kind = job["kind"]
                .as_str()
                .map(|s| clean_field(s, 32))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "job".into());
            let owner = job["sessionID"].as_str().map(|s| clean_field(s, 64)).filter(|s| !s.is_empty() && s != session);
            let age = job["time"]["started"]
                .as_i64()
                .filter(|&started| started <= now)
                .map(|started| now.saturating_sub(started) / 60_000);
            let mut meta = match owner {
                Some(owner) => format!("{kind} in {owner}"),
                None => kind,
            };
            if let Some(mins) = age {
                meta.push_str(&format!(", {mins}m"));
            }
            format!("{id} ({meta})")
        })
        .collect();
    if holding.len() > MAX_DESCRIBED_JOBS {
        parts.push(format!("+{} more", holding.len() - MAX_DESCRIBED_JOBS));
    }
    parts.join(", ")
}

fn unexpected(path: &str) -> Unread {
    Unread::Failed(format!("OpenCode gave an unexpected answer to {path}"))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::{
        Json, Router,
        extract::{Path, State},
        routing::{get, post},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct MockState {
        jobs: Mutex<Vec<Value>>,
        active: Mutex<serde_json::Map<String, Value>>,
        cancelled: Mutex<Vec<String>>,
        interrupted: Mutex<Vec<String>>,
    }

    #[test]
    fn job_holds_pass_skips_persistent_shells_but_keeps_ordinary_and_non_shell_jobs() {
        let shell = |started: i64| json!({ "kind": "shell", "status": "running", "time": { "started": started } });
        assert!(!job_holds_pass(
            &json!({ "kind": "shell", "status": "running", "persistent": true, "time": { "started": 10 } }),
            Some(2)
        ));
        assert!(!job_holds_pass(
            &json!({ "kind": "shell", "status": "running", "persistent": true, "time": { "started": 10 } }),
            None
        ));
        assert!(job_holds_pass(
            &json!({ "kind": "shell", "status": "running", "persistent": false, "time": { "started": 10 } }),
            Some(2)
        ));
        // OpenCode 2.6.7 omits `persistent`.
        assert!(job_holds_pass(&shell(10), Some(2)));
        assert!(job_holds_pass(
            &json!({ "kind": "shell", "status": "running", "persistent": "true", "time": { "started": 10 } }),
            Some(2)
        ));
        assert!(!job_holds_pass(&shell(1), Some(2)));
        for kind in ["subagent", "codemode"] {
            assert!(job_holds_pass(
                &json!({ "kind": kind, "status": "running", "persistent": true, "time": { "started": 1 } }),
                Some(2)
            ));
        }
        for status in ["completed", "error", "cancelled"] {
            assert!(!job_holds_pass(&json!({ "kind": "shell", "status": status, "time": { "started": 10 } }), Some(2)));
        }
    }

    #[tokio::test]
    async fn rest_ignores_persistent_shell_while_interrupt_still_cancels_it() {
        let state = Arc::new(MockState::default());
        let router = Router::new()
            .route(
                "/api/experimental/job",
                get(|State(s): State<Arc<MockState>>| async move {
                    Json(json!({ "data": s.jobs.lock().unwrap().clone() }))
                }),
            )
            .route(
                "/api/experimental/job/{id}/cancel",
                post(|State(s): State<Arc<MockState>>, Path(id): Path<String>| async move {
                    s.cancelled.lock().unwrap().push(id);
                    Status::NO_CONTENT
                }),
            )
            .route("/api/session/{id}/inbox", get(|| async { Json(json!({ "data": [] })) }))
            .route(
                "/api/session/active",
                get(|State(s): State<Arc<MockState>>| async move {
                    Json(json!({ "data": Value::Object(s.active.lock().unwrap().clone()) }))
                }),
            )
            .route(
                "/api/session/{id}/message",
                get(|| async {
                    Json(json!({
                        "data": [{ "id": "msg_1", "type": "idle", "outcome": "succeeded", "time": { "created": 5 } }]
                    }))
                }),
            )
            .route(
                "/api/session/{id}/interrupt",
                post(|State(s): State<Arc<MockState>>, Path(id): Path<String>| async move {
                    s.interrupted.lock().unwrap().push(id);
                    Status::NO_CONTENT
                }),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let root = crate::shared::test_dir("missions-observe-persistent");
        let native = crate::opencode::Native::test_connection(addr);
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            root.join("config.yaml").to_str().unwrap(),
        ));
        let app = App::new(
            auth,
            0,
            root.clone(),
            root,
            false,
            settings,
            Value::Null,
            native,
            Default::default(),
            None,
            crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
        );
        let endpoint = app.native.endpoint().unwrap();
        let cancel = CancellationToken::new();
        let stop = Some(Stop { id: "msg_1".into(), ending: Ending::Succeeded, at: 5 });

        let persistent = json!({ "id": "job_srv", "kind": "shell", "status": "running", "persistent": true, "time": { "started": 10 } });
        state.jobs.lock().unwrap().push(persistent);
        let first = rest(&app, &endpoint, &cancel, "ses_1", stop.clone(), Some(2)).await.unwrap();
        assert_eq!(first.observed.jobs, 0);
        assert!(!first.observed.jobs_active);
        assert!(first.quiet_jobs.is_empty());

        let now = super::super::now();
        let old = now - 20 * 60_000;
        state.jobs.lock().unwrap().push(json!({
            "id": "job_cmd",
            "kind": "shell",
            "sessionID": "ses_sub",
            "status": "running",
            "time": { "started": old }
        }));
        state.jobs.lock().unwrap().push(json!({
            "id": "ses_sub",
            "kind": "subagent",
            "sessionID": "ses_1",
            "status": "running",
            "time": { "started": old }
        }));

        // Active descendant conversation keeps jobs_active true so the coordinator keeps waiting.
        state.active.lock().unwrap().insert("ses_sub".into(), json!({}));
        let active_rest = rest(&app, &endpoint, &cancel, "ses_1", stop.clone(), Some(2)).await.unwrap();
        assert_eq!(active_rest.observed.jobs, 2);
        assert!(active_rest.observed.jobs_active);
        assert_eq!(active_rest.observed.latest_job_started, Some(old));

        // Once the descendant is idle too, jobs_active clears and quiet_jobs names both jobs.
        state.active.lock().unwrap().clear();
        let quiet_rest = rest(&app, &endpoint, &cancel, "ses_1", stop, Some(2)).await.unwrap();
        assert_eq!(quiet_rest.observed.jobs, 2);
        assert!(!quiet_rest.observed.jobs_active);
        assert!(quiet_rest.quiet_jobs.contains("job_cmd (shell in ses_sub, 20m)"), "{}", quiet_rest.quiet_jobs);
        assert!(quiet_rest.quiet_jobs.contains("ses_sub (subagent, 20m)"), "{}", quiet_rest.quiet_jobs);

        super::super::stop::interrupt(&app, &endpoint, "ses_1", &[]).await.unwrap();
        assert_eq!(state.interrupted.lock().unwrap().as_slice(), ["ses_1"]);
        assert_eq!(state.cancelled.lock().unwrap().as_slice(), ["job_srv", "job_cmd", "ses_sub"]);
    }

    #[test]
    fn describe_jobs_strips_control_chars_caps_list_and_omits_future_age() {
        let now = 10 * 60_000;
        let rows: Vec<Value> = (0..10)
            .map(|i| {
                json!({
                    "id": format!("job_{i}\nignored"),
                    "kind": "shell\t",
                    "sessionID": if i == 0 { "ses_coord" } else { "ses_child" },
                    "time": { "started": if i == 0 { now + 5_000 } else { now - 5 * 60_000 } }
                })
            })
            .collect();
        let refs: Vec<&Value> = rows.iter().collect();
        let text = describe_jobs(&refs, "ses_coord", now);
        assert!(!text.contains('\n') && !text.contains('\t'), "{text}");
        assert!(text.starts_with("job_0ignored (shell), job_1ignored (shell in ses_child, 5m)"), "{text}");
        assert!(text.ends_with(", +2 more"), "{text}");
    }

    #[tokio::test]
    async fn has_pending_input_detects_coordinator_permission_subagent_form_and_fails_closed() {
        use axum::response::IntoResponse;
        use std::collections::HashMap;

        #[derive(Default)]
        struct PendingState {
            permissions: Mutex<HashMap<String, Vec<Value>>>,
            forms: Mutex<HashMap<String, Vec<Value>>>,
            gone: Mutex<Vec<String>>,
            fail_session: Mutex<Option<String>>,
        }

        let state = Arc::new(PendingState::default());
        let router = Router::new()
            .route(
                "/api/session/{id}/permission",
                get(|State(s): State<Arc<PendingState>>, Path(id): Path<String>| async move {
                    if s.fail_session.lock().unwrap().as_deref() == Some(id.as_str()) {
                        return Status::INTERNAL_SERVER_ERROR.into_response();
                    }
                    if s.gone.lock().unwrap().contains(&id) {
                        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                            .into_response();
                    }
                    let rows = s.permissions.lock().unwrap().get(&id).cloned().unwrap_or_default();
                    Json(json!({ "data": rows })).into_response()
                }),
            )
            .route(
                "/api/session/{id}/form",
                get(|State(s): State<Arc<PendingState>>, Path(id): Path<String>| async move {
                    if s.gone.lock().unwrap().contains(&id) {
                        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                            .into_response();
                    }
                    let rows = s.forms.lock().unwrap().get(&id).cloned().unwrap_or_default();
                    Json(json!({ "data": rows })).into_response()
                }),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let root = crate::shared::test_dir("missions-observe-pending-input");
        let native = crate::opencode::Native::test_connection(addr);
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            root.join("config.yaml").to_str().unwrap(),
        ));
        let app = App::new(
            auth,
            0,
            root.clone(),
            root,
            false,
            settings,
            Value::Null,
            native,
            Default::default(),
            None,
            crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
        );
        let endpoint = app.native.endpoint().unwrap();
        let cancel = CancellationToken::new();

        assert!(!has_pending_input(&app, &endpoint, &cancel, "ses_coord", &["ses_sub".into()]).await.unwrap());

        state.forms.lock().unwrap().insert("ses_sub".into(), vec![json!({ "id": "frm_1" })]);
        assert!(has_pending_input(&app, &endpoint, &cancel, "ses_coord", &["ses_sub".into()]).await.unwrap());
        state.forms.lock().unwrap().clear();

        state.gone.lock().unwrap().push("ses_sub".into());
        assert!(!has_pending_input(&app, &endpoint, &cancel, "ses_coord", &["ses_sub".into()]).await.unwrap());

        state.permissions.lock().unwrap().insert("ses_coord".into(), vec![json!({ "id": "per_1" })]);
        assert!(has_pending_input(&app, &endpoint, &cancel, "ses_coord", &[]).await.unwrap());
        state.permissions.lock().unwrap().clear();

        *state.fail_session.lock().unwrap() = Some("ses_coord".into());
        assert!(matches!(has_pending_input(&app, &endpoint, &cancel, "ses_coord", &[]).await, Err(Unread::Failed(_))));
    }
}
