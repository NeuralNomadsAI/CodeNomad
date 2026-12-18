mod discard;
mod lifecycle;
mod registry;

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::routes;
use crate::{
    App, Shared, auth,
    events::{Next, Sub},
    files, meta,
    opencode::Native,
    settings, workspaces,
};

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct NativeMock {
    on_location: Option<Box<dyn FnOnce() + Send>>,
    sessions: Vec<Value>,
    /// Extra sessions returned only by `parentID=` queries, simulating a descendant whose
    /// `time_updated` shifted across global pagination boundaries.
    parent_only_sessions: Vec<Value>,
    active: serde_json::Map<String, Value>,
    malformed_active: bool,
    removed: Vec<String>,
    repeat_cursor: bool,
    malformed_cursor: bool,
    session_list_queries: Vec<String>,
    /// Optional hook executed when `/api/session/active` is queried, used to simulate a file
    /// arriving between `onlyIfEmpty`'s initial empty check and the atomic `rmdir`.
    on_active: Option<Box<dyn Fn() + Send + Sync>>,
    /// Optional one-shot async pause on `DELETE /api/session/{id}`, used to drop the discard
    /// caller mid-flight and prove the detached discard finishes atomically.
    on_delete: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

async fn fake_native(State(mock): State<Arc<Mutex<NativeMock>>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();

    if method == Method::GET && path == "/api/location" {
        if let Some(hook) = mock.lock().unwrap().on_location.take() {
            hook();
        }
        let dir = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}"))
            .ok()
            .and_then(|u| u.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned()))
            .unwrap_or_default();
        return Json(json!({ "data": { "directory": dir } })).into_response();
    }
    if method == Method::GET && path == "/api/session" {
        let parsed = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}")).ok();
        let filter_dir =
            parsed.as_ref().and_then(|u| u.query_pairs().find(|(k, _)| k == "directory").map(|(_, v)| v.into_owned()));
        let filter_parent =
            parsed.as_ref().and_then(|u| u.query_pairs().find(|(k, _)| k == "parentID").map(|(_, v)| v.into_owned()));
        let (mut data, parent_only, repeat, malformed) = {
            let mut guard = mock.lock().unwrap();
            guard.session_list_queries.push(query.clone());
            (guard.sessions.clone(), guard.parent_only_sessions.clone(), guard.repeat_cursor, guard.malformed_cursor)
        };
        if let Some(parent) = filter_parent {
            data.extend(parent_only);
            data.retain(|row| row["parentID"].as_str() == Some(parent.as_str()));
        } else if let Some(exact) = filter_dir {
            // Mirror OpenCode's exact-equality directory filter so tests catch missing subfolder queries.
            data.retain(|row| row["location"]["directory"].as_str() == Some(exact.as_str()));
        }
        if malformed {
            return Json(json!({ "data": data, "cursor": { "next": "" } })).into_response();
        }
        let cursor = if repeat { json!({ "next": "stuck-cursor" }) } else { json!({}) };
        return Json(json!({ "data": data, "cursor": cursor })).into_response();
    }
    if method == Method::GET && path == "/api/session/active" {
        let (active, malformed) = {
            let guard = mock.lock().unwrap();
            if let Some(hook) = guard.on_active.as_ref() {
                hook();
            }
            (guard.active.clone(), guard.malformed_active)
        };
        if malformed {
            return Json(json!({ "data": null })).into_response();
        }
        return Json(json!({ "data": active })).into_response();
    }
    if method == Method::GET
        && let Some(sid) = path.strip_prefix("/api/session/")
    {
        let found = {
            let guard = mock.lock().unwrap();
            guard
                .sessions
                .iter()
                .chain(guard.parent_only_sessions.iter())
                .find(|s| s["id"].as_str() == Some(sid))
                .cloned()
        };
        return match found {
            Some(row) => Json(json!({ "data": row })).into_response(),
            None => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError" }))).into_response(),
        };
    }
    if method == Method::DELETE
        && let Some(sid) = path.strip_prefix("/api/session/")
    {
        let pause = {
            let mut guard = mock.lock().unwrap();
            guard.removed.push(sid.to_owned());
            guard.on_delete.take()
        };
        if let Some((reached, release)) = pause {
            reached.notify_one();
            release.notified().await;
        }
        if sid == "ses_already_gone" {
            return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": sid })))
                .into_response();
        }
        if sid == "ses_unconfirmed" {
            return Status::NOT_FOUND.into_response();
        }
        return Status::NO_CONTENT.into_response();
    }
    (Status::NOT_FOUND, Json(json!({ "error": format!("unhandled {method} {path}") }))).into_response()
}

struct Harness {
    root: PathBuf,
    app: Shared,
    mock: Arc<Mutex<NativeMock>>,
    base: String,
    client: reqwest::Client,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
    _dir: TempDir,
}

impl Harness {
    async fn new(unrestricted: bool) -> Self {
        let dir = TempDir::new("cn-temp-ws");
        let root = dir.0.join("workspace-root");
        let config_dir = dir.0.join("config");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&config_dir).unwrap();

        let mock = Arc::new(Mutex::new(NativeMock::default()));
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(native_listener.local_addr().unwrap());
        let mock_clone = mock.clone();
        let native_task = tokio::spawn(async move {
            axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(mock_clone))
                .await
                .unwrap();
        });

        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let auth = auth::Auth::new(auth::Settings {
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
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let settings = settings::Settings::new(settings::document::Location::resolve(
            config_dir.join("config.yaml").to_str().unwrap(),
        ));
        let meta_doc = meta::document(Some(Uuid::new_v4()), server_addr.port(), &root, None, json!({}), false).unwrap();
        let app = Arc::new(App::new(
            auth,
            server_addr.port(),
            dir.0.clone(),
            root.clone(),
            unrestricted,
            settings,
            meta_doc,
            native,
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ));
        let router = Router::new()
            .merge(meta::routes())
            .merge(routes())
            .merge(workspaces::routes())
            .layer(axum::middleware::from_fn_with_state(app.clone(), auth::admit))
            .with_state(app.clone());
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });
        Self {
            _dir: dir,
            root,
            app,
            mock,
            base: format!("http://{server_addr}"),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            native_task,
            server_task,
        }
    }

    fn drain_events(&self, sub: &Sub) -> Vec<Value> {
        let mut out = Vec::new();
        while let Next::Frame(frame) = self.app.events.pop(sub) {
            if let Ok(v) = serde_json::from_str::<Value>(&frame) {
                out.push(v);
            }
        }
        out
    }

    async fn open_workspace(&self, folder: &str, request_id: Option<&str>) -> Value {
        let mut body = json!({ "path": folder });
        if let Some(req_id) = request_id {
            body["requestId"] = json!(req_id);
        }
        let resp = self.client.post(format!("{}/api/workspaces", self.base)).json(&body).send().await.unwrap();
        assert_eq!(resp.status(), Status::CREATED);
        resp.json().await.unwrap()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server_task.abort();
        self.native_task.abort();
    }
}
