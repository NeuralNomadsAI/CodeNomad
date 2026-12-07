use super::{Mutation, Namespace, entry, identity, routes, service, temp, yaml};
use crate::{App, Shared, Workspace, auth, opencode::Native};
use axum::{Json, Router, http::StatusCode as Status, routing::get};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle};

struct NativeFixture {
    app: Shared,
    server: JoinHandle<std::io::Result<()>>,
}

fn supported_instructions() -> Value {
    json!({"openapi":"3.1.0", "paths": {
        "/api/experimental/session/{sessionID}/instructions/entries": {"get": {}},
        "/api/experimental/session/{sessionID}/instructions/entries/{key}": {"put": {}, "delete": {}}
    }})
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
async fn bridge_claim_requires_a_well_formed_workspace_location() {
    let base = dunce::canonicalize(temp("bridge-location")).unwrap();
    let root = base.clone();
    let router = Router::new().route(
        "/api/session/{id}",
        get(move |axum::extract::Path(id): axum::extract::Path<String>| async move {
            let location = match id.as_str() {
                "ses_legacy_without_directory" => json!({"workspaceID": "legacy"}),
                "ses_workspace_without_directory" => json!({"workspaceID": "wrk_fixture"}),
                "ses_bad_directory" => json!({"workspaceID": "wrk_fixture", "directory": "relative"}),
                "ses_bad_workspace" => json!({"workspaceID": "legacy", "directory": root}),
                "ses_native_workspace" => json!({"workspaceID": "wrk_fixture", "directory": root}),
                _ => panic!("unexpected session {id}"),
            };
            Json(json!({"id": id, "location": location}))
        }),
    );
    let fixture = fixture(&base, router, &[&base]).await;
    for session in
        ["ses_legacy_without_directory", "ses_workspace_without_directory", "ses_bad_directory", "ses_bad_workspace"]
    {
        assert_eq!(
            routes::bridge(&fixture.app, "memory-probe", session, None).await.unwrap_err().0,
            Status::SERVICE_UNAVAILABLE
        );
    }
    let verdict = routes::bridge(&fixture.app, "memory-probe", "ses_native_workspace", None).await.unwrap().0;
    assert_eq!(verdict["result"]["available"], false);
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn context_bridge_leaves_storage_untouched_when_a_session_moves_out_during_discovery() {
    let _git = crate::git::test_git_serial().await;
    let base = dunce::canonicalize(temp("bridge-move")).unwrap();
    let old = base.join("old");
    let outside = base.join("outside");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&outside).unwrap();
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
                    Json(supported_instructions())
                }),
            );
    let fixture = fixture(&base, router, &[&old]).await;
    let app = &fixture.app;
    let ns = Namespace::Project(identity::resolve(old.to_str().unwrap()).await.unwrap());
    let store = service::store(app);
    store
        .mutate(&ns, None, |_| async {
            Ok(Mutation::Save(entry("old-title", "Old location title", "A project note."), ()))
        })
        .await
        .unwrap();
    // A genuine read would recover this admitted save, even if its response were discarded.
    let pending = yaml::encode_entry(&entry("pending", "Pending recovery", "A global note.")).unwrap();
    let journal = super::super::store::ordered_json(&[
        ("version", json!(1)),
        ("id", json!(uuid::Uuid::new_v4().to_string())),
        ("file", json!("global/pending.md")),
        ("content", json!(pending)),
    ]);
    let journal_path = store.directory.join(".transaction.json");
    let pending_path = store.directory.join("global/pending.md");
    fs::write(&journal_path, &journal).unwrap();
    let request = tokio::spawn({
        let app = app.clone();
        async move { routes::bridge(&app, "memory-context", "ses_child", None).await }
    });
    tokio::time::timeout(Duration::from_secs(4), observed.notified()).await.unwrap();
    *directory.lock().unwrap() = outside;
    resume.notify_one();
    let response = request.await.unwrap().unwrap().0;
    assert_eq!(response["result"], json!({"supported": true, "value": null}));
    assert_eq!(fs::read_to_string(&journal_path).unwrap(), journal);
    assert!(!pending_path.exists(), "an unowned context request must not run journal recovery");

    *directory.lock().unwrap() = old;
    let response = routes::bridge(app, "memory-context", "ses_child", None).await.unwrap().0;
    assert!(response["result"]["value"].as_str().unwrap().contains("Old location title"));
    assert!(!journal_path.exists() && pending_path.exists(), "an owned read completes the pending save");
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn context_bridge_prefers_the_opened_root_to_an_earlier_nested_workspace() {
    let _git = crate::git::test_git_serial().await;
    let base = dunce::canonicalize(temp("bridge-exact-root")).unwrap();
    let root = base.join("repo");
    let nested = root.join("sub");
    fs::create_dir_all(&nested).unwrap();
    crate::git::run(&root, &["init", "--quiet", "--template="], 4096).await.unwrap().ok().unwrap();
    let inventory_calls = Arc::new(AtomicUsize::new(0));
    let unexpected = inventory_calls.clone();
    let directory = root.clone();
    let router = Router::new()
        .route("/openapi.json", get(|| async { Json(supported_instructions()) }))
        .route(
            "/api/session/ses_child",
            get(move || async move { Json(json!({"id": "ses_child", "location": {"directory": directory}})) }),
        )
        .fallback(move || async move {
            unexpected.fetch_add(1, Ordering::SeqCst);
            Status::SERVICE_UNAVAILABLE
        });
    let fixture = fixture(&base, router, &[&nested, &root]).await;
    let context = routes::bridge(&fixture.app, "memory-context", "ses_child", None).await.unwrap().0;
    assert!(context["result"]["value"].is_string());
    assert_eq!(inventory_calls.load(Ordering::SeqCst), 0);
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn context_bridge_probes_a_replacement_endpoint_before_the_event_generation_changes() {
    let _git = crate::git::test_git_serial().await;
    let base = dunce::canonicalize(temp("bridge-replacement")).unwrap();
    let root = base.join("repo");
    fs::create_dir(&root).unwrap();
    let directory = root.clone();
    let router = Router::new().route("/openapi.json", get(|| async { Json(supported_instructions()) })).route(
        "/api/session/ses_child",
        get(move || async move { Json(json!({"id": "ses_child", "location": {"directory": directory}})) }),
    );
    let fixture = fixture(&base, router, &[&root]).await;
    let generation = fixture.app.inner.lock().unwrap().generation;
    let initial = routes::bridge(&fixture.app, "memory-context", "ses_child", None).await.unwrap().0;
    assert!(initial["result"]["value"].is_string());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let probes = Arc::new(AtomicUsize::new(0));
    let observed = probes.clone();
    let router = Router::new()
        .route(
            "/openapi.json",
            get(move || async move {
                observed.fetch_add(1, Ordering::SeqCst);
                Json(json!({"openapi": "3.1.0", "paths": {}}))
            }),
        )
        .route(
            "/api/session/ses_child",
            get(move || async move { Json(json!({"id": "ses_child", "location": {"directory": root}})) }),
        );
    let replacement = tokio::spawn(async move { axum::serve(listener, router).await });
    fixture.app.native.replace_test_endpoint(address);
    assert_eq!(fixture.app.inner.lock().unwrap().generation, generation);
    for _ in 0..2 {
        let context = routes::bridge(&fixture.app, "memory-context", "ses_child", None).await.unwrap().0;
        assert_eq!(context["result"], json!({"supported": false}));
    }
    assert_eq!(probes.load(Ordering::SeqCst), 1, "cache only the replacement's own capability");
    replacement.abort();
    drop(fixture);
    let _ = fs::remove_dir_all(&base);
}
