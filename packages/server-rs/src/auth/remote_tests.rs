use super::*;
use crate::{App, Workspace, auth, files, memory, opencode, settings};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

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

#[tokio::test]
async fn paired_browser_and_server_device_admit_session_controls_and_reject_out_of_scope() {
    let dir = TempDir(crate::shared::test_dir("remote-b1-session-controls"));
    let root = dir.0.join("project");
    let foreign = dir.0.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();
    let foreign_encoded =
        percent_encoding::utf8_percent_encode(foreign.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let native_state = Arc::new(NativeState {
        root: root.clone(),
        foreign,
        calls: Mutex::new(Vec::new()),
        global_form_scopes: Mutex::new(Vec::new()),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_for_task = Arc::clone(&native_state);
    let native_task = tokio::spawn(async move {
        axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_for_task))
            .await
            .unwrap();
    });

    let host = "192.168.1.40:9898";
    let origin = format!("https://{host}");
    let origins = vec![origin.clone()];
    let devices = devices::open_for_test(&dir.0, origin.clone(), origins.clone());
    let app = build_app(&dir.0, opencode::Native::test_connection(native_addr), devices);
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
        id: ws_id,
        request_id: None,
        path: root.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": root}),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());

    let router = auth::remote_routes()
        .merge(crate::sessions::routes(CancellationToken::new()))
        .merge(crate::git::routes())
        .route("/workspaces/{id}/instance/{*route}", any(opencode::proxy::relay))
        .layer(from_fn_with_state((app.clone(), None), admit))
        .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), false)))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let browser_cookie = pair_browser(&client, &app, &base, host, &origin, false).await;
    let server_cookie = pair_server_device(&client, &app, &base, host, &origin, false).await;

    let prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/ses_owned");
    for (label, is_server, cookie) in [("browser", false, &browser_cookie), ("server-device", true, &server_cookie)] {
        let request = |method: Method, url: String| {
            let req = client.request(method, url).header(header::HOST, host).header(header::COOKIE, cookie);
            if is_server { req.header("x-codenomad-server-request", "1") } else { req.header(header::ORIGIN, &origin) }
        };
        let send = |method: Method, url: String, body: Option<Value>| {
            let mut req = request(method, url);
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };
        let entries = "/api/experimental/session/ses_owned/instructions/entries";
        let instructions_url = format!("{base}/workspaces/{ws_id}/instance{entries}");
        let instructions = send(Method::GET, instructions_url.clone(), None).await.unwrap();
        assert_eq!(instructions.status(), Status::OK);
        let data = instructions.json::<Value>().await.unwrap()["data"].as_array().unwrap().clone();
        assert_eq!(data.len(), if is_server { 2 } else { 1 });
        assert_eq!(data.last().unwrap()["key"], "codenomad.voice-mode");
        if !is_server {
            for method in [Method::PUT, Method::DELETE] {
                let body = (method == Method::PUT).then(|| json!({"value":"fixture voice"}));
                let memory =
                    send(method.clone(), format!("{instructions_url}/codenomad.memory"), body.clone()).await.unwrap();
                assert_eq!(memory.status(), Status::NOT_IMPLEMENTED);
                let voice =
                    send(method.clone(), format!("{instructions_url}/codenomad.voice-mode"), body).await.unwrap();
                assert_eq!(voice.status(), Status::NO_CONTENT);
                let calls = native_state.calls.lock().unwrap();
                assert!(!calls.contains(&format!("{method} {entries}/codenomad.memory")));
                assert!(calls.contains(&format!("{method} {entries}/codenomad.voice-mode")));
            }
            let large_url = format!("{instructions_url}?fixture-large=1");
            let partial = request(Method::GET, format!("{instructions_url}?fixture-partial=1"))
                .header(header::RANGE, "bytes=0-256")
                .header(header::IF_NONE_MATCH, "\"fixture\"")
                .header(header::IF_MODIFIED_SINCE, "Tue, 01 Dec 2026 12:00:00 GMT")
                .header(header::ACCEPT_ENCODING, "fixture-codec")
                .send()
                .await
                .unwrap();
            assert_eq!(partial.status(), Status::OK);
            assert_eq!(
                partial.json::<Value>().await.unwrap(),
                json!({"data":[{"key":"codenomad.voice-mode","value":"fixture voice"}]})
            );
            let redacted = send(Method::GET, large_url.clone(), None).await.unwrap();
            assert_eq!(redacted.status(), Status::OK);
            let redacted = redacted.json::<Value>().await.unwrap();
            let rows = redacted["data"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["value"].as_str().unwrap().len(), 8 * 1024 * 1024);
            assert!(
                app.settings.patch(settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok()
            );
            let large = send(Method::GET, large_url, None).await.unwrap();
            assert_eq!(large.status(), Status::OK);
            let large = large.json::<Value>().await.unwrap();
            let rows = large["data"].as_array().unwrap();
            assert_eq!(rows[0], json!({"key":"codenomad.memory","value":"fixture memory"}));
            assert_eq!(rows[1]["value"].as_str().unwrap().len(), 8 * 1024 * 1024);
            assert!(
                app.settings.patch(settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":false}})).is_ok()
            );
        } else {
            assert!(!crate::previews::backend::explicitly_enabled(&app));
            for method in [Method::PUT, Method::DELETE] {
                let body = (method == Method::PUT).then(|| json!({"value":"fixture memory"}));
                let response =
                    send(method.clone(), format!("{instructions_url}/codenomad.memory"), body).await.unwrap();
                assert_eq!(response.status(), Status::NO_CONTENT);
                assert!(native_state.calls.lock().unwrap().contains(&format!("{method} {entries}/codenomad.memory")));
            }
        }
        for route in ["git-stage/literal", "git-unstage/literal", "git-discard/confirmed"] {
            let response = send(
                Method::POST,
                format!("{base}/api/workspaces/{ws_id}/worktrees/root/{route}"),
                Some(json!({"paths": [], "staged": true, "alsoUnstaged": []})),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), Status::BAD_REQUEST, "{label} reaches {route} path validation");
            assert_eq!(response.json::<Value>().await.unwrap()["error"], "Invalid path count");
        }

        let goals = format!("{base}/api/workspaces/{ws_id}/sessions");
        let goal = send(Method::GET, format!("{goals}/ses_owned/goal"), None).await.unwrap();
        assert_eq!(goal.status(), Status::OK, "{label} goal");
        assert_eq!(goal.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            goal.json::<Value>().await.unwrap(),
            json!({"status":"goal","goal":{
                "id":"g1","objective":"Ship it","status":"paused","rounds":3,"maxRounds":12,"updatedAt":10
            }})
        );
        let foreign = send(Method::GET, format!("{goals}/ses_foreign/goal"), None).await.unwrap();
        assert_eq!(foreign.status(), Status::FORBIDDEN, "{label} foreign goal");
        let invalid = send(Method::GET, format!("{goals}/not_a_session/goal"), None).await.unwrap();
        assert_eq!(invalid.status(), Status::BAD_REQUEST);
        let overlong = send(Method::GET, format!("{goals}/ses_{}/goal", "a".repeat(97)), None).await.unwrap();
        assert_eq!(overlong.status(), Status::NOT_FOUND);
        for text in ["pause", "resume", "clear"] {
            let body = json!({"name":"goal","text":text,"delivery":"steer"});
            let command = send(Method::POST, format!("{prefix}/command"), Some(body.clone())).await.unwrap();
            assert_eq!(command.status(), Status::NO_CONTENT, "{label} goal {text}");
            let foreign = send(
                Method::POST,
                format!("{base}/workspaces/{ws_id}/instance/api/session/ses_foreign/command"),
                Some(body),
            )
            .await
            .unwrap();
            assert_eq!(foreign.status(), Status::FORBIDDEN, "{label} foreign goal {text}");
        }

        // Permission reply (B1 headline scenario)
        let perm = send(Method::POST, format!("{prefix}/permission/per_1/reply"), Some(json!({"decision": "once"})))
            .await
            .unwrap();
        assert_eq!(perm.status(), Status::NO_CONTENT, "{label} permission reply");
        let summary: Value = request(Method::GET, format!("{prefix}/permission"))
            .header("x-codenomad-permission-diff", "summary-v1")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let rows = summary["data"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row["metadata"]["codenomadPatchDeferred"], true);
            assert!(row["metadata"].get("diff").is_none());
        }
        let other: Value = request(Method::GET, format!("{prefix}/permission/per_other"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(other["data"]["metadata"]["files"][0]["patch"], "b".repeat(31_000));
        let foreign = request(Method::GET, format!("{prefix}/permission/per_wrong")).send().await.unwrap();
        assert_eq!(foreign.status(), Status::NOT_FOUND);
        let other_url = format!("{prefix}/permission/per_other/reply");
        let no_proof = request(Method::POST, other_url.clone())
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(no_proof.status(), Status::BAD_REQUEST, "{label} Rune approval requires review proof");
        let changed = request(Method::POST, other_url.clone())
            .header("x-codenomad-permission-review", "v1")
            .header("x-codenomad-permission-diff", "none")
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(changed.status(), Status::CONFLICT, "{label} did not approve the replaced patch");
        use sha2::{Digest, Sha256};
        let patch = format!("{:x}:{:x}", Sha256::digest("b".repeat(31_000)), Sha256::digest(b"other.rs"));
        let seen = format!("{:x}", Sha256::digest(format!("ses_owned\0per_other\0{patch}")));
        let unchanged = request(Method::POST, other_url)
            .header("x-codenomad-permission-review", "v1")
            .header("x-codenomad-permission-diff", seen)
            .json(&json!({"decision":"once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unchanged.status(), Status::NO_CONTENT, "{label} approved the reviewed patch");
        let historical =
            send(Method::POST, format!("{prefix}/permission/per_large/reply"), Some(json!({"decision": "once"})))
                .await
                .unwrap();
        assert_eq!(historical.status(), Status::BAD_GATEWAY, "{label} legacy approval retains its read bound");
        let large_rejection = request(Method::POST, format!("{prefix}/permission/per_large/reply"))
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision": "reject"}))
            .send()
            .await
            .unwrap();
        assert_eq!(large_rejection.status(), Status::NO_CONTENT, "{label} can reject a large patch");
        let stalled_rejection = request(Method::POST, format!("{prefix}/permission/per_stalled/reply"))
            .header("x-codenomad-permission-review", "v1")
            .json(&json!({"decision":"reject"}))
            .send()
            .await
            .unwrap();
        assert_eq!(stalled_rejection.status(), Status::NO_CONTENT, "{label} denial does not consume the patch body");

        // Question reply and reject (form cancel)
        let form_reply =
            send(Method::POST, format!("{prefix}/form/frm_1/reply"), Some(json!({"answer": {"q0": "yes"}})))
                .await
                .unwrap();
        assert_eq!(form_reply.status(), Status::NO_CONTENT, "{label} form reply");
        let form_cancel = send(Method::DELETE, format!("{prefix}/form/frm_1"), None).await.unwrap();
        assert_eq!(form_cancel.status(), Status::NO_CONTENT, "{label} form cancel");

        // Undo / redo (revert/stage + DELETE /revert)
        let undo = send(
            Method::POST,
            format!("{prefix}/revert/stage"),
            Some(json!({"messageID": "msg_1", "partID": "prt_1"})),
        )
        .await
        .unwrap();
        assert_eq!(undo.status(), Status::OK, "{label} revert/stage");
        let undo_bad_field =
            send(Method::POST, format!("{prefix}/revert/stage"), Some(json!({"messageID": "msg_1", "extra": 1})))
                .await
                .unwrap();
        assert_eq!(undo_bad_field.status(), Status::NOT_IMPLEMENTED, "{label} revert/stage rejects extra field");
        let redo = send(Method::DELETE, format!("{prefix}/revert"), None).await.unwrap();
        assert_eq!(redo.status(), Status::NO_CONTENT, "{label} delete revert");

        // Inbox list, delivery toggle (PATCH) and cancel (DELETE)
        let inbox_list = send(Method::GET, format!("{prefix}/inbox"), None).await.unwrap();
        assert_eq!(inbox_list.status(), Status::OK, "{label} inbox list");
        let inbox_steer =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "steer"}))).await.unwrap();
        assert_eq!(inbox_steer.status(), Status::NO_CONTENT, "{label} inbox patch steer");
        let inbox_bad_delivery =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "bogus"}))).await.unwrap();
        assert_eq!(inbox_bad_delivery.status(), Status::BAD_REQUEST, "{label} inbox patch invalid delivery");
        let inbox_extra_field =
            send(Method::PATCH, format!("{prefix}/inbox/inb_1"), Some(json!({"delivery": "queue", "extra": 1})))
                .await
                .unwrap();
        assert_eq!(inbox_extra_field.status(), Status::NOT_IMPLEMENTED, "{label} inbox patch extra field");
        let inbox_cancel = send(Method::DELETE, format!("{prefix}/inbox/inb_1"), None).await.unwrap();
        assert_eq!(inbox_cancel.status(), Status::NO_CONTENT, "{label} inbox cancel");
        let inbox_cancel_meta =
            send(Method::DELETE, format!("{prefix}/inbox/inb_1"), Some(json!({"metadata": {"schedule": true}})))
                .await
                .unwrap();
        assert_eq!(inbox_cancel_meta.status(), Status::FORBIDDEN, "{label} inbox cancel reserved metadata");

        // Fork and session delete
        let forked = send(Method::POST, format!("{prefix}/fork"), Some(json!({}))).await.unwrap();
        assert_eq!(forked.status(), Status::OK, "{label} fork");
        let deleted = send(Method::DELETE, prefix.clone(), None).await.unwrap();
        assert_eq!(deleted.status(), Status::NO_CONTENT, "{label} session delete");

        // DELETE with reserved Missions metadata is refused (403)
        let del_carrier_meta =
            send(Method::DELETE, prefix.clone(), Some(json!({"metadata": {"schedule": true}}))).await.unwrap();
        assert_eq!(del_carrier_meta.status(), Status::FORBIDDEN, "{label} session delete reserved metadata");
        let redo_carrier_meta =
            send(Method::DELETE, format!("{prefix}/revert"), Some(json!({"metadata": {"schedule": true}})))
                .await
                .unwrap();
        assert_eq!(redo_carrier_meta.status(), Status::FORBIDDEN, "{label} revert delete reserved metadata");

        // Global form reply and cancel (unscoped adds location[directory]; explicit header forwards without duplicating query; foreign refused)
        native_state.global_form_scopes.lock().unwrap().clear();
        let global_prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/global/form/frm_g1");
        let global_reply =
            send(Method::POST, format!("{global_prefix}/reply"), Some(json!({"answer": {"ok": true}}))).await.unwrap();
        assert_eq!(global_reply.status(), Status::NO_CONTENT, "{label} global form reply");
        let global_cancel = send(Method::DELETE, global_prefix.clone(), None).await.unwrap();
        assert_eq!(global_cancel.status(), Status::NO_CONTENT, "{label} global form cancel");
        let owned_encoded =
            percent_encoding::utf8_percent_encode(root.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let mut global_scoped = client
            .post(format!("{global_prefix}/reply"))
            .header(header::HOST, host)
            .header(header::COOKIE, cookie)
            .header("x-opencode-directory", owned_encoded.as_str())
            .json(&json!({"answer": {"ok": true}}));
        if is_server {
            global_scoped = global_scoped.header("x-codenomad-server-request", "1");
        } else {
            global_scoped = global_scoped.header(header::ORIGIN, &origin);
        }
        assert_eq!(
            global_scoped.send().await.unwrap().status(),
            Status::NO_CONTENT,
            "{label} global form owned header"
        );
        let root_str = root.to_string_lossy().into_owned();
        assert_eq!(
            *native_state.global_form_scopes.lock().unwrap(),
            vec![
                ("reply".into(), Some(root_str.clone()), None),
                ("cancel".into(), Some(root_str), None),
                ("reply".into(), None, Some(owned_encoded)),
            ],
            "{label} global form upstream location scopes"
        );
        let mut global_foreign = client
            .post(format!("{global_prefix}/reply"))
            .header(header::HOST, host)
            .header(header::COOKIE, cookie)
            .header("x-opencode-directory", foreign_encoded.as_str())
            .json(&json!({"answer": {"ok": true}}));
        if is_server {
            global_foreign = global_foreign.header("x-codenomad-server-request", "1");
        } else {
            global_foreign = global_foreign.header(header::ORIGIN, &origin);
        }
        assert_eq!(global_foreign.send().await.unwrap().status(), Status::FORBIDDEN, "{label} global form foreign dir");

        // Out-of-scope refusals: foreign session (403), unallowlisted native route (403), host management (404)
        let foreign_prefix = format!("{base}/workspaces/{ws_id}/instance/api/session/ses_foreign");
        let foreign_perm =
            send(Method::POST, format!("{foreign_prefix}/permission/per_1/reply"), Some(json!({"decision": "once"})))
                .await
                .unwrap();
        assert_eq!(foreign_perm.status(), Status::FORBIDDEN, "{label} foreign permission reply");
        let foreign_redo = send(Method::DELETE, format!("{foreign_prefix}/revert"), None).await.unwrap();
        assert_eq!(foreign_redo.status(), Status::FORBIDDEN, "{label} foreign delete revert");
        let foreign_inbox_list = send(Method::GET, format!("{foreign_prefix}/inbox"), None).await.unwrap();
        assert_eq!(foreign_inbox_list.status(), Status::FORBIDDEN, "{label} foreign inbox list");
        let foreign_inbox_patch =
            send(Method::PATCH, format!("{foreign_prefix}/inbox/inb_1"), Some(json!({"delivery": "steer"})))
                .await
                .unwrap();
        assert_eq!(foreign_inbox_patch.status(), Status::FORBIDDEN, "{label} foreign inbox patch");
        let foreign_inbox_cancel = send(Method::DELETE, format!("{foreign_prefix}/inbox/inb_1"), None).await.unwrap();
        assert_eq!(foreign_inbox_cancel.status(), Status::FORBIDDEN, "{label} foreign inbox cancel");
        let unallowlisted =
            send(Method::POST, format!("{base}/workspaces/{ws_id}/instance/api/not-allowed"), Some(json!({})))
                .await
                .unwrap();
        assert_eq!(unallowlisted.status(), Status::FORBIDDEN, "{label} unallowlisted native route");
        let host_admin =
            send(Method::POST, format!("{base}/api/remote-control/start"), Some(json!({}))).await.unwrap();
        assert_eq!(host_admin.status(), Status::NOT_FOUND, "{label} host-only route");
    }

    // Unpaired client is refused with 401 on admitted session control routes.
    let unpaired = client
        .post(format!("{prefix}/permission/per_1/reply"))
        .header(header::HOST, host)
        .header(header::ORIGIN, &origin)
        .json(&json!({"decision": "once"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired.status(), Status::UNAUTHORIZED);
    let unpaired_goal = client
        .get(format!("{base}/api/workspaces/{ws_id}/sessions/ses_owned/goal"))
        .header(header::HOST, host)
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired_goal.status(), Status::UNAUTHORIZED);
    let moved = client
        .get(format!("{base}/api/workspaces/{ws_id}/sessions/ses_goal_moved/goal"))
        .header(header::HOST, host)
        .header(header::COOKIE, &browser_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(moved.json::<Value>().await.unwrap(), json!({"status":"unavailable"}));

    server_task.abort();
    native_task.abort();
}

#[test]
fn remote_memory_server_exception_requires_a_server_device_on_direct_https() {
    let authenticated_server_request = true;
    let direct = false;
    let ingress = true;
    let browser_device = false;
    let server_device = true;

    assert!(!server_memory_allowed(authenticated_server_request, browser_device, direct));
    assert!(server_memory_allowed(authenticated_server_request, server_device, direct));
    assert!(!server_memory_allowed(authenticated_server_request, server_device, ingress));
}

#[tokio::test]
async fn remote_memory_requires_multi_backend_for_browsers_and_preserves_local_and_direct_server_device() {
    let dir = TempDir(crate::shared::test_dir("remote-m2-memory-gate"));
    let direct_host = "192.168.1.41:9898";
    let direct_origin = format!("https://{direct_host}");
    let ingress_host = "remote.example.test";
    let ingress_origin = format!("https://{ingress_host}");

    let direct_devices = devices::open_for_test(&dir.0, direct_origin.clone(), vec![direct_origin.clone()]);
    let direct_app = build_app(&dir.0, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()), direct_devices);
    let ingress_dir = TempDir(crate::shared::test_dir("remote-m2-memory-ingress"));
    let ingress_devices = devices::open_ingress_for_test(&ingress_dir.0, ingress_origin.clone());
    let ingress_app =
        build_app(&ingress_dir.0, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()), ingress_devices);

    // Local router (no remote admit middleware): memory works without a multiBackend opt-in.
    let local_router = memory::routes()
        .layer(from_fn(|mut req: Request, next: Next| async move {
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            next.run(req).await
        }))
        .with_state(direct_app.clone());
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_base = format!("http://{}", local_listener.local_addr().unwrap());
    let local_task = tokio::spawn(async move { axum::serve(local_listener, local_router).await.unwrap() });

    // Direct HTTPS remote router.
    let direct_router = auth::remote_routes()
        .merge(memory::routes())
        .merge(settings::routes())
        .layer(from_fn_with_state((direct_app.clone(), None), admit))
        .layer(from_fn(per_request_channel(direct_origin.clone(), Arc::from(vec![direct_origin.clone()]), false)))
        .with_state(direct_app.clone());
    let direct_http = hyper_util::service::TowerToHyperService::new(direct_router.clone());
    let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_base = format!("http://{}", direct_listener.local_addr().unwrap());
    let direct_task = tokio::spawn(async move { axum::serve(direct_listener, direct_router).await.unwrap() });

    // Ingress remote router.
    let ingress_router = auth::remote_routes()
        .merge(memory::routes())
        .layer(from_fn_with_state((ingress_app.clone(), None), admit))
        .layer(from_fn(per_request_channel(ingress_origin.clone(), Arc::from(vec![ingress_origin.clone()]), true)))
        .with_state(ingress_app.clone());
    let ingress_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ingress_base = format!("http://{}", ingress_listener.local_addr().unwrap());
    let ingress_task = tokio::spawn(async move { axum::serve(ingress_listener, ingress_router).await.unwrap() });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let direct_browser = pair_browser(&client, &direct_app, &direct_base, direct_host, &direct_origin, false).await;
    let direct_server =
        pair_server_device(&client, &direct_app, &direct_base, direct_host, &direct_origin, false).await;
    let ingress_browser = pair_browser(&client, &ingress_app, &ingress_base, ingress_host, &ingress_origin, true).await;
    let ingress_server =
        pair_server_device(&client, &ingress_app, &ingress_base, ingress_host, &ingress_origin, true).await;

    // Exercise the HTTP middleware in process with fixture registry entries.
    {
        use hyper::service::Service;
        let request = axum::http::Request::builder()
            .uri("/api/memory/settings")
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_browser)
            .header("x-codenomad-server-request", "1")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(direct_http.call(request).await.unwrap().status(), Status::NOT_FOUND);
    }

    // 1. Local access works without a multiBackend opt-in.
    assert_eq!(client.get(format!("{local_base}/api/memory/settings")).send().await.unwrap().status(), Status::OK);
    assert_eq!(
        client
            .post(format!("{local_base}/api/memory"))
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::OK
    );

    // 2. Without a multiBackend opt-in, paired browsers get 404 on direct HTTPS and ingress.
    for (label, base, host, origin, cookie) in [
        ("direct-browser-off", &direct_base, direct_host, &direct_origin, &direct_browser),
        ("ingress-browser-off", &ingress_base, ingress_host, &ingress_origin, &ingress_browser),
    ] {
        for (method, path, body) in [
            (Method::GET, "/api/memory/settings", None),
            (Method::HEAD, "/api/memory/settings", None),
            (Method::PUT, "/api/memory/settings", Some(json!({"enabled": true}))),
            (Method::POST, "/api/memory", Some(json!({"operation": {"action": "list", "scope": "global"}}))),
            (Method::GET, "/api/memory/extra", None),
        ] {
            let mut req = client
                .request(method.clone(), format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, cookie);
            if let Some(body) = body {
                req = req.json(&body);
            }
            assert_eq!(req.send().await.unwrap().status(), Status::NOT_FOUND, "{label} {method} {path}");
        }
    }

    // 2b. Refusal ordering parity (TS gate.ts):
    //     - Ingress browser POST /api/memory without Origin returns 403 even when multiBackend is off.
    //     - Ingress unauthenticated server-header POST /api/memory without Origin returns 403 (not 404).
    //     - Direct HTTPS unauthenticated server-device on an unlisted memory method returns 401 (paired gets 404).
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_browser)
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );
    assert_eq!(
        client
            .delete(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::UNAUTHORIZED
    );
    assert_eq!(
        client
            .delete(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // 3. Server-device on direct HTTPS retains authenticated memory transport; ingress stays 404.
    let direct_server_request = |method, path: &str| {
        client
            .request(method, format!("{direct_base}{path}"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
    };
    for method in [Method::GET, Method::HEAD] {
        assert_eq!(direct_server_request(method, "/api/memory/settings").send().await.unwrap().status(), Status::OK);
    }
    let updated = direct_server_request(Method::PUT, "/api/memory/settings")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), Status::OK);
    assert_eq!(updated.json::<Value>().await.unwrap(), json!({"enabled": true}));

    let direct_browser_request = |method, path: &str| {
        client
            .request(method, format!("{direct_base}{path}"))
            .header(header::HOST, direct_host)
            .header(header::ORIGIN, &direct_origin)
            .header(header::COOKIE, &direct_browser)
    };
    // Keep the flag explicitly off while testing the other configuration surface.
    let direct_config = dir.0.join("config.yaml");
    let config = std::fs::read_to_string(&direct_config).unwrap();
    std::fs::write(&direct_config, format!("{config}\nui:\n  settings:\n    multiBackend: false\n")).unwrap();
    let server_owner = "/api/storage/config/server";
    let server_config = direct_server_request(Method::GET, server_owner).send().await.unwrap();
    assert_eq!(server_config.status(), Status::OK);
    assert_eq!(server_config.json::<Value>().await.unwrap()["memoryEnabled"], true);
    let updated =
        direct_server_request(Method::PATCH, server_owner).json(&json!({"memoryEnabled":false})).send().await.unwrap();
    assert_eq!(updated.status(), Status::OK);
    assert_eq!(updated.json::<Value>().await.unwrap()["memoryEnabled"], false);
    let host_only = direct_server_request(Method::PATCH, "/api/storage/config/ui")
        .json(&json!({"settings":{"multiBackend":true}}))
        .send()
        .await
        .unwrap();
    assert_eq!(host_only.status(), Status::FORBIDDEN);
    assert!(!crate::previews::backend::explicitly_enabled(&direct_app));
    for path in [server_owner, "/api/storage/config/server?authoritative=1"] {
        let response = direct_browser_request(Method::GET, path).send().await.unwrap();
        assert_eq!(response.status(), Status::OK);
        assert!(response.json::<Value>().await.unwrap().get("memoryEnabled").is_none());
    }
    for value in [Value::Null, json!(true), json!(false), json!("arbitrary")] {
        let updated = direct_browser_request(Method::PATCH, server_owner)
            .json(&json!({"memoryEnabled": value}))
            .send()
            .await
            .unwrap();
        assert_eq!(updated.status(), Status::FORBIDDEN);
    }
    for method in [Method::GET, Method::HEAD] {
        let denied = direct_browser_request(method, "/api/memory/settings").send().await.unwrap();
        assert_eq!(denied.status(), Status::NOT_FOUND);
    }
    assert_eq!(
        client
            .post(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::OK
    );
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // 4. Enable multiBackend on both hosts: paired browsers are admitted on direct and ingress,
    //    unlisted methods/bogus server headers stay 404, and ingress server-device stays 404.
    for config_root in [&dir.0, &ingress_dir.0] {
        std::fs::write(
            config_root.join("config.yaml"),
            "ui:\n  settings:\n    multiBackend: true\nserver:\n  memoryEnabled: true\n",
        )
        .unwrap();
    }
    let host_only = direct_browser_request(Method::PATCH, "/api/storage/config/ui")
        .json(&json!({"settings": {"multiBackend": null}}))
        .send()
        .await
        .unwrap();
    assert_eq!(host_only.status(), Status::FORBIDDEN);
    let server_config = direct_browser_request(Method::GET, server_owner).send().await.unwrap();
    assert_eq!(server_config.json::<Value>().await.unwrap()["memoryEnabled"], true);
    let config_patch = direct_browser_request(Method::PATCH, server_owner)
        .json(&json!({"memoryEnabled": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(config_patch.status(), Status::OK);
    assert_eq!(config_patch.json::<Value>().await.unwrap()["memoryEnabled"], false);
    let enabled = direct_browser_request(Method::PUT, "/api/memory/settings")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(enabled.status(), Status::OK);
    assert_eq!(enabled.json::<Value>().await.unwrap(), json!({"enabled": true}));
    let head = direct_browser_request(Method::HEAD, "/api/memory/settings").send().await.unwrap();
    assert_eq!(head.status(), Status::OK);
    for (label, base, host, origin, cookie) in [
        ("direct-browser-on", &direct_base, direct_host, &direct_origin, &direct_browser),
        ("ingress-browser-on", &ingress_base, ingress_host, &ingress_origin, &ingress_browser),
    ] {
        let get_settings = client
            .get(format!("{base}/api/memory/settings"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(get_settings.status(), Status::OK, "{label} GET /api/memory/settings");
        let list_op = client
            .post(format!("{base}/api/memory"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(list_op.status(), Status::OK, "{label} POST /api/memory");
        let bad_method = client
            .delete(format!("{base}/api/memory"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_method.status(), Status::NOT_FOUND, "{label} DELETE /api/memory");
        let bogus_server_header = client
            .get(format!("{base}/api/memory/settings"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .header("x-codenomad-server-request", "0")
            .send()
            .await
            .unwrap();
        assert_eq!(bogus_server_header.status(), Status::NOT_FOUND, "{label} bogus server header");
    }
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Unpaired ingress GET /api/memory/settings stays 404 (not 401) even when multiBackend is on.
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Paired ingress browser sending valid Origin + x-codenomad-server-request: 1 loses backend UI
    // admission and gets 404 (not 403), matching TS gate.ts:175-198.
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .header(header::COOKIE, &ingress_browser)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .header(header::COOKIE, &ingress_browser)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Paired ingress mutation with browser metadata (no Origin) + server header stays 403.
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );

    local_task.abort();
    direct_task.abort();
    ingress_task.abort();
}

#[tokio::test]
async fn paired_browser_and_server_device_admit_provider_accounts_and_connect_routes() {
    let dir = TempDir(crate::shared::test_dir("remote-provider-accounts"));
    let root = dir.0.join("project");
    let foreign = dir.0.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let root_encoded = percent_encoding::utf8_percent_encode(&root_str, percent_encoding::NON_ALPHANUMERIC).to_string();

    let native_state = Arc::new(NativeState {
        root: root.clone(),
        foreign,
        calls: Mutex::new(Vec::new()),
        global_form_scopes: Mutex::new(Vec::new()),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_task = tokio::spawn(async move {
        axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_state)).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for ingress in [false, true] {
        let mode = if ingress { "ingress" } else { "direct" };
        let host = if ingress { "remote.example.test" } else { "192.168.1.44:9898" };
        let origin = format!("https://{host}");
        let origins = vec![origin.clone()];
        let mode_dir = dir.0.join(mode);
        std::fs::create_dir_all(&mode_dir).unwrap();
        let devices = if ingress {
            devices::open_ingress_for_test(&mode_dir, origin.clone())
        } else {
            devices::open_for_test(&mode_dir, origin.clone(), origins.clone())
        };
        let app = build_app(&dir.0, opencode::Native::test_connection(native_addr), devices);
        let ws_id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        let router = auth::remote_routes()
            .merge(crate::provider_usage::routes())
            .route("/workspaces/{id}/instance/{*route}", any(opencode::proxy::relay))
            .layer(from_fn_with_state((app.clone(), None), admit))
            .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), ingress)))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let browser_cookie = pair_browser(&client, &app, &base, host, &origin, ingress).await;
        let server_cookie = pair_server_device(&client, &app, &base, host, &origin, ingress).await;

        let accounts_url = format!("{base}/api/workspaces/{ws_id}/provider-accounts/openai");
        let instance = format!("{base}/workspaces/{ws_id}/instance/api");

        for (label, is_server, cookie) in [("browser", false, &browser_cookie), ("server-device", true, &server_cookie)]
        {
            let send = |method: Method, url: String, body: Option<Value>| {
                let mut req = client.request(method, url).header(header::HOST, host).header(header::COOKIE, cookie);
                if is_server {
                    req = req.header("x-codenomad-server-request", "1");
                } else {
                    req = req.header(header::ORIGIN, &origin);
                }
                if let Some(body) = body {
                    req = req.json(&body);
                }
                req.send()
            };

            // GET & PUT provider-accounts
            let get_res = send(Method::GET, format!("{accounts_url}?directory={root_encoded}"), None).await.unwrap();
            assert_eq!(get_res.status(), Status::OK, "{mode} {label} GET provider-accounts");
            assert_eq!(get_res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

            let put_res =
                send(Method::PUT, accounts_url.clone(), Some(json!({"directory": root_str, "enabled": true})))
                    .await
                    .unwrap();
            assert_eq!(put_res.status(), Status::OK, "{mode} {label} PUT provider-accounts");
            assert_eq!(put_res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
            let put_json: Value = put_res.json().await.unwrap();
            assert_eq!(put_json["enabled"], true);
            assert!(!put_json.to_string().contains("secret-remote"));

            // Integration connect & credential proxy mutations
            for (method, url, body) in [
                (Method::POST, format!("{instance}/integration/openai/connect/key"), Some(json!({"key": "sk-remote"}))),
                (
                    Method::POST,
                    format!("{instance}/integration/openai/connect/oauth"),
                    Some(json!({"methodID": "chatgpt-browser"})),
                ),
                (
                    Method::POST,
                    format!("{instance}/integration/openai/connect/command"),
                    Some(json!({"methodID": "cli"})),
                ),
                (
                    Method::POST,
                    format!("{instance}/integration/azure/connect/external"),
                    Some(json!({"methodID": "azure-cli"})),
                ),
                (
                    Method::POST,
                    format!("{instance}/integration/openai/connect/oauth/att_remote/complete"),
                    Some(json!({"code": "123"})),
                ),
                (Method::DELETE, format!("{instance}/integration/openai/connect/oauth/att_remote"), None),
                (Method::DELETE, format!("{instance}/integration/openai/connect/command/att_remote"), None),
                (Method::POST, format!("{instance}/credential/cre_1/activate"), None),
                (Method::PATCH, format!("{instance}/credential/cre_1"), Some(json!({"label": "Remote"}))),
                (Method::DELETE, format!("{instance}/credential/cre_1"), None),
            ] {
                let res = send(method.clone(), url.clone(), body).await.unwrap();
                assert!(res.status().is_success(), "{mode} {label} {method} {url} -> {}", res.status());
                assert_eq!(res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
            }

            // Disallowed native credential export stays 403 with no-store
            let export = send(Method::GET, format!("{instance}/credential"), None).await.unwrap();
            assert_eq!(export.status(), Status::FORBIDDEN, "{mode} {label} GET /api/credential");
            assert_eq!(export.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
        }

        // Unpaired PUT provider-accounts is rejected with 401 and Cache-Control: no-store.
        let unpaired = client
            .put(&accounts_url)
            .header(header::HOST, host)
            .header(header::ORIGIN, &origin)
            .json(&json!({"directory": root_str, "enabled": true}))
            .send()
            .await
            .unwrap();
        assert_eq!(unpaired.status(), Status::UNAUTHORIZED, "{mode} unpaired PUT");
        assert_eq!(unpaired.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

        // Cross-origin paired browser mutation is rejected with 403 and Cache-Control: no-store.
        let cross_origin = client
            .post(format!("{instance}/credential/cre_1/activate"))
            .header(header::HOST, host)
            .header(header::ORIGIN, "https://evil.example")
            .header(header::COOKIE, &browser_cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(cross_origin.status(), Status::FORBIDDEN, "{mode} cross-origin activate");
        assert_eq!(cross_origin.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

        server_task.abort();
    }

    // Local auth middleware also returns Cache-Control: no-store on unauthenticated account refusals.
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_addr = local_listener.local_addr().unwrap();
    let local_auth = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
        password: Some("secret-pass".into()),
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let local_app = Arc::new(App::new(
        local_auth,
        local_addr.port(),
        dir.0.clone(),
        dir.0.clone(),
        false,
        settings::Settings::new(settings::document::Location::resolve(dir.0.join("local.yaml").to_str().unwrap())),
        Value::Null,
        opencode::Native::test_connection(native_addr),
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let local_ws = Uuid::new_v4();
    let local_router = crate::provider_usage::routes()
        .route("/workspaces/{id}/instance/{*route}", any(opencode::proxy::relay))
        .layer(from_fn_with_state(local_app.clone(), auth::admit))
        .with_state(local_app);
    let local_base = format!("http://{local_addr}");
    let local_task = tokio::spawn(async move { axum::serve(local_listener, local_router).await.unwrap() });
    for (method, url) in [
        (Method::PUT, format!("{local_base}/api/workspaces/{local_ws}/provider-accounts/openai")),
        (Method::POST, format!("{local_base}/workspaces/{local_ws}/instance/api/credential/cre_1/activate")),
    ] {
        let res = client.request(method.clone(), &url).send().await.unwrap();
        assert_eq!(res.status(), Status::UNAUTHORIZED, "local unauth {method} {url}");
        assert_eq!(res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    }
    local_task.abort();
    native_task.abort();
}

#[tokio::test]
async fn paired_browser_reaches_mounted_non_host_routes_while_host_only_and_server_catalog_stay_closed() {
    let dir = TempDir(crate::shared::test_dir("remote-browser-routes"));
    let root = dir.0.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let root_encoded = percent_encoding::utf8_percent_encode(&root_str, percent_encoding::NON_ALPHANUMERIC).to_string();

    let native_state = Arc::new(NativeState {
        root: root.clone(),
        foreign: root.clone(),
        calls: Mutex::new(Vec::new()),
        global_form_scopes: Mutex::new(Vec::new()),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_task = tokio::spawn(async move {
        axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_state)).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for ingress in [false, true] {
        let mode = if ingress { "ingress" } else { "direct" };
        let host = if ingress { "remote.example.test" } else { "192.168.1.55:9898" };
        let origin = format!("https://{host}");
        let origins = vec![origin.clone()];
        let mode_dir = dir.0.join(mode);
        std::fs::create_dir_all(&mode_dir).unwrap();
        let devices = if ingress {
            devices::open_ingress_for_test(&mode_dir, origin.clone())
        } else {
            devices::open_for_test(&mode_dir, origin.clone(), origins.clone())
        };
        let app = build_app(&dir.0, opencode::Native::test_connection(native_addr), devices);
        let ws_id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        // Mount real 200 handlers for host-only paths not already registered by auth/opencode
        // routers so the assertions below prove `auth::remote::admit` rejects them with 404.
        let host_only_probe = axum::Router::new()
            .route("/api/remote-control/start", axum::routing::post(|| async { Status::OK }))
            .route("/api/remote-control", axum::routing::delete(|| async { Status::OK }))
            .route("/api/remote-servers/ssh-hosts", axum::routing::get(|| async { Status::OK }))
            .route("/sidecars/sc_1", axum::routing::get(|| async { Status::OK }))
            .route("/api/push/register", axum::routing::post(|| async { Status::OK }));
        let router = auth::routes()
            .merge(auth::remote_routes())
            .merge(crate::sessions::routes(CancellationToken::new()))
            .merge(crate::git::routes())
            .merge(crate::missions::routes())
            .merge(crate::opencode::routes())
            .merge(crate::files::routes())
            .merge(crate::extensions::routes())
            .merge(host_only_probe)
            .layer(from_fn_with_state((app.clone(), None), admit))
            .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), ingress)))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let browser_cookie = pair_browser(&client, &app, &base, host, &origin, ingress).await;
        let server_cookie = pair_server_device(&client, &app, &base, host, &origin, ingress).await;

        let browser_req = |method: Method, path: String, body: Option<Value>| {
            let mut req = client
                .request(method, format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::ORIGIN, &origin)
                .header(header::COOKIE, &browser_cookie);
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };
        let server_req = |method: Method, path: String, body: Option<Value>, with_header: bool| {
            let mut req = client
                .request(method, format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::COOKIE, &server_cookie);
            if with_header {
                req = req.header("x-codenomad-server-request", "1");
            } else {
                req = req.header(header::ORIGIN, &origin);
            }
            if let Some(body) = body {
                req = req.json(&body);
            }
            req.send()
        };

        // 1. Paired browser reaches session favorites (browser-only, not in server-device CATALOG).
        let fav_list =
            browser_req(Method::GET, format!("/api/workspaces/{ws_id}/session-favorites"), None).await.unwrap();
        assert_eq!(fav_list.status(), Status::OK, "{mode} browser GET session-favorites");
        let fav_put = browser_req(
            Method::PUT,
            format!("/api/workspaces/{ws_id}/session-favorites/ses_owned"),
            Some(json!({"favorite": true})),
        )
        .await
        .unwrap();
        assert_eq!(fav_put.status(), Status::OK, "{mode} browser PUT session-favorites");

        // Server device stays 404 on browser-only session favorites (with or without server header).
        for with_header in [true, false] {
            let srv_fav_get =
                server_req(Method::GET, format!("/api/workspaces/{ws_id}/session-favorites"), None, with_header)
                    .await
                    .unwrap();
            assert_eq!(
                srv_fav_get.status(),
                Status::NOT_FOUND,
                "{mode} server GET session-favorites header={with_header}"
            );
            let srv_fav_put = server_req(
                Method::PUT,
                format!("/api/workspaces/{ws_id}/session-favorites/ses_owned"),
                Some(json!({"favorite": true})),
                with_header,
            )
            .await
            .unwrap();
            assert_eq!(
                srv_fav_put.status(),
                Status::NOT_FOUND,
                "{mode} server PUT session-favorites header={with_header}"
            );
        }

        // 2. Both paired browser and paired server device pass the remote gate on mounted CATALOG routes
        //    (automations, PATCH mission, login-start, git-branches, repository-source, filesystem folders).
        for (label, is_server) in [("browser", false), ("server", true)] {
            let send = |method: Method, path: String, body: Option<Value>| {
                if is_server { server_req(method, path, body, true) } else { browser_req(method, path, body) }
            };

            let login_read = send(Method::GET, "/api/opencode/login-start".into(), None).await.unwrap();
            assert_eq!(login_read.status(), Status::OK, "{mode} {label} GET /api/opencode/login-start");

            // Invalid payload reaches login_start::set (400), proving the remote gate admitted POST.
            let login_post =
                send(Method::POST, "/api/opencode/login-start".into(), Some(json!({"bad": true}))).await.unwrap();
            assert_eq!(login_post.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/opencode/login-start");

            // Invalid payload reaches missions::run::update (400), proving the remote gate admitted PATCH.
            let mission_patch =
                send(Method::PATCH, format!("/api/workspaces/{ws_id}/missions/msn_abc123"), Some(json!({})))
                    .await
                    .unwrap();
            assert_eq!(mission_patch.status(), Status::BAD_REQUEST, "{mode} {label} PATCH mission");

            // Automations routes reach the handler (not gate-404; fake_native returns 404/empty for upstream
            // /api/automation, which automations::list maps to 200 {"automations":[]} or 400 on invalid id).
            let auto_list = send(Method::GET, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations"), None)
                .await
                .unwrap();
            assert_eq!(auto_list.status(), Status::OK, "{mode} {label} GET automations");

            for (method, path) in [
                (Method::POST, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad/pause")),
                (Method::POST, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad/resume")),
                (Method::DELETE, format!("/api/workspaces/{ws_id}/sessions/ses_owned/automations/bad")),
            ] {
                let res = send(method.clone(), path.clone(), None).await.unwrap();
                assert_eq!(res.status(), Status::BAD_REQUEST, "{mode} {label} {method} {path}");
            }

            // Missing query reaches git handlers (400) rather than gate 404.
            let branches =
                send(Method::GET, format!("/api/workspaces/{ws_id}/git-branches?directory={root_encoded}"), None)
                    .await
                    .unwrap();
            assert_ne!(branches.status(), Status::NOT_FOUND, "{mode} {label} GET git-branches");

            let repo_source =
                send(Method::GET, format!("/api/workspaces/{ws_id}/repository-source?directory={root_encoded}"), None)
                    .await
                    .unwrap();
            assert_ne!(repo_source.status(), Status::NOT_FOUND, "{mode} {label} GET repository-source");

            // Invalid folder name reaches browse::create_folder (400), proving gate admitted POST.
            let mkdir_res =
                send(Method::POST, "/api/filesystem/folders".into(), Some(json!({ "name": "" }))).await.unwrap();
            assert_eq!(mkdir_res.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/filesystem/folders");

            // Panel scripts reach extensions::scripts handlers for both paired browser and paired server device.
            let scripts_list = send(Method::GET, "/api/panel-scripts".into(), None).await.unwrap();
            assert_eq!(scripts_list.status(), Status::OK, "{mode} {label} GET /api/panel-scripts");
            let scripts_inspect =
                send(Method::POST, "/api/panel-scripts/inspect".into(), Some(json!({}))).await.unwrap();
            assert_eq!(scripts_inspect.status(), Status::BAD_REQUEST, "{mode} {label} POST /api/panel-scripts/inspect");
        }

        // 3. Strictly host-only routes remain 404 for both paired browser and paired server device.
        for (method, path) in [
            (Method::POST, "/api/remote-control/start"),
            (Method::DELETE, "/api/remote-control"),
            (Method::POST, "/api/auth/token"),
            (Method::POST, "/api/auth/password"),
            (Method::POST, "/api/auth/login"),
            (Method::GET, "/login"),
            (Method::GET, "/auth/token"),
            (Method::GET, "/sidecars/sc_1"),
            (Method::POST, "/api/push/register"),
        ] {
            let b_res = browser_req(method.clone(), path.into(), None).await.unwrap();
            assert_eq!(b_res.status(), Status::NOT_FOUND, "{mode} browser host-only {method} {path}");
            let s_res = server_req(method.clone(), path.into(), None, true).await.unwrap();
            assert_eq!(s_res.status(), Status::NOT_FOUND, "{mode} server host-only {method} {path}");
        }
        // ServerAdmin routes stay 404 for paired browsers and for server devices without the server header.
        for (method, path) in [
            (Method::GET, "/api/opencode/logs"),
            (Method::GET, "/api/remote-control/devices"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
            (Method::POST, "/api/server/restart"),
        ] {
            let b_res = browser_req(method.clone(), path.into(), None).await.unwrap();
            assert_eq!(b_res.status(), Status::NOT_FOUND, "{mode} browser server-admin {method} {path}");
            let s_no_hdr = server_req(method.clone(), path.into(), None, false).await.unwrap();
            assert_eq!(s_no_hdr.status(), Status::NOT_FOUND, "{mode} server no-hdr server-admin {method} {path}");
        }
        // Authenticated server device reaches ServerAdmin device inventory.
        let s_devices = server_req(Method::GET, "/api/remote-control/devices".into(), None, true).await.unwrap();
        assert_eq!(s_devices.status(), Status::OK, "{mode} server admin GET /api/remote-control/devices");
        let aliases = "/api/remote-servers/ssh-hosts";
        assert_eq!(
            browser_req(Method::GET, aliases.into(), None).await.unwrap().status(),
            Status::OK,
            "{mode} paired browser may use the saved server catalog"
        );
        for with_header in [true, false] {
            assert_eq!(
                server_req(Method::GET, aliases.into(), None, with_header).await.unwrap().status(),
                Status::NOT_FOUND,
                "{mode} explicit server devices cannot use the saved server catalog"
            );
        }

        server_task.abort();
    }
    native_task.abort();
}
#[tokio::test]
async fn a_paired_server_holds_a_browser_session_through_its_relayed_window() {
    let dir = TempDir(crate::shared::test_dir("remote-browser-hold"));
    let native = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = "192.168.1.40:9898";
    let origin = format!("https://{host}");
    let origins = vec![origin.clone()];
    let devices = devices::open_for_test(&dir.0, origin.clone(), origins.clone());
    let app = build_app(&dir.0, opencode::Native::test_connection(native.local_addr().unwrap()), devices);
    let router = auth::remote_routes()
        .merge(crate::native_browser::routes())
        .layer(from_fn_with_state((app.clone(), None), admit))
        .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), false)))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let browser = pair_browser(&client, &app, &base, host, &origin, false).await;
    let server = pair_server_device(&client, &app, &base, host, &origin, false).await;

    let target = json!({"workspaceId":"workspace","sessionId":"session"});
    let hold = format!("{base}{}{}", crate::native_browser::PREFIX, Uuid::new_v4());
    let unpaired = client.put(&hold).header(header::HOST, host).header(header::ORIGIN, &origin).json(&target);
    assert_eq!(unpaired.send().await.unwrap().status(), Status::UNAUTHORIZED);
    for (label, cookie, is_server) in [("browser", &browser, false), ("server-device", &server, true)] {
        let request = |method: Method, url: &str| {
            let req = client.request(method, url).header(header::HOST, host).header(header::COOKIE, cookie);
            if is_server { req.header("x-codenomad-server-request", "1") } else { req.header(header::ORIGIN, &origin) }
        };
        // This host's own window is a local view's: a relayed one brings its channel.
        let borrowed = request(Method::PUT, &hold).json(&target).send().await.unwrap();
        assert_eq!(borrowed.status(), Status::FORBIDDEN, "{label} hold without a channel");
        let held = request(Method::PUT, &hold).header("x-codenomad-preview-channel", "1").json(&target);
        let held = held.send().await.unwrap().status();
        if !is_server {
            assert_eq!(held, Status::FORBIDDEN, "a paired browser has no window to serve a hold");
            continue;
        }
        assert_eq!(held, Status::NO_CONTENT, "{label} hold");
        let stray = json!({"id": Uuid::new_v4(), "reply": {"type":"ok","value":null}});
        let answered = request(Method::POST, &format!("{hold}/channel")).json(&stray).send().await.unwrap();
        assert_eq!(answered.status(), Status::NOT_FOUND, "{label} answer without a request");
        assert!(answered.bytes().await.unwrap().is_empty(), "{label} reached its held window");
        let released = request(Method::DELETE, &hold).send().await.unwrap();
        assert_eq!(released.status(), Status::NO_CONTENT, "{label} release");
    }
    server_task.abort();
}
