use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};

use crate::{App, Workspace, auth::Principal, fs_util::node_path::Style};

use super::{
    delete_done, edit, list,
    ownership::{same_directory_for, session_directory},
    projection::project_automation,
    run,
};

#[test]
fn same_directory_preserves_literal_backslashes_on_posix() {
    assert!(same_directory_for(Style::Posix, r"/tmp/projet\src", r"/tmp/projet\src/"));
    assert!(!same_directory_for(Style::Posix, "/tmp/projet/src", r"/tmp/projet\src"));
}

#[test]
fn same_directory_accepts_mixed_separators_on_windows() {
    assert!(same_directory_for(Style::Win32, "C:/projet/src/", r"c:\projet\src"));
    assert!(!same_directory_for(Style::Win32, "C:/projet/src", r"C:\projet\other"));
}

#[test]
fn projects_automation_and_strips_internal_fields() {
    let raw = json!({
        "id": "aut_watch_1",
        "name": "Veille Rune Android",
        "projectID": "proj_1",
        "directory": "D:\\CodeNomad",
        "sessionID": "ses_abc",
        "status": "active",
        "trigger": { "type": "every", "every": "15 minutes", "tz": "Europe/Paris" },
        "tz": "Europe/Paris",
        "action": { "type": "prompt", "prompt": "Check", "to": { "subagent": "reviewer", "model": "google/gemini-helium#high" } },
        "runCount": 36,
        "nextDueAt": "2026-11-28T21:38:00.000Z",
        "lastRunAt": 1700000000000i64,
        "lastOutcome": "fired",
        "timeout": "5 minutes",
        "time": { "created": 1700000000000i64, "updated": 1700000005000i64 },
        "secret": "drop-me"
    });
    let projected = project_automation(&raw).expect("valid automation");
    assert_eq!(projected.session_id.as_deref(), Some("ses_abc"));
    assert_eq!(projected.automation["id"], "aut_watch_1");
    assert_eq!(projected.automation["runCount"], 36);
    assert_eq!(projected.automation["action"]["target"]["subagent"], "reviewer");
    assert_eq!(projected.automation["action"]["target"]["model"], "google/gemini-helium#high");
    assert_eq!(projected.automation["timeout"], "5 minutes");
    assert!(projected.automation["nextDueAt"].as_f64().is_some());
    assert!(projected.automation.get("secret").is_none());
}

