use super::*;
use crate::{App, auth, files, opencode, settings};
use axum::{
    Json,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[path = "remote_tests/browser_hold.rs"]
mod browser_hold;
#[path = "remote_tests/memory_gate.rs"]
mod memory_gate;
#[path = "remote_tests/provider_accounts.rs"]
mod provider_accounts;
#[path = "remote_tests/route_catalog.rs"]
mod route_catalog;
#[path = "remote_tests/session_controls.rs"]
mod session_controls;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct NativeState {
    root: PathBuf,
    foreign: PathBuf,
    calls: Mutex<Vec<String>>,
    global_form_scopes: Mutex<Vec<(String, Option<String>, Option<String>)>>,
}

async fn fake_native(State(state): State<Arc<NativeState>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query_dir = req.uri().query().and_then(|q| {
        reqwest::Url::parse(&format!("http://localhost/?{q}"))
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == "location[directory]")
            .map(|(_, v)| v.into_owned())
    });
    let header_dir = req.headers().get("x-opencode-directory").and_then(|v| v.to_str().ok()).map(str::to_owned);
    state.calls.lock().unwrap().push(format!("{method} {path}"));
    match (method, path.as_str()) {
        (Method::GET, "/api/config") => Json(json!([{"type": "directory", "path": state.root}])).into_response(),
        (Method::GET, "/api/location") => Json(json!({
            "directory": state.root,
            "project": {"id": "prj_remote_test", "directory": state.root, "canonical": state.root}
        }))
        .into_response(),
        (Method::GET, "/api/worktree") => Json(json!([{"directory": state.root}])).into_response(),
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/plugin") if query_dir.as_deref() == state.root.to_str() => Json(
            json!({"location":{"directory":state.root},"data":[{"id":"opencode.goal","state":{"status":"active"}}]}),
        )
        .into_response(),
        (Method::POST, "/api/rpc/opencode.goal/get") if query_dir.as_deref() == state.root.to_str() => {
            let body = axum::body::to_bytes(req.into_body(), 4096).await.ok();
            let body: Option<Value> = body.and_then(|b| serde_json::from_slice(&b).ok());
            if body == Some(json!({"input":{"sessionID":"ses_goal_moved"}})) {
                return Json(json!({"output":null})).into_response();
            }
            if body != Some(json!({"input":{"sessionID":"ses_owned"}})) {
                return Status::BAD_REQUEST.into_response();
            }
            Json(json!({"output":{"id":"g1","objective":"Ship it","status":"paused","rounds":3,"maxRounds":12,
                "updatedAt":10,"privateBookkeeping":true}}))
            .into_response()
        }
        (Method::PUT, "/api/session/ses_owned/environment") => Status::NO_CONTENT.into_response(),
        (Method::POST, "/api/session/ses_owned/command") => {
            let body = axum::body::to_bytes(req.into_body(), 4096).await.ok();
            let body: Option<Value> = body.and_then(|b| serde_json::from_slice(&b).ok());
            if body.is_some_and(|body| {
                body["name"] == "goal"
                    && body["delivery"] == "steer"
                    && matches!(body["text"].as_str(), Some("pause" | "resume" | "clear"))
            }) {
                Status::NO_CONTENT.into_response()
            } else {
                Status::BAD_REQUEST.into_response()
            }
        }
        (Method::GET, "/api/session/ses_owned") => Json(json!({
            "data": {
                "id": "ses_owned",
                "projectID": "prj_remote_test",
                "location": {"directory": state.root},
                "time": {"created": 1}
            }
        }))
        .into_response(),
        (Method::GET, "/api/experimental/session/ses_owned/instructions/entries") => {
            let query = req.uri().query().unwrap_or_default();
            let voice =
                if query.contains("fixture-large=1") { "x".repeat(8 * 1024 * 1024) } else { "fixture voice".into() };
            let status = if query.contains("fixture-partial=1") {
                for name in [header::RANGE, header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE] {
                    assert!(!req.headers().contains_key(name));
                }
                assert_ne!(
                    req.headers().get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()),
                    Some("fixture-codec")
                );
                Status::PARTIAL_CONTENT
            } else {
                Status::OK
            };
            (
                status,
                Json(json!({"data":[
                    {"key":"codenomad.memory","value":"fixture memory"},
                    {"key":"codenomad.voice-mode","value":voice}
                ]})),
            )
                .into_response()
        }
        (Method::PUT | Method::DELETE, p)
            if p.starts_with("/api/experimental/session/ses_owned/instructions/entries/") =>
        {
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, "/api/session/ses_foreign") => Json(json!({
            "data": {
                "id": "ses_foreign",
                "projectID": "prj_foreign",
                "location": {"directory": state.foreign},
                "time": {"created": 1}
            }
        }))
        .into_response(),
        (Method::GET, "/api/session/ses_goal_moved") => {
            let reads =
                state.calls.lock().unwrap().iter().filter(|call| *call == "GET /api/session/ses_goal_moved").count();
            Json(json!({"data":{"id":"ses_goal_moved","projectID":"prj_remote_test",
                "location":{"directory": if reads <= 2 { &state.root } else { &state.foreign }}}}))
            .into_response()
        }
        (Method::GET, "/api/session/ses_owned/permission/per_1") => Json(json!({
            "data": {
                "id": "per_1",
                "sessionID": "ses_owned",
                "tool": "bash",
                "action": "bash",
                "resources": ["echo hi"]
            }
        }))
        .into_response(),
        (Method::POST, "/api/session/ses_owned/permission/per_1/reply") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_owned/permission") => Json(json!({
            "data": [
                null,
                true,
                {"id":"per_large","sessionID":"ses_owned","action":"edit","resources":["large.rs"],
                 "metadata":{"diff":"a".repeat(17 * 1024 * 1024)}},
                {"id":"per_other","sessionID":"ses_owned","action":"edit","resources":["other.rs"],
                 "metadata":{"files":[{"file":"other.rs","patch":"b".repeat(31_000)}]}}
            ]
        }))
        .into_response(),
        (Method::GET, "/api/session/ses_owned/permission/per_large") => Json(json!({
            "data": {
                "id": "per_large",
                "sessionID": "ses_owned",
                "action": "edit",
                "resources": ["large.rs"],
                "metadata": {"diff": "a".repeat(17 * 1024 * 1024)}
            }
        }))
        .into_response(),
        (Method::POST, "/api/session/ses_owned/permission/per_large/reply") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_owned/permission/per_stalled") => {
            let prefix =
                br#"{"data":{"id":"per_stalled","sessionID":"ses_owned","action":"edit","resources":["a"],"metadata":"#;
            let stream = futures_util::stream::once(async {
                Ok::<_, std::convert::Infallible>(bytes::Bytes::from_static(prefix))
            });
            let stream = futures_util::StreamExt::chain(stream, futures_util::stream::pending());
            ([("content-type", "application/json")], axum::body::Body::from_stream(stream)).into_response()
        }
        (Method::POST, "/api/session/ses_owned/permission/per_stalled/reply") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_owned/permission/per_other") => Json(json!({
            "data": {"id":"per_other","sessionID":"ses_owned","action":"edit","resources":["other.rs"],
                     "metadata":{"files":[{"file":"other.rs","patch":"b".repeat(31_000)}]}}
        }))
        .into_response(),
        (Method::POST, "/api/session/ses_owned/permission/per_other/reply") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_owned/permission/per_wrong") => Json(json!({
            "data": {"id":"per_wrong","sessionID":"ses_foreign","metadata":{"diff":"outside scope"}}
        }))
        .into_response(),
        (Method::GET, "/api/session/ses_owned/form/frm_1") => Json(json!({
            "data": {
                "id": "frm_1",
                "sessionID": "ses_owned",
                "title": "Confirm",
                "fields": [],
                "state": {"status": "pending"}
            }
        }))
        .into_response(),
        (Method::POST, "/api/session/ses_owned/form/frm_1/reply") => Status::NO_CONTENT.into_response(),
        (Method::DELETE, "/api/session/ses_owned/form/frm_1") => Status::NO_CONTENT.into_response(),
        (Method::POST, "/api/session/global/form/frm_g1/reply") => {
            state.global_form_scopes.lock().unwrap().push(("reply".into(), query_dir, header_dir));
            Status::NO_CONTENT.into_response()
        }
        (Method::DELETE, "/api/session/global/form/frm_g1") => {
            state.global_form_scopes.lock().unwrap().push(("cancel".into(), query_dir, header_dir));
            Status::NO_CONTENT.into_response()
        }
        (Method::POST, "/api/session/ses_owned/revert/stage") => Json(json!({"staged": true})).into_response(),
        (Method::DELETE, "/api/session/ses_owned/revert") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_owned/inbox") => {
            Json(json!([{"id": "inb_1", "delivery": "queue"}])).into_response()
        }
        (Method::PATCH, "/api/session/ses_owned/inbox/inb_1") => {
            let body = axum::body::to_bytes(req.into_body(), 4096).await.ok();
            let parsed: Option<Value> = body.and_then(|b| serde_json::from_slice(&b).ok());
            if parsed == Some(json!({"delivery": "steer"})) {
                Status::NO_CONTENT.into_response()
            } else {
                Status::BAD_REQUEST.into_response()
            }
        }
        (Method::DELETE, "/api/session/ses_owned/inbox/inb_1") => Status::NO_CONTENT.into_response(),
        (Method::POST, "/api/session/ses_owned/fork") => Json(json!({
            "data": {
                "id": "ses_forked",
                "projectID": "prj_remote_test",
                "fork": {"sessionID": "ses_owned"},
                "location": {"directory": state.root},
                "time": {"created": 2}
            }
        }))
        .into_response(),
        (Method::DELETE, "/api/session/ses_owned") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/integration/openai") => Json(json!({
            "location": {"directory": state.root},
            "data": {
                "id": "openai",
                "name": "OpenAI",
                "methods": [],
                "connections": [
                    {"type": "credential", "id": "cre_1", "label": "default", "method": "oauth"},
                    {"type": "credential", "id": "cre_2", "label": "Work", "method": "oauth"}
                ]
            }
        }))
        .into_response(),
        (Method::GET, "/api/credential") => {
            let exp = crate::shared::now_ms() + 3_600_000;
            Json(json!({
                "data": [
                    {
                        "id": "cre_1",
                        "integrationID": "openai",
                        "label": "default",
                        "active": true,
                        "value": {
                            "type": "oauth",
                            "methodID": "chatgpt-browser",
                            "access": "secret-remote-1",
                            "expires": exp,
                            "metadata": {"accountID": "acct-1", "email": "one@example.com"}
                        }
                    },
                    {
                        "id": "cre_2",
                        "integrationID": "openai",
                        "label": "Work",
                        "active": false,
                        "value": {
                            "type": "oauth",
                            "methodID": "chatgpt-browser",
                            "access": "secret-remote-2",
                            "expires": exp,
                            "metadata": {"accountID": "acct-2", "email": "two@example.com"}
                        }
                    }
                ]
            }))
            .into_response()
        }
        (Method::POST, "/api/credential/cre_1/activate") => Status::NO_CONTENT.into_response(),
        (Method::PATCH, "/api/credential/cre_1") => Status::NO_CONTENT.into_response(),
        (Method::DELETE, "/api/credential/cre_1") => Status::NO_CONTENT.into_response(),
        (Method::POST, p) if p.starts_with("/api/integration/") && p.contains("/connect/") => {
            Json(json!({"data": {"attemptID": "att_remote", "mode": "code", "url": "https://example.test/oauth"}}))
                .into_response()
        }
        (Method::DELETE, p) if p.starts_with("/api/integration/") && p.contains("/connect/") => {
            Status::NO_CONTENT.into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

fn per_request_channel(
    origin: String,
    origins: Arc<[String]>,
    ingress: bool,
) -> impl Fn(Request, Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>> + Clone {
    move |mut req: Request, next: Next| {
        let channel = tls::Channel {
            origin: origin.clone(),
            origins: origins.clone(),
            ingress,
            socket: CancellationToken::new(),
            principal: Arc::new(Mutex::new(None)),
        };
        req.extensions_mut().insert(channel);
        Box::pin(next.run(req))
    }
}

fn build_app(
    dir: &std::path::Path,
    native: opencode::Native,
    devices: Arc<crate::shared::panic_guard::Lock<devices::Devices>>,
) -> Shared {
    let auth = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let root = dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let settings =
        settings::Settings::new(settings::document::Location::resolve(root.join("config.yaml").to_str().unwrap()));
    Arc::new(App::new(
        auth,
        0,
        root.clone(),
        root,
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        Some(devices),
        files::watch::Watches::new(tx),
    ))
}

async fn pair_browser(
    client: &reqwest::Client,
    app: &Shared,
    base: &str,
    host: &str,
    origin: &str,
    ingress: bool,
) -> String {
    let payload =
        if ingress { axum::body::Bytes::new() } else { axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)) };
    let issued = devices::issue(State(app.clone()), payload).await;
    assert_eq!(issued.status(), Status::OK);
    let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
    let link: Value = serde_json::from_slice(&body).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();
    let paired = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
}

async fn pair_server_device(
    client: &reqwest::Client,
    app: &Shared,
    base: &str,
    host: &str,
    origin: &str,
    ingress: bool,
) -> String {
    let payload =
        if ingress { axum::body::Bytes::new() } else { axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)) };
    let issued = devices::issue(State(app.clone()), payload).await;
    assert_eq!(issued.status(), Status::OK);
    let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
    let link: Value = serde_json::from_slice(&body).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();
    let paired = client
        .post(format!("{base}/api/remote-control/server-pair"))
        .header(header::HOST, host)
        .header("x-codenomad-server-pairing", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .body(json!({"code": code, "hostName": "peer-host"}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let payload: Value = paired.json().await.unwrap();
    let cred = payload["credential"].as_str().unwrap();
    format!("{}={cred}", devices::COOKIE)
}
