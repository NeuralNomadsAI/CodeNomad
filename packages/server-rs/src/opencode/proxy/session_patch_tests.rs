//! Parity tests for `PATCH` (`title`, `archived`) and `DELETE` on
//! `/workspaces/:id/instance/api/session/:session`.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    App, Shared, Workspace,
    auth::{Principal, devices},
    opencode::{Native, proxy},
};

struct FakeNative {
    root: PathBuf,
    foreign: PathBuf,
    mutations: Mutex<Vec<(Method, String, Value)>>,
}

async fn git_fixture(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_native(State(f): State<Arc<FakeNative>>, request: Request) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let body = axum::body::to_bytes(request.into_body(), 64 * 1024).await.unwrap();
    let ok = |v: Value| Json(v).into_response();

    match (method.clone(), path.as_str()) {
        (Method::GET, "/api/location") => ok(json!({
            "directory": f.root,
            "project": {"id": "project_sp", "directory": f.root, "canonical": f.root}
        })),
        (Method::GET, "/api/worktree") => ok(json!([{"directory": f.root}])),
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::POST, "/api/rpc/codenomad.missions/scheduleCarrierRead") => ok(json!({"output": {"owned": false}})),
        (Method::GET, p) if p.starts_with("/api/session/") => {
            let id = p.trim_start_matches("/api/session/");
            let dir = match id {
                "ses_sp_owned" => &f.root,
                "ses_sp_foreign" => &f.foreign,
                _ => {
                    return (Status::NOT_FOUND, Json(json!({"_tag": "SessionNotFoundError", "sessionID": id})))
                        .into_response();
                }
            };
            ok(json!({
                "data": {
                    "id": id,
                    "projectID": "project_sp",
                    "location": {"directory": dir},
                    "title": id,
                    "time": {"created": 1}
                }
            }))
        }
        (Method::PATCH | Method::DELETE, p) if p.starts_with("/api/session/") => {
            let parsed =
                if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap_or(Value::Null) };
            f.mutations.lock().unwrap().push((method, path, parsed));
            Status::NO_CONTENT.into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct Harness {
    dir: PathBuf,
    native: Arc<FakeNative>,
    app: Shared,
    ws_id: Uuid,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.http.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    async fn new(label: &str) -> Self {
        let dir = crate::shared::test_dir(label);
        let root = dir.join("project");
        let foreign = dir.join("foreign");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&foreign).unwrap();
        git_fixture(&root, &["init", "--quiet"]).await;
        git_fixture(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        )
        .await;
        let root = dunce::canonicalize(&root).unwrap();
        let foreign = dunce::canonicalize(&foreign).unwrap();

        let native = Arc::new(FakeNative { root: root.clone(), foreign, mutations: Mutex::new(Vec::new()) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_conn = Native::test_connection(listener.local_addr().unwrap());
        let state = native.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(state)).await.unwrap()
        });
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
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let devices =
            devices::open_for_test(&dir, "https://10.0.0.5:9898".into(), vec!["https://10.0.0.5:9898".into()]);
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native_conn,
            PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
            None,
        ));
        let ws_id = Uuid::new_v4();
        let ws = Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws);
        Self { dir, native, app, ws_id, http }
    }

    fn req(&self, method: Method, session: &str, body: Option<Value>) -> Request {
        let uri = format!("/workspaces/{}/instance/api/session/{session}", self.ws_id);
        let mut builder = Request::builder().method(method).uri(uri);
        let payload = if let Some(val) = body {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&val).unwrap())
        } else {
            Body::empty()
        };
        let mut req = builder.body(payload).unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        req
    }
}

#[tokio::test]
async fn session_patch_accepts_title_and_archived_and_rejects_invalid_or_unknown_fields() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-patch").await;

    // 1. Rename (`title`) succeeds and forwards cleanly.
    let res = proxy::relay(
        State(h.app.clone()),
        h.req(Method::PATCH, "ses_sp_owned", Some(json!({"title": "Renamed Session"}))),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::NO_CONTENT);

    // 2. Archive and restore (`archived: true/false`) succeed and forward cleanly.
    for archived in [true, false] {
        let res = proxy::relay(
            State(h.app.clone()),
            h.req(Method::PATCH, "ses_sp_owned", Some(json!({"archived": archived}))),
        )
        .await
        .unwrap();
        assert_eq!(res.status(), Status::NO_CONTENT);
    }

    // 3. Delete forwards cleanly.
    let res = proxy::relay(State(h.app.clone()), h.req(Method::DELETE, "ses_sp_owned", None)).await.unwrap();
    assert_eq!(res.status(), Status::NO_CONTENT);

    // 4. Invalid title / archived / empty object return 400 before dispatch.
    for bad in [json!({}), json!({"title": "   "}), json!({"title": 123}), json!({"archived": "yes"})] {
        let err =
            proxy::relay(State(h.app.clone()), h.req(Method::PATCH, "ses_sp_owned", Some(bad))).await.unwrap_err();
        assert_eq!(err.0, Status::BAD_REQUEST);
    }

    // 5. Unknown field returns 501 Not Implemented.
    let res =
        proxy::relay(State(h.app.clone()), h.req(Method::PATCH, "ses_sp_owned", Some(json!({"unknownField": true}))))
            .await
            .unwrap();
    assert_eq!(res.status(), Status::NOT_IMPLEMENTED);

    // 6. Foreign session is rejected before dispatch.
    let err =
        proxy::relay(State(h.app.clone()), h.req(Method::PATCH, "ses_sp_foreign", Some(json!({"title": "Nope"}))))
            .await
            .unwrap_err();
    assert_eq!(err.0, Status::FORBIDDEN);

    let recorded = h.native.mutations.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            (Method::PATCH, "/api/session/ses_sp_owned".into(), json!({"title": "Renamed Session"})),
            (Method::PATCH, "/api/session/ses_sp_owned".into(), json!({"archived": true})),
            (Method::PATCH, "/api/session/ses_sp_owned".into(), json!({"archived": false})),
            (Method::DELETE, "/api/session/ses_sp_owned".into(), Value::Null),
        ]
    );
}