#[tokio::test]
async fn list_revalidates_session_toctou_and_fails_closed_on_move_or_carrier_change() {
    use axum::{Router, extract::State as AxState, routing::get};
    use std::sync::Mutex;

    struct FakeAuto {
        session_calls: usize,
        second_directory: Option<String>,
        second_carrier: bool,
        remove_workspace_on_list: bool,
        wid: uuid::Uuid,
        app_slot: Option<Arc<App>>,
    }

    let dir = dunce::canonicalize(crate::shared::test_dir("automations-toctou-1821")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let foreign = dunce::canonicalize(crate::shared::test_dir("automations-foreign-1821")).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();

    let run_case = |second_directory: Option<String>, second_carrier: bool, remove_workspace_on_list: bool| {
        let dir = dir.clone();
        let dir_str = dir_str.clone();
        async move {
            let wid = uuid::Uuid::new_v4();
            let st = Arc::new(Mutex::new(FakeAuto {
                session_calls: 0,
                second_directory,
                second_carrier,
                remove_workspace_on_list,
                wid,
                app_slot: None,
            }));
            let d_ses = dir_str.clone();
            let d_list = dir_str.clone();
            let router = Router::new()
                .route(
                    "/api/session/{id}",
                    get(move |AxState(st): AxState<Arc<Mutex<FakeAuto>>>| {
                        let d = d_ses.clone();
                        async move {
                            let mut g = st.lock().unwrap();
                            g.session_calls += 1;
                            let is_second = g.session_calls >= 2;
                            let loc = if is_second { g.second_directory.clone().unwrap_or(d) } else { d };
                            let title = if is_second && g.second_carrier {
                                "Mission schedule carrier"
                            } else {
                                "Ordinary session"
                            };
                            Json(json!({
                                "data": {
                                    "id": "ses_a",
                                    "projectID": "proj_1",
                                    "title": title,
                                    "location": { "directory": loc }
                                }
                            }))
                        }
                    }),
                )
                .route(
                    "/api/experimental/automation",
                    get(move |AxState(st): AxState<Arc<Mutex<FakeAuto>>>| {
                        let d = d_list.clone();
                        async move {
                            {
                                let g = st.lock().unwrap();
                                if g.remove_workspace_on_list
                                    && let Some(app) = &g.app_slot
                                {
                                    app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                                }
                            }
                            let rows: Vec<Value> = (0..5)
                                .map(|i| {
                                    json!({
                                        "id": format!("aut_{i}"),
                                        "name": format!("Check {i}"),
                                        "projectID": "proj_1",
                                        "directory": d,
                                        "sessionID": "ses_a",
                                        "status": "active",
                                        "trigger": { "type": "every", "every": "5 minutes" },
                                        "tz": "UTC",
                                        "action": { "type": "shell", "command": "echo hi" },
                                        "runCount": 1,
                                        "time": { "created": 1000, "updated": 1000 }
                                    })
                                })
                                .collect();
                            Json(json!({ "data": rows }))
                        }
                    }),
                )
                .with_state(st.clone());

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                axum::serve(listener, router).await.unwrap();
            });

            let auth = crate::auth::Auth::new(crate::auth::Settings {
                username: "opencode".into(),
                password: None,
                file: None,
                cookie: "cn".into(),
                token: false,
                skip: true,
                managed_local: false,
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
                crate::opencode::Native::test_connection(addr),
                std::path::PathBuf::new(),
                None,
                crate::files::watch::Watches::new(tx),
            ));
            app.inner.lock().unwrap().workspaces.push(Workspace {
                id: wid,
                request_id: None,
                path: dir.clone(),
                name: None,
                status: "ready",
                proxy_path: format!("/workspaces/{wid}/instance"),
                binary_id: std::path::PathBuf::new(),
                binary_label: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                location: json!({ "directory": dir_str }),
                temporary: None,
            });
            st.lock().unwrap().app_slot = Some(app.clone());

            let resp = list(
                State(app),
                Path((wid.to_string(), "ses_a".into())),
                Extension(Principal(tokio_util::sync::CancellationToken::new())),
            )
            .await;
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            let calls = st.lock().unwrap().session_calls;
            (status, body, calls)
        }
    };

    // 1. Clean read succeeds after revalidation (2 session.get calls: initial + post-loop revalidate).
    let (status, body, calls) = run_case(None, false, false).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["automations"].as_array().unwrap().len(), 5);
    assert_eq!(calls, 2);

    // 2. Session moved to foreign directory mid-read fails closed as unavailable.
    let (status, body, _) = run_case(Some(foreign_str), false, false).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body, json!({ "status": "unavailable" }));

    // 3. Session became a schedule carrier mid-read returns 403.
    let (status, _, _) = run_case(None, true, false).await;
    assert_eq!(status, Status::FORBIDDEN);

    // 4. Workspace closed mid-read fails closed as unavailable.
    let (status, body, _) = run_case(None, false, true).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body, json!({ "status": "unavailable" }));
}

#[test]
fn session_directory_rejects_foreign_workspace_id() {
    let path = if cfg!(windows) { r"C:\workspace\project" } else { "/workspace/project" };
    let local = json!({
        "id": "ses_local",
        "location": { "directory": path }
    });
    assert_eq!(session_directory(&local), Some(path));

    let foreign = json!({
        "id": "ses_foreign_ws",
        "location": { "directory": path, "workspaceID": "ws_other" }
    });
    assert_eq!(session_directory(&foreign), None);
}

