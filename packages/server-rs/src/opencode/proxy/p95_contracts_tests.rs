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
    time::{Duration, Instant},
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

#[path = "regression_proxy.rs"]
mod regression_proxy;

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

#[tokio::test]
async fn agents_catalog_and_switch_enforce_workspace_ownership() {
    let h = make_harness("p95-agents").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let (status, list) =
        send_proxy(&h, Method::GET, &format!("/api/agent?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(list["data"].as_array().unwrap().len(), 2);

    let (status, plan) =
        send_proxy(&h, Method::GET, &format!("/api/agent/plan?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(plan["data"]["id"], "plan");

    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/agent?location%5Bdirectory%5D={enc_foreign}"), None).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::NO_CONTENT);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_foreign/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_carrier/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/agent", Some(json!({"agent": "plan", "extra": true})))
            .await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);

    let calls = h.native.calls.lock().unwrap();
    assert!(calls.iter().any(|c| c.method == "POST"
        && c.path == "/api/session/ses_p95_owned/agent"
        && c.query.is_none()
        && serde_json::from_slice::<Value>(&c.body).ok() == Some(json!({"agent": "plan"}))));
}

#[tokio::test]
async fn btw_generate_forwards_owned_without_env_mutation_and_respects_fences() {
    let h = make_harness("p95-btw").await;

    let (status, body) = send_proxy(
        &h,
        Method::POST,
        "/api/session/ses_p95_owned/generate",
        Some(json!({"prompt": "Explain the approach"})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["text"], "Answer for: Explain the approach");
    assert_eq!(*h.native.env_mutations.lock().unwrap(), 0, "side generation must not mutate session environment");

    // Foreign session and schedule carrier are rejected.
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_foreign/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_carrier/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Generic experimental generate stays forbidden.
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Worktree deletion fence returns 409 Conflict.
    let key = fence::identity(&h.root);
    let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::CONFLICT);
}

#[tokio::test]
async fn background_shells_filter_list_and_guard_output_and_delete() {
    let h = make_harness("p95-shells").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    // List filters out foreign shells while retaining root & linked worktree shells.
    let (status, list) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    let ids: Vec<&str> = list["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, vec!["sh_owned", "sh_linked", "sh_foreign_session_in_root", "sh_foreign_ws_session"]);

    // Session-owned shell running in a foreign/temp cwd is authorized via metadata.sessionID.
    let (status, out) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_session_tmp/output?location%5Bdirectory%5D={enc_root}&cursor=0"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(out["data"]["output"], "server ready\n");

    // Foreign-session shell whose cwd happens to be inside this workspace is forbidden (prevents cross-workspace leak).
    let (status, _) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_foreign_session_in_root/output?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::FORBIDDEN);
    let (status, _) = send_proxy(
        &h,
        Method::DELETE,
        &format!("/api/shell/sh_foreign_session_in_root?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::FORBIDDEN);

    // Foreign location query is forbidden.
    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_foreign}"), None).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Owned shell output forwards cursor and limit.
    let (status, out) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_owned/output?location%5Bdirectory%5D={enc_root}&cursor=0&limit=1048576"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(out["data"]["output"], "server ready\n");
    assert_eq!(out["data"]["cursor"], 13);

    // Foreign shell output & delete are forbidden; missing shell returns 404.
    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell/sh_foreign/output?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_foreign?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell/sh_missing/output?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::NOT_FOUND);

    // Non-ShellNotFoundError 404 from upstream maps to 502 Bad Gateway (matches TS isShellNotFoundError).
    let (status, _) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_untagged_404/output?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::BAD_GATEWAY);

    // Owned shell delete succeeds when not fenced, and returns 409 under worktree deletion fence.
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_owned?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::NO_CONTENT);

    let key = fence::identity(&h.root);
    let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_owned?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::CONFLICT);
    // Session-owned shell in foreign cwd is still fenced by its session's owner worktree.
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_session_tmp?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::CONFLICT);
}

