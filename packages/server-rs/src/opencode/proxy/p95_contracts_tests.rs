//! Integration tests for P95-1 workspace proxy contracts:
//! - Agents catalog (`GET /api/agent`, `GET /api/agent/:id`) & session switch (`POST /api/session/:id/agent`)
//! - `/btw` side generation (`POST /api/session/:id/generate`)
//! - Background shells (`GET /api/shell`, `GET /api/shell/:id/output`, `DELETE /api/shell/:id`)
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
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
    auth::Principal,
    opencode::{Native, proxy},
    worktrees::fence,
};

mod background_shells;
#[path = "regression_proxy.rs"]
mod regression_proxy;
mod session_contracts;

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    query: Option<String>,
    body: Vec<u8>,
}

struct FakeNative {
    root: PathBuf,
    root_sub: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    calls: Mutex<Vec<Recorded>>,
    session_lookups: Mutex<Vec<String>>,
    extra_owned_shells: AtomicUsize,
    session_delay_ms: AtomicU64,
    env_mutations: Mutex<usize>,
    fail_jobs: AtomicBool,
}

async fn git_fixture(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_native(State(f): State<Arc<FakeNative>>, request: Request) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let body = axum::body::to_bytes(request.into_body(), 256 * 1024).await.unwrap().to_vec();
    let ok = |v: Value| Json(v).into_response();

    match (method.clone(), path.as_str()) {
        (Method::GET, "/api/location") => ok(json!({
            "directory": f.root,
            "project": {"id": "project_p95", "directory": f.root, "canonical": f.root}
        })),
        (Method::GET, "/api/worktree") => ok(json!([
            {"directory": f.root},
            {"directory": f.linked}
        ])),
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::PUT, p) if p.starts_with("/api/session/") && p.ends_with("/environment") => {
            *f.env_mutations.lock().unwrap() += 1;
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, p) if p.starts_with("/api/session/") => {
            let id = p.trim_start_matches("/api/session/");
            f.session_lookups.lock().unwrap().push(id.to_owned());
            let delay_ms = f.session_delay_ms.load(Ordering::SeqCst);
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let session = |dir: &Path, title: &str| {
                ok(json!({
                    "data": {
                        "id": id,
                        "projectID": "project_p95",
                        "location": {"directory": dir},
                        "title": title,
                        "time": {"created": 1}
                    }
                }))
            };
            match id {
                "ses_p95_owned" => session(&f.root, id),
                "ses_p95_sub" => session(&f.root_sub, id),
                "ses_p95_carrier" => session(&f.root, "Mission schedule carrier"),
                "ses_p95_linked" => session(&f.linked, id),
                "ses_p95_foreign" => session(&f.foreign, id),
                "ses_p95_foreign_ws" => ok(json!({
                    "data": {
                        "id": id,
                        "projectID": "project_p95",
                        "location": {"directory": f.root, "workspaceID": "ws_remote"},
                        "title": id,
                        "time": {"created": 1}
                    }
                })),
                "ses_p95_no_dir" => ok(json!({
                    "data": {
                        "id": id,
                        "projectID": "project_p95",
                        "title": id,
                        "time": {"created": 1}
                    }
                })),
                _ => (
                    Status::NOT_FOUND,
                    Json(json!({"_tag": "SessionNotFoundError", "sessionID": id, "message": "Session not found"})),
                )
                    .into_response(),
            }
        }
        (Method::GET, "/api/agent") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            ok(json!({
                "data": [
                    {
                        "id": "build",
                        "name": "Build",
                        "description": "Primary build agent",
                        "mode": "primary",
                        "hidden": false,
                        "model": {"providerID": "openai", "id": "gpt-5"}
                    },
                    {
                        "id": "explore",
                        "name": "Explore",
                        "description": "Subagent",
                        "mode": "subagent",
                        "hidden": false
                    }
                ]
            }))
        }
        (Method::GET, "/api/agent/plan") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            ok(json!({
                "data": {
                    "id": "plan",
                    "name": "Plan",
                    "description": "Planning agent",
                    "mode": "primary",
                    "hidden": false
                }
            }))
        }
        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/agent") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            Status::NO_CONTENT.into_response()
        }
        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/generate") => {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path: path.clone(), query, body });
            ok(json!({
                "text": format!("Answer for: {}", parsed["prompt"].as_str().unwrap_or("")),
                "url": path
            }))
        }
        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/compact") => {
            let sid = p.trim_start_matches("/api/session/").trim_end_matches("/compact").to_owned();
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            ok(json!({ "data": { "id": "msg_compact", "sessionID": sid } }))
        }
        (Method::POST, p) if p.starts_with("/api/experimental/session/") && p.ends_with("/wait") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, "/api/experimental/job") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            if f.fail_jobs.load(Ordering::SeqCst) {
                return Status::NOT_FOUND.into_response();
            }
            let mut jobs = vec![
                json!({"kind": "shell", "shellID": "sh_owned", "sessionID": "ses_p95_owned"}),
                json!({"kind": "shell", "shellID": "sh_session_tmp"}),
                json!({"kind": "shell", "shellID": "sh_foreign_session_in_root"}),
                json!({"kind": "shell", "shellID": "sh_foreign_ws_session", "sessionID": "ses_p95_foreign_ws"}),
                json!({"kind": "shell", "shellID": "sh_foreign"}),
            ];
            let extra = f.extra_owned_shells.load(Ordering::SeqCst);
            for idx in 0..extra {
                jobs.push(json!({
                    "kind": "shell",
                    "shellID": format!("sh_extra_{idx}"),
                    "sessionID": "ses_p95_owned"
                }));
            }
            if extra > 0 {
                jobs.push(
                    json!({"kind": "shell", "shellID": "sh_foreign_session_dup", "sessionID": "ses_p95_foreign"}),
                );
                jobs.push(json!({"kind": "shell", "shellID": "sh_no_dir_a", "sessionID": "ses_p95_no_dir"}));
                jobs.push(json!({"kind": "shell", "shellID": "sh_no_dir_b", "sessionID": "ses_p95_no_dir"}));
            }
            ok(json!({ "data": jobs }))
        }
        (Method::GET, "/api/shell") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            let mut shells = vec![
                json!({
                    "id": "sh_owned",
                    "command": "npm run dev",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_owned.log",
                    "status": "running",
                    "pid": 101,
                    "metadata": {},
                    "time": {"started": 10}
                }),
                json!({
                    "id": "sh_linked",
                    "command": "cargo watch",
                    "cwd": f.linked,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_linked.log",
                    "status": "exited",
                    "exit": 0,
                    "metadata": {},
                    "time": {"started": 11, "completed": 20}
                }),
                json!({
                    "id": "sh_session_tmp",
                    "command": "cmake --build",
                    "cwd": f.foreign,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_session_tmp.log",
                    "status": "running",
                    "pid": 102,
                    "metadata": {"sessionID": "ses_p95_owned"},
                    "time": {"started": 12}
                }),
                json!({
                    "id": "sh_foreign_session_in_root",
                    "command": "cross-ws",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_foreign_session.log",
                    "status": "running",
                    "pid": 103,
                    "metadata": {"sessionID": "ses_p95_foreign"},
                    "time": {"started": 13}
                }),
                json!({
                    "id": "sh_foreign_ws_session",
                    "command": "remote-ws",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_foreign_ws.log",
                    "status": "running",
                    "pid": 104,
                    "metadata": {"sessionID": "ses_p95_foreign_ws"},
                    "time": {"started": 13}
                }),
                json!({
                    "id": "sh_foreign",
                    "command": "secret",
                    "cwd": f.foreign,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_foreign.log",
                    "status": "running",
                    "pid": 999,
                    "metadata": {},
                    "time": {"started": 14}
                }),
            ];
            let extra = f.extra_owned_shells.load(Ordering::SeqCst);
            for idx in 0..extra {
                shells.push(json!({
                    "id": format!("sh_extra_{idx}"),
                    "command": format!("worker {idx}"),
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": format!("/tmp/sh_extra_{idx}.log"),
                    "status": "running",
                    "pid": 200 + idx,
                    "metadata": {"sessionID": "ses_p95_owned"},
                    "time": {"started": 15 + idx}
                }));
            }
            if extra > 0 {
                shells.push(json!({
                    "id": "sh_foreign_session_dup",
                    "command": "cross-ws-dup",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_foreign_session_dup.log",
                    "status": "running",
                    "pid": 300,
                    "metadata": {"sessionID": "ses_p95_foreign"},
                    "time": {"started": 100}
                }));
                shells.push(json!({
                    "id": "sh_no_dir_a",
                    "command": "nodir-a",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_no_dir_a.log",
                    "status": "running",
                    "pid": 301,
                    "metadata": {"sessionID": "ses_p95_no_dir"},
                    "time": {"started": 101}
                }));
                shells.push(json!({
                    "id": "sh_no_dir_b",
                    "command": "nodir-b",
                    "cwd": f.root,
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_no_dir_b.log",
                    "status": "running",
                    "pid": 302,
                    "metadata": {"sessionID": "ses_p95_no_dir"},
                    "time": {"started": 102}
                }));
            }
            ok(json!({
                "location": {"directory": f.root},
                "data": shells
            }))
        }
        (Method::GET, "/api/shell/sh_owned") => ok(json!({
            "data": {
                "id": "sh_owned",
                "command": "npm run dev",
                "cwd": f.root,
                "shell": "/bin/bash",
                "file": "/tmp/sh_owned.log",
                "status": "running",
                "metadata": {},
                "time": {"started": 10}
            }
        })),
        (Method::GET, "/api/shell/sh_session_tmp") => ok(json!({
            "data": {
                "id": "sh_session_tmp",
                "command": "cmake --build",
                "cwd": f.foreign,
                "shell": "/bin/bash",
                "file": "/tmp/sh_session_tmp.log",
                "status": "running",
                "metadata": {"sessionID": "ses_p95_owned"},
                "time": {"started": 12}
            }
        })),
        (Method::GET, "/api/shell/sh_foreign_session_in_root") => ok(json!({
            "data": {
                "id": "sh_foreign_session_in_root",
                "command": "cross-ws",
                "cwd": f.root,
                "shell": "/bin/bash",
                "file": "/tmp/sh_foreign_session.log",
                "status": "running",
                "metadata": {"sessionID": "ses_p95_foreign"},
                "time": {"started": 13}
            }
        })),
        (Method::GET, "/api/shell/sh_foreign") => ok(json!({
            "data": {
                "id": "sh_foreign",
                "command": "secret",
                "cwd": f.foreign,
                "shell": "/bin/bash",
                "file": "/tmp/sh_foreign.log",
                "status": "running",
                "metadata": {},
                "time": {"started": 14}
            }
        })),
        (Method::GET, "/api/shell/sh_missing") => {
            (Status::NOT_FOUND, Json(json!({"_tag": "ShellNotFoundError", "message": "Shell not found"})))
                .into_response()
        }
        (Method::GET, "/api/shell/sh_untagged_404") => {
            (Status::NOT_FOUND, Json(json!({"error": "Not found"}))).into_response()
        }
        (Method::GET, "/api/shell/sh_owned/output" | "/api/shell/sh_session_tmp/output") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            ok(json!({
                "data": {
                    "output": "server ready\n",
                    "cursor": 13,
                    "size": 13,
                    "truncated": false
                }
            }))
        }
        (Method::DELETE, "/api/shell/sh_owned" | "/api/shell/sh_session_tmp") => {
            f.calls.lock().unwrap().push(Recorded { method: method.to_string(), path, query, body });
            Status::NO_CONTENT.into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct Harness {
    dir: PathBuf,
    root: PathBuf,
    foreign: PathBuf,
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

async fn make_harness(label: &str) -> Harness {
    harness_with_routes(label, Router::new()).await
}

async fn harness_with_routes(label: &str, routes: Router<Arc<FakeNative>>) -> Harness {
    let dir = crate::shared::test_dir(label);
    let root = dir.join("project");
    let linked = dir.join("linked");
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
    git_fixture(&root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
    let root = dunce::canonicalize(&root).unwrap();
    let linked = dunce::canonicalize(&linked).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();
    let root_sub = root.join("packages").join("app");
    std::fs::create_dir_all(&root_sub).unwrap();
    let root_sub = dunce::canonicalize(&root_sub).unwrap();

    let native = Arc::new(FakeNative {
        root: root.clone(),
        root_sub,
        linked: linked.clone(),
        foreign: foreign.clone(),
        calls: Mutex::new(Vec::new()),
        session_lookups: Mutex::new(Vec::new()),
        extra_owned_shells: AtomicUsize::new(0),
        session_delay_ms: AtomicU64::new(0),
        env_mutations: Mutex::new(0),
        fail_jobs: AtomicBool::new(false),
    });
    let native_for_router = Arc::clone(&native);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_conn = Native::test_connection(listener.local_addr().unwrap());
    let http = tokio::spawn(async move {
        let router = routes.fallback(any(fake_native)).with_state(native_for_router);
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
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
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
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
    });
    Harness { dir, root, foreign, native, app, ws_id, http }
}

async fn send_proxy(h: &Harness, method: Method, suffix: &str, body: Option<Value>) -> (Status, Value) {
    let uri = format!("/workspaces/{}/instance{suffix}", h.ws_id);
    let mut builder = Request::builder().method(method).uri(uri);
    let req_body = if let Some(val) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(val.to_string())
    } else {
        Body::empty()
    };
    let mut req = builder.body(req_body).unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let resp = match proxy::relay(State(h.app.clone()), req).await {
        Ok(r) => r,
        Err((status, Json(val))) => return (status, val),
    };
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
    (status, json)
}