#[tokio::test]
async fn delete_done_removes_only_done_automations_for_target_session() {
    use axum::{
        Router,
        extract::{Path as AxPath, State as AxState},
        routing::{delete as ax_delete, get},
    };
    use std::sync::Mutex;

    let dir = dunce::canonicalize(crate::shared::test_dir("automations-delete-done")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = uuid::Uuid::new_v4();
    let deleted_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let d_ses = dir_str.clone();
    let d_list = dir_str.clone();
    let del_state = Arc::clone(&deleted_ids);

    let router = Router::new()
        .route(
            "/api/session/{id}",
            get(move || {
                let d = d_ses.clone();
                async move {
                    Json(json!({
                        "data": {
                            "id": "ses_a",
                            "projectID": "proj_1",
                            "title": "Ordinary session",
                            "location": { "directory": d }
                        }
                    }))
                }
            }),
        )
        .route(
            "/api/experimental/automation",
            get(move || {
                let d = d_list.clone();
                async move {
                    Json(json!({
                        "data": [
                            {
                                "id": "aut_done_1",
                                "name": "Done 1",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "done",
                                "trigger": { "type": "at", "at": "2026-12-01T10:00:00Z" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo 1" },
                                "runCount": 1,
                                "time": { "created": 1000, "updated": 1000 }
                            },
                            {
                                "id": "aut_done_2",
                                "name": "Done 2",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "done",
                                "trigger": { "type": "at", "at": "2026-12-01T11:00:00Z" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo 2" },
                                "runCount": 1,
                                "time": { "created": 1000, "updated": 1000 }
                            },
                            {
                                "id": "aut_active",
                                "name": "Still Active",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "active",
                                "trigger": { "type": "every", "every": "5 minutes" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo active" },
                                "runCount": 2,
                                "time": { "created": 1000, "updated": 1000 }
                            },
                            {
                                "id": "aut_other_ses",
                                "name": "Other Session Done",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_b",
                                "status": "done",
                                "trigger": { "type": "at", "at": "2026-12-01T12:00:00Z" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo other" },
                                "runCount": 1,
                                "time": { "created": 1000, "updated": 1000 }
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/api/experimental/automation/{id}",
            ax_delete(move |AxPath(id): AxPath<String>, AxState(st): AxState<Arc<Mutex<Vec<String>>>>| async move {
                st.lock().unwrap().push(id);
                Json(json!({ "status": "ok" }))
            }),
        )
        .with_state(del_state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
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
        crate::opencode::Native::test_connection(addr),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    });

    let resp = delete_done(
        State(app),
        Path((wid.to_string(), "ses_a".into())),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    server.abort();

    assert_eq!(status, Status::OK);
    assert_eq!(body, json!({ "status": "ok", "deleted": 2, "failed": 0 }));
    let mut ids = deleted_ids.lock().unwrap().clone();
    ids.sort();
    assert_eq!(ids, vec!["aut_done_1", "aut_done_2"]);
}

#[tokio::test]
async fn list_advertises_can_run_now_and_run_forwards_to_upstream() {
    let (status, body, posts) = run_now_case("aut_active", "aut_active").await;
    assert_eq!(posts, 1);
    assert_eq!(status, Status::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["automation"]["runCount"], 2);
}

#[tokio::test]
async fn run_refuses_to_dispatch_after_inspecting_another_automation() {
    let (status, body, posts) = run_now_case("aut_other", "aut_active").await;
    assert_eq!(posts, 0, "unexpected POST after mismatched inspection: {status} {body}");
    assert!(!status.is_success());
}

#[tokio::test]
async fn run_does_not_publish_another_automations_result() {
    let (status, body, posts) = run_now_case("aut_active", "aut_other").await;
    assert_eq!(posts, 1);
    assert!(body.get("automation").is_none(), "mismatched result: {status} {body}");
}

async fn run_now_case(inspected: &'static str, returned: &'static str) -> (Status, Value, usize) {
    use axum::routing::{get, post};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    let dir = dunce::canonicalize(crate::shared::test_dir("automations-run-now")).unwrap();
    // The conversation moved to another project: its automation still runs where it was created.
    let project = dir.join("now");
    std::fs::create_dir(&project).unwrap();
    let dir_str = dir.join("before").to_string_lossy().into_owned();
    let outside = dir.with_file_name("outside").to_string_lossy().into_owned();
    let wid = uuid::Uuid::new_v4();

    let dir_sess = project.to_string_lossy().into_owned();
    let dir_list = dir_str.clone();
    let dir_get = dir_str.clone();
    let dir_run = dir_str.clone();
    let posts = Arc::new(AtomicUsize::new(0));
    let counted = posts.clone();
    let router = axum::Router::new()
        .route(
            "/api/session/ses_a",
            get(move || {
                let d = dir_sess.clone();
                async move {
                    Json(json!({
                        "data": { "id": "ses_a", "projectID": "proj_1", "location": { "directory": d } }
                    }))
                }
            }),
        )
        .route(
            "/api/experimental/automation",
            get(move || {
                let d = dir_list.clone();
                let outside = outside.clone();
                async move {
                    Json(json!({
                        "data": [{
                            "id": "aut_outside",
                            "name": "Outside the folders this server may use",
                            "projectID": "proj_1",
                            "directory": outside,
                            "sessionID": "ses_a",
                            "status": "active",
                            "trigger": { "type": "every", "every": "5 minutes" },
                            "tz": "UTC",
                            "action": { "type": "shell", "command": "echo hi" },
                            "runCount": 1,
                            "time": { "created": 1000, "updated": 1000 }
                        }, {
                            "id": "aut_active",
                            "name": "Periodic",
                            "projectID": "proj_1",
                            "directory": d,
                            "sessionID": "ses_a",
                            "status": "active",
                            "trigger": { "type": "every", "every": "5 minutes" },
                            "tz": "UTC",
                            "action": { "type": "shell", "command": "echo hi" },
                            "runCount": 1,
                            "time": { "created": 1000, "updated": 1000 }
                        }]
                    }))
                }
            }),
        )
        .route(
            "/api/experimental/automation/aut_active",
            get(move || {
                let d = dir_get.clone();
                async move {
                    Json(json!({
                        "data": {
                            "id": inspected,
                            "name": "Periodic",
                            "projectID": "proj_1",
                            "directory": d,
                            "sessionID": "ses_a",
                            "status": "active",
                            "trigger": { "type": "every", "every": "5 minutes" },
                            "tz": "UTC",
                            "action": { "type": "shell", "command": "echo hi" },
                            "runCount": 1,
                            "time": { "created": 1000, "updated": 1000 }
                        }
                    }))
                }
            }),
        )
        .route(
            "/api/experimental/automation/aut_active/run",
            post(move || {
                counted.fetch_add(1, Relaxed);
                let d = dir_run.clone();
                async move {
                    Json(json!({
                        "data": {
                            "id": returned,
                            "name": "Periodic",
                            "projectID": "proj_1",
                            "directory": d,
                            "sessionID": "ses_a",
                            "status": "active",
                            "trigger": { "type": "every", "every": "5 minutes" },
                            "tz": "UTC",
                            "action": { "type": "shell", "command": "echo hi" },
                            "runCount": 2,
                            "time": { "created": 1000, "updated": 2000 }
                        }
                    }))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let app = fixture_app(&dir, addr, wid);
    app.inner.lock().unwrap().workspaces[0].path = project;

    let resp_off = list(
        State(app.clone()),
        Path((wid.to_string(), "ses_a".into())),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let body_off: Value =
        serde_json::from_slice(&axum::body::to_bytes(resp_off.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(body_off["status"], "ok");
    assert!(body_off.get("canRunNow").is_none());
    let listed = body_off["automations"].as_array().unwrap();
    assert_eq!(listed.iter().map(|row| &row["id"]).collect::<Vec<_>>(), ["aut_active"]);

    app.native.set_test_capabilities(crate::opencode::admission::Capabilities {
        reload: true,
        automation_run: true,
        ..Default::default()
    });
    let resp_on = list(
        State(app.clone()),
        Path((wid.to_string(), "ses_a".into())),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let body_on: Value =
        serde_json::from_slice(&axum::body::to_bytes(resp_on.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(body_on["canRunNow"], json!(true));

    let resp_run = run(
        State(app),
        Path((wid.to_string(), "ses_a".into(), "aut_active".into())),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let status = resp_run.status();
    let body_run: Value =
        serde_json::from_slice(&axum::body::to_bytes(resp_run.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    server.abort();
    let _ = std::fs::remove_dir_all(dir);
    (status, body_run, posts.load(Relaxed))
}

/// A server with one open workspace at `dir`, answered by the OpenCode at `addr`.
fn fixture_app(dir: &std::path::Path, addr: std::net::SocketAddr, wid: uuid::Uuid) -> Arc<App> {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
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
        dir.to_path_buf(),
        dir.to_path_buf(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        request_id: None,
        path: dir.to_path_buf(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir.to_string_lossy() }),
        temporary: None,
    });
    app
}

/// OpenCode takes no precondition, so an edit started before another change must write nothing, and a saved one
/// carries only what changed, with the recipient and zone OpenCode already stores.
#[tokio::test]
async fn edit_writes_only_the_changes_to_an_unchanged_prompt() {
    use axum::routing::get;

    let dir = dunce::canonicalize(crate::shared::test_dir("automations-edit")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = uuid::Uuid::new_v4();
    let stored = Arc::new(Mutex::new(json!({
        "id": "aut_1", "name": "Watch", "projectID": "proj_1", "directory": dir_str, "sessionID": "ses_a",
        "status": "active", "trigger": { "type": "every", "every": "5 minutes", "later": 1 }, "tz": "Europe/Paris",
        "action": { "type": "prompt", "prompt": "Check", "to": { "subagent": "explore", "model": "p/m" }, "later": 2 },
        "expires": 1_800_000_000_000u64, "runCount": 1, "time": { "created": 1000, "updated": 1000 }
    })));
    let patches = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (read, written) = (stored.clone(), patches.clone());
    let session_dir = dir_str.clone();
    let router = axum::Router::new()
        .route(
            "/api/session/ses_a",
            get(move || {
                let d = session_dir.clone();
                async move {
                    Json(json!({ "data": { "id": "ses_a", "projectID": "proj_1", "location": { "directory": d } } }))
                }
            }),
        )
        .route(
            "/api/experimental/automation/aut_1",
            get(move || {
                let data = read.lock().unwrap().clone();
                async move { Json(json!({ "data": data })) }
            })
            .patch(move |Json(body): Json<Value>| {
                written.lock().unwrap().push(body);
                async { Status::NO_CONTENT }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let app = fixture_app(&dir, addr, wid);
    let save = |body: Value| {
        let app = app.clone();
        async move {
            edit(
                State(app),
                Path((wid.to_string(), "ses_a".into(), "aut_1".into())),
                Extension(Principal(tokio_util::sync::CancellationToken::new())),
                Json(serde_json::from_value(body).unwrap()),
            )
            .await
            .status()
        }
    };
    let base = project_automation(&stored.lock().unwrap()).unwrap().automation["revision"].clone();
    let change = json!({ "base": base, "name": "Watch CI", "schedule": { "type": "every", "value": "1 hour" },
        "prompt": "Check CI", "expires": "" });

    assert_eq!(save(change.clone()).await, Status::NOT_IMPLEMENTED);
    app.native.set_test_capabilities(crate::opencode::admission::Capabilities {
        automation_update: true,
        ..Default::default()
    });
    assert_eq!(save(json!({ "base": base })).await, Status::BAD_REQUEST);
    // The agent rewrote the prompt, sent it elsewhere, moved it to another zone or turned it into a command:
    // nothing is written.
    for (field, value) in [
        ("action", json!({ "type": "prompt", "prompt": "Other", "to": { "subagent": "explore", "model": "p/m" } })),
        ("action", json!({ "type": "prompt", "prompt": "Check", "to": { "session": "ses_b" } })),
        ("trigger", json!({ "type": "every", "every": "5 minutes", "tz": "Asia/Tokyo" })),
        ("action", json!({ "type": "shell", "command": "ls" })),
    ] {
        let before = stored.lock().unwrap().clone();
        stored.lock().unwrap()[field] = value;
        assert_eq!(save(change.clone()).await, Status::CONFLICT);
        *stored.lock().unwrap() = before;
    }
    assert!(patches.lock().unwrap().is_empty());

    assert_eq!(save(change).await, Status::OK);
    assert_eq!(save(json!({ "base": base, "name": "Renamed" })).await, Status::OK);
    assert_eq!(
        *patches.lock().unwrap(),
        [
            json!({
                "name": "Watch CI",
                "trigger": { "type": "every", "every": "1 hour", "tz": "Europe/Paris", "later": 1 },
                "action": { "type": "prompt", "prompt": "Check CI", "to": { "subagent": "explore", "model": "p/m" },
                    "later": 2 },
                "expires": false
            }),
            json!({ "name": "Renamed" }),
        ]
    );
    server.abort();
    let _ = std::fs::remove_dir_all(dir);
}

/// A shortened text must never be offered for editing: saving it would cut the stored one. Nor an expiry the
/// form would show as none.
#[test]
fn only_a_prompt_on_a_timer_shown_whole_is_editable() {
    let mut raw = json!({
        "id": "aut_1", "name": "n", "projectID": "p", "directory": "/d", "status": "active",
        "trigger": { "type": "cron", "cron": "0 9 * * *" }, "tz": "Europe/Paris",
        "action": { "type": "prompt", "prompt": "Check" }, "expires": 1_800_000_000_000u64,
        "runCount": 0, "time": { "created": 1, "updated": 1 }
    });
    let shown = |raw: &Value| project_automation(raw).unwrap().automation;
    assert!(shown(&raw)["revision"].is_string());
    // 2027-01-15T08:00:00Z, in the automation's own zone.
    assert_eq!(shown(&raw)["expiresLocal"], "2027-01-15T09:00");
    // 2026-10-25T01:30:00Z, the second 02:30 of the night the clocks go back: the offset says which.
    raw["expires"] = json!(1_792_891_800_000u64);
    assert_eq!(shown(&raw)["expiresLocal"], "2026-10-25T02:30+01:00");
    raw["expires"] = json!("some day");
    assert!(shown(&raw).get("revision").is_none());
    raw["expires"] = json!(1_800_000_000_000u64);
    raw["action"]["prompt"] = json!("x".repeat(64 * 1024 + 1));
    assert!(shown(&raw).get("revision").is_none());
    raw["action"] = json!({ "type": "code", "code": "return" });
    assert!(shown(&raw).get("revision").is_none());
    raw["action"] = json!({ "type": "prompt", "prompt": "Check" });
    raw["trigger"] = json!({ "type": "event", "server": "s", "event": "e" });
    assert!(shown(&raw).get("revision").is_none());
}