#[tokio::test]
async fn workspace_background_shells_inventory_intersects_jobs_and_authorizes_sessions() {
    let h = make_harness("p95-bg-inventory").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let router =
        crate::opencode::routes().layer(axum::Extension(Principal(CancellationToken::new()))).with_state(h.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let send_inv = |path: String| {
        let client = client.clone();
        async move {
            let resp = client.get(format!("http://{addr}{path}")).send().await.unwrap();
            let status = resp.status();
            let cache_control =
                resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
            let bytes = resp.bytes().await.unwrap();
            let body = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
            (status, cache_control, body)
        }
    };

    // Valid inventory returns only running background shells owned by workspace (direct cwd or session owner),
    // excluding foreground shells (sh_linked) and foreign-session shells whose cwd is in root.
    let (status, cc, body) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id)).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["location"]["directory"], h.root.to_string_lossy().as_ref());
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, vec!["sh_owned", "sh_session_tmp"]);
    assert_eq!(body["data"][0]["metadata"]["sessionID"], "ses_p95_owned");
    assert_eq!(body["data"][1]["metadata"]["sessionID"], "ses_p95_owned");

    // Missing or extra query parameters fail with 400.
    let (status, cc, _) = send_inv(format!("/api/workspaces/{}/background-shells", h.ws_id)).await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    let (status, _, _) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}&extra=1", h.ws_id)).await;
    assert_eq!(status, Status::BAD_REQUEST);

    // Foreign directory is rejected with 403 before touching native endpoints.
    let before = h.native.calls.lock().unwrap().len();
    let (status, cc, _) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_foreign}", h.ws_id)).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(h.native.calls.lock().unwrap().len(), before);

    // Missing job capability fails closed with 502 (never falls back to foreground shells).
    h.native.fail_jobs.store(true, Ordering::SeqCst);
    let (status, cc, _) = send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id)).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    assert_eq!(cc.as_deref(), Some("no-store"));

    server.abort();
}

#[tokio::test]
async fn session_compact_and_experimental_wait_are_guarded_and_fenced() {
    let h = make_harness("p95-compact-wait").await;

    // /compact accepts `{}` (Rune `/compact` and Command Palette), optional `id`/`delivery`,
    // empty body (forwarded as `{}` since compact requestBody is required), and subfolder sessions;
    // OpenCode's 200 JSON payload passes through.
    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["id"], "msg_compact");
    assert_eq!(body["data"]["sessionID"], "ses_p95_owned");

    let (status, body) = send_proxy(
        &h,
        Method::POST,
        "/api/session/ses_p95_owned/compact",
        Some(json!({"id": "msg_c1", "delivery": "queue"})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_owned");

    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_linked/compact", None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_linked");

    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_sub/compact", Some(json!({}))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_sub");

    // /experimental/session/:id/wait accepts empty body (busy-session revert), `{}`, linked worktrees, and subfolders.
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
    assert_eq!(status, Status::NO_CONTENT);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_linked/wait", Some(json!({}))).await;
    assert_eq!(status, Status::NO_CONTENT);
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_sub/wait", None).await;
    assert_eq!(status, Status::NO_CONTENT);

    let calls = h.native.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls[0].path, "/api/session/ses_p95_owned/compact");
    assert_eq!(calls[0].body, b"{}");
    assert_eq!(calls[1].path, "/api/session/ses_p95_owned/compact");
    assert_eq!(serde_json::from_slice::<Value>(&calls[1].body).unwrap(), json!({"id": "msg_c1", "delivery": "queue"}));
    assert_eq!(calls[2].path, "/api/session/ses_p95_linked/compact");
    assert_eq!(calls[2].body, b"{}");
    assert_eq!(calls[3].path, "/api/session/ses_p95_sub/compact");
    assert_eq!(calls[3].body, b"{}");
    assert_eq!(calls[4].path, "/api/experimental/session/ses_p95_owned/wait");
    assert!(calls[4].body.is_empty());
    assert_eq!(calls[5].path, "/api/experimental/session/ses_p95_linked/wait");
    assert_eq!(calls[5].body, b"{}");
    assert_eq!(calls[6].path, "/api/experimental/session/ses_p95_sub/wait");
    assert!(calls[6].body.is_empty());

    let accepted_calls = calls.len();

    // Unexpected JSON fields are rejected with 501; invalid compact delivery/id returns 400.
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"extra": 1}))).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"delivery": "bogus"}))).await;
    assert_eq!(status, Status::BAD_REQUEST);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"id": "  "}))).await;
    assert_eq!(status, Status::BAD_REQUEST);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", Some(json!({"extra": 1}))).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    let (status, _) = send_proxy(
        &h,
        Method::POST,
        "/api/experimental/session/ses_p95_owned/wait",
        Some(json!({"delivery": "queue"})),
    )
    .await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);

    // Pseudo-session segments (`active` / `global`) are refused.
    for route in [
        "/api/session/active/compact",
        "/api/session/global/compact",
        "/api/experimental/session/active/wait",
        "/api/experimental/session/global/wait",
    ] {
        let (status, _) = send_proxy(&h, Method::POST, route, None).await;
        assert_eq!(status, Status::NOT_IMPLEMENTED, "expected 501 for pseudo-session route {route}");
    }

    // Foreign sessions and mission schedule carriers are rejected with 403.
    for route in [
        "/api/session/ses_p95_foreign/compact",
        "/api/session/ses_p95_carrier/compact",
        "/api/experimental/session/ses_p95_foreign/wait",
        "/api/experimental/session/ses_p95_carrier/wait",
    ] {
        let (status, _) = send_proxy(&h, Method::POST, route, None).await;
        assert_eq!(status, Status::FORBIDDEN, "expected 403 for {route}");
    }

    // Session cleanup fence returns 409 Conflict for both routes.
    {
        let _cleanup_guard = h.app.session_cleanup.enter_cleanup("ses_p95_owned").unwrap();
        let (status, _) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
        assert_eq!(status, Status::CONFLICT);
        let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
        assert_eq!(status, Status::CONFLICT);
    }

    // Worktree deletion fence returns 409 Conflict for both routes.
    {
        let key = fence::identity(&h.root);
        let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
        let (status, _) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
        assert_eq!(status, Status::CONFLICT);
        let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
        assert_eq!(status, Status::CONFLICT);
    }

    // None of the rejected requests reached the upstream daemon.
    assert_eq!(
        h.native.calls.lock().unwrap().len(),
        accepted_calls,
        "rejected compact/wait requests must never reach upstream"
    );
}

