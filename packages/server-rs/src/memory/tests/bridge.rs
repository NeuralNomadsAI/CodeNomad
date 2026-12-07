use super::{Mutation, Namespace, entry, identity, routes, service, temp};
use crate::{App, Shared, Workspace, auth, opencode::Native};
use axum::{Json, Router, http::StatusCode as Status, routing::get};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle};

struct NativeFixture {
    app: Shared,
    server: JoinHandle<std::io::Result<()>>,
}

impl Drop for NativeFixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn fixture(base: &Path, router: Router, directories: &[&Path]) -> NativeFixture {
    fs::write(base.join("config.yaml"), "server:\n  memoryEnabled: true\n").unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        base.join("config.yaml").to_str().unwrap(),
    ));
    let auth = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(App::new(
        auth,
        0,
        base.to_path_buf(),
        base.to_path_buf(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.inner.lock().unwrap().workspaces = directories
        .iter()
        .map(|path| Workspace {
            id: uuid::Uuid::new_v4(),
            request_id: None,
            path: path.to_path_buf(),
            name: None,
            status: "running",
            proxy_path: String::new(),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": path, "project": {"id": "fixture"}}),
            temporary: None,
        })
        .collect();
    NativeFixture { app, server: tokio::spawn(async move { axum::serve(listener, router).await }) }
}

#[tokio::test]
async fn bridge_claim_distinguishes_verified_absence_from_unreadable_session_or_inventory() {
    let _git = crate::git::test_git_serial().await;
    let base = dunce::canonicalize(temp("bridge-owner")).unwrap();
    let workspace = base.join("opened");
    let subfolder = workspace.join("nested");
    let elsewhere = base.join("elsewhere");
    fs::create_dir_all(&subfolder).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    let root_dir = workspace.clone();
    let router = Router::new()
        .route(
            "/api/session/ses_absent",
            get(|| async {
                (Status::NOT_FOUND, Json(json!({"_tag": "SessionNotFoundError", "sessionID": "ses_absent"})))
            }),
        )
        .route(
            "/api/session/ses_mismatched",
            get(|| async {
                (Status::NOT_FOUND, Json(json!({"_tag": "SessionNotFoundError", "sessionID": "ses_other"})))
            }),
        )
        .route("/api/session/ses_unavailable", get(|| async { Status::SERVICE_UNAVAILABLE }))
        .route(
            "/api/session/ses_elsewhere",
            get(move || async move { Json(json!({"id": "ses_elsewhere", "location": {"directory": elsewhere}})) }),
        )
        .route(
            "/api/session/ses_root",
            get(move || async move { Json(json!({"id": "ses_root", "location": {"directory": root_dir}})) }),
        )
        .route(
            "/api/session/ses_nested",
            get(move || async move { Json(json!({"id": "ses_nested", "location": {"directory": subfolder}})) }),
        )
        .fallback(|| async { Status::SERVICE_UNAVAILABLE });
    let fixture = fixture(&base, router, &[&workspace]).await;
    let app = &fixture.app;
    for session in ["ses_absent", "ses_elsewhere"] {
        assert_eq!(routes::bridge(app, "memory-probe", session, None).await.unwrap().0["result"]["available"], false);
    }
    for session in ["ses_mismatched", "ses_unavailable"] {
        assert_eq!(
            routes::bridge(app, "memory-probe", session, None).await.unwrap_err().0,
            Status::SERVICE_UNAVAILABLE
        );
    }
    let init = crate::git::run(&workspace, &["init", "--quiet", "--template="], 4096).await.unwrap();
    assert!(init.ok().is_ok());
    // The exact workspace is owned independently of inventory; a Git subfolder
    // needs the inventory, whose upstream requests this daemon fails.
    assert_eq!(routes::bridge(app, "memory-probe", "ses_root", None).await.unwrap().0["result"]["available"], true);
    assert_eq!(
        routes::bridge(app, "memory-probe", "ses_nested", None).await.unwrap_err().0,
        Status::SERVICE_UNAVAILABLE
    );
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn context_bridge_withholds_old_titles_when_a_session_moves_during_capability_discovery() {
    let _git = crate::git::test_git_serial().await;
    let base = dunce::canonicalize(temp("bridge-move")).unwrap();
    let old = base.join("old");
    let new = base.join("new");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let directory = Arc::new(Mutex::new(old.clone()));
    let observed = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let source = directory.clone();
    let started = observed.clone();
    let released = resume.clone();
    let router =
        Router::new()
            .route(
                "/api/session/ses_child",
                get(move || async move {
                    Json(json!({"id": "ses_child", "location": {"directory": *source.lock().unwrap()}}))
                }),
            )
            .route(
                "/openapi.json",
                get(move || async move {
                    started.notify_one();
                    released.notified().await;
                    Json(json!({"openapi":"3.1.0", "paths": {
                        "/api/experimental/session/{sessionID}/instructions/entries": {"get": {}},
                        "/api/experimental/session/{sessionID}/instructions/entries/{key}": {"put": {}, "delete": {}}
                    }}))
                }),
            );
    let fixture = fixture(&base, router, &[&old, &new]).await;
    let app = &fixture.app;
    // Give this mock daemon its own generation for the capability memo.
    app.inner.lock().unwrap().generation = u64::MAX;
    let ns = Namespace::Project(identity::resolve(old.to_str().unwrap()).await.unwrap());
    service::store(app)
        .mutate(&ns, None, |_| async {
            Ok(Mutation::Save(entry("old-title", "Old location title", "A project note."), ()))
        })
        .await
        .unwrap();
    let request = tokio::spawn({
        let app = app.clone();
        async move { routes::bridge(&app, "memory-context", "ses_child", None).await }
    });
    tokio::time::timeout(Duration::from_secs(4), observed.notified()).await.unwrap();
    *directory.lock().unwrap() = new;
    resume.notify_one();
    let response = request.await.unwrap().unwrap().0;
    assert_eq!(response["result"], json!({"supported": true, "value": null}));

    *directory.lock().unwrap() = old;
    let response = routes::bridge(app, "memory-context", "ses_child", None).await.unwrap().0;
    assert!(response["result"]["value"].as_str().unwrap().contains("Old location title"));
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}
