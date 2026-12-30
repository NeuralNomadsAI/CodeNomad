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
) -> Result<Observed, Unread> {
    let jobs_path = format!("/api/experimental/job?sessionID={session}&descendants=true&status=running");
    let jobs = read(app, endpoint, cancel, session, &jobs_path)
        .await?
        .as_array()
        .ok_or_else(|| unexpected(&jobs_path))?
        .iter()
        .filter(|job| job_holds_pass(job, opened))
        .count();
    let inbox_path = format!("/api/session/{session}/inbox");
    let inbox = read(app, endpoint, cancel, session, &inbox_path)
        .await?
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| unexpected(&inbox_path))?;
    let path = "/api/session/active";
    let active = read(app, endpoint, cancel, session, path).await?;
    let active = active.as_object().ok_or_else(|| unexpected(path))?.contains_key(session);
    let stop_again = latest_stop(app, endpoint, cancel, session).await?;
    Ok(Observed { stop, jobs, inbox, active, stop_again, now: super::now() })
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
            .route("/api/session/active", get(|| async { Json(json!({ "data": {} })) }))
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
        let observed = rest(&app, &endpoint, &cancel, "ses_1", stop.clone(), Some(2)).await.unwrap();
        assert_eq!(observed.jobs, 0);

        state
            .jobs
            .lock()
            .unwrap()
            .push(json!({ "id": "job_cmd", "kind": "shell", "status": "running", "time": { "started": 10 } }));
        let observed = rest(&app, &endpoint, &cancel, "ses_1", stop, Some(2)).await.unwrap();
        assert_eq!(observed.jobs, 1);

        super::super::stop::interrupt(&app, &endpoint, "ses_1", &[]).await.unwrap();
        assert_eq!(state.interrupted.lock().unwrap().as_slice(), ["ses_1"]);
        assert_eq!(state.cancelled.lock().unwrap().as_slice(), ["job_srv", "job_cmd"]);
    }
}