#[tokio::test]
async fn workspace_background_shells_inventory_deduplicates_session_lookups() {
    let h = make_harness("p95-bg-inventory-dedup").await;
    h.native.extra_owned_shells.store(18, Ordering::SeqCst);
    h.native.session_delay_ms.store(5, Ordering::SeqCst);
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();

    let router =
        crate::opencode::routes().layer(axum::Extension(Principal(CancellationToken::new()))).with_state(h.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Run two consecutive inventory requests: each deduplicates within its own request
    // (1 lookup per distinct session: owned, repeated foreign, repeated missing-directory)
    // and never caches session or worktree ownership across requests.
    for round in 1..=2 {
        h.native.session_lookups.lock().unwrap().clear();
        let started = Instant::now();
        let resp = client
            .get(format!("http://{addr}/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id))
            .send()
            .await
            .unwrap();
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(resp.status(), Status::OK);
        let body: Value = resp.json().await.unwrap();
        let ids: Vec<&str> = body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
        assert_eq!(ids.len(), 20);
        for excluded in [
            "sh_foreign",
            "sh_foreign_session_in_root",
            "sh_foreign_session_dup",
            "sh_no_dir_a",
            "sh_no_dir_b",
            "sh_linked",
        ] {
            assert!(!ids.contains(&excluded), "round {round}: excluded shell {excluded} leaked into inventory");
        }
        let lookups = h.native.session_lookups.lock().unwrap().clone();
        let owned_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_owned").count();
        let foreign_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_foreign").count();
        let no_dir_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_no_dir").count();
        eprintln!(
            "bg-shells inventory round {round} (20 owned + 2 foreign + 2 no-dir shells, 5ms/session): elapsed={elapsed_ms:.1}ms, owned={owned_lookups}, foreign={foreign_lookups}, no_dir={no_dir_lookups}"
        );
        assert_eq!(owned_lookups, 1, "round {round}: expected 1 lookup for ses_p95_owned, got {owned_lookups}");
        assert_eq!(foreign_lookups, 1, "round {round}: expected 1 lookup for ses_p95_foreign, got {foreign_lookups}");
        assert_eq!(no_dir_lookups, 1, "round {round}: expected 1 lookup for ses_p95_no_dir, got {no_dir_lookups}");
    }

    // Direct GET /api/shell proxy deduplicates repeated cwd checks while excluding foreign cwds.
    let (shell_status, shell_body) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(shell_status, Status::OK);
    let shell_ids: Vec<&str> = shell_body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert!(shell_ids.contains(&"sh_owned"));
    assert!(shell_ids.contains(&"sh_linked"));
    assert!(shell_ids.contains(&"sh_extra_0"));
    assert!(shell_ids.contains(&"sh_extra_17"));
    assert!(!shell_ids.contains(&"sh_foreign"), "foreign cwd shell must be filtered out of GET /api/shell");
    assert!(!shell_ids.contains(&"sh_session_tmp"), "foreign cwd shell must be filtered out of GET /api/shell");

    server.abort();
}
