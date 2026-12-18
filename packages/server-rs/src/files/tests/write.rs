use super::super::{Input, MAX, Save, links, preview, put, routes, version, watch};
use crate::{Shared, Workspace};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[tokio::test]
async fn put_files_content_accepts_32mib_escaped_body_and_returns_409_on_missing_or_file_parent() {
    use std::sync::Arc;
    let dir = crate::shared::test_dir("files-write-parity");
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("project");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root_dir.clone(),
        root_dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
    ));
    let ws_id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: ws_id,
        request_id: None,
        path: ws_dir.clone(),
        name: Some("project".into()),
        status: "running",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": ws_dir }),
        temporary: None,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, routes().with_state(app)).await;
    });
    let client = reqwest::Client::new();
    let base = format!("http://{addr}/api/workspaces/{ws_id}/files");

    // 1. A <= 5 MiB UTF-8 file whose JSON-escaped body exceeds the old 8 MiB limit (~12 MiB) succeeds.
    let escaped_heavy = "\u{0001}".repeat(2_000_000);
    let payload = serde_json::to_vec(&json!({ "contents": escaped_heavy })).unwrap();
    assert!(payload.len() > 8 * 1024 * 1024 && payload.len() < 32 * 1024 * 1024);
    let saved = client
        .put(format!("{base}/content?path=escaped.txt"))
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(payload)
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), Status::NO_CONTENT);
    assert_eq!(
        saved.headers().get(axum::http::header::ETAG).unwrap().to_str().unwrap(),
        version(escaped_heavy.as_bytes())
    );
    assert_eq!(std::fs::read(ws_dir.join("escaped.txt")).unwrap(), escaped_heavy.as_bytes());

    // 2. Deleting the parent directory or replacing it with a regular file returns 409 on conditional PUT.
    let sub = ws_dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("note.txt"), "v1").unwrap();
    let preview_body: Value =
        client.get(format!("{base}/preview?path=sub/note.txt")).send().await.unwrap().json().await.unwrap();
    let v1 = preview_body["version"].as_str().unwrap().to_owned();

    std::fs::remove_dir_all(&sub).unwrap();
    let deleted_parent = client
        .put(format!("{base}/content?path=sub/note.txt"))
        .json(&json!({ "contents": "v2", "expectedVersion": v1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(deleted_parent.status(), Status::CONFLICT);
    assert_eq!(deleted_parent.json::<Value>().await.unwrap(), json!({ "error": "File changed on disk" }));

    std::fs::write(&sub, "now-a-file").unwrap();
    let file_parent = client
        .put(format!("{base}/content?path=sub/note.txt"))
        .json(&json!({ "contents": "v2", "expectedVersion": v1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(file_parent.status(), Status::CONFLICT);
    assert_eq!(file_parent.json::<Value>().await.unwrap(), json!({ "error": "File changed on disk" }));

    // 3. Invalid version selectors return 400.
    let blank_if_match = client
        .put(format!("{base}/content?path=escaped.txt"))
        .header(axum::http::header::IF_MATCH, "   ")
        .json(&json!({ "contents": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(blank_if_match.status(), Status::BAD_REQUEST);

    let empty_expected = client
        .put(format!("{base}/content?path=escaped.txt"))
        .json(&json!({ "contents": "x", "expectedVersion": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_expected.status(), Status::BAD_REQUEST);

    let dup_if_match = client
        .put(format!("{base}/content?path=escaped.txt"))
        .header(axum::http::header::IF_MATCH, &v1)
        .header(axum::http::header::IF_MATCH, &v1)
        .json(&json!({ "contents": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_if_match.status(), Status::BAD_REQUEST);

    let conflicting = client
        .put(format!("{base}/content?path=escaped.txt"))
        .header(axum::http::header::IF_MATCH, &v1)
        .json(&json!({ "contents": "x", "expectedVersion": v1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflicting.status(), Status::BAD_REQUEST);

    server.abort();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn preview_stats_first_rejects_oversized_and_directory_and_reads_via_spawn_blocking() {
    use std::sync::Arc;
    let dir = crate::shared::test_dir("files-m11-preview");
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("project");
    let folder = ws_dir.join("sub");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(ws_dir.join("hello.txt"), "hello world\n").unwrap();
    // Sparse-friendly oversized file (> 5 MiB) rejected at stat before reading.
    let big = std::fs::File::create(ws_dir.join("oversized.bin")).unwrap();
    big.set_len(MAX as u64 + 1).unwrap();
    drop(big);

    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root_dir.clone(),
        root_dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
    ));
    let id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: ws_dir.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": ws_dir }),
        temporary: None,
    });

    let resp = preview(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("hello.txt".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), Status::OK);
    let etag = resp.headers().get(axum::http::header::ETAG).unwrap().to_str().unwrap().to_owned();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["version"], etag);
    assert_eq!(STANDARD.decode(body["contents"].as_str().unwrap()).unwrap(), b"hello world\n");

    let too_large = preview(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("oversized.bin".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap_err();
    assert_eq!(too_large.0, Status::BAD_REQUEST);
    assert_eq!(too_large.1.0["error"], "Selected file is too large to attach");

    let dir_err = preview(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("sub".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap_err();
    assert_eq!(dir_err.0, Status::BAD_REQUEST);
    assert_eq!(dir_err.1.0["error"], "Selected path is not a file");

    assert_eq!(
        links::read_lenient_async(ws_dir.clone(), "hello.txt".into(), MAX).await.unwrap().unwrap(),
        b"hello world\n"
    );
    assert_eq!(links::read_lenient_async(ws_dir.clone(), "sub".into(), MAX).await.unwrap(), None);
    assert_eq!(
        links::read_lenient_async(ws_dir.clone(), "oversized.bin".into(), MAX).await.unwrap_err().1.0["error"],
        "Selected file is too large to attach"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn put_emits_files_changed_for_unwatched_subdirectory() {
    use axum::{Router, extract::Request, http::Method, routing::any};
    use std::sync::Arc;

    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("files-put-emit");
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("repo");
    let linked_dir = root_dir.join("wt-feature");
    std::fs::create_dir_all(ws_dir.join("unwatched").join("nested")).unwrap();
    std::fs::write(ws_dir.join("root.txt"), "r1\n").unwrap();
    std::fs::write(ws_dir.join("unwatched").join("nested").join("note.txt"), "v1\n").unwrap();

    let git = |cwd: &Path, args: &[&str]| {
        let cwd = cwd.to_path_buf();
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        async move {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = crate::git::command(&cwd, &refs).output().await.unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
    };
    git(&ws_dir, &["init", "-b", "main"]).await;
    git(&ws_dir, &["config", "user.email", "test@example.com"]).await;
    git(&ws_dir, &["config", "user.name", "Test"]).await;
    git(&ws_dir, &["add", "."]).await;
    git(&ws_dir, &["commit", "-m", "init"]).await;
    git(&ws_dir, &["worktree", "add", "-b", "feature", linked_dir.to_str().unwrap()]).await;
    let linked_dir = dunce::canonicalize(&linked_dir).unwrap();
    std::fs::create_dir_all(linked_dir.join("sub")).unwrap();
    std::fs::write(linked_dir.join("sub").join("wt.txt"), "w1\n").unwrap();

    #[derive(Clone)]
    struct NativeFixture {
        repo: PathBuf,
        linked: PathBuf,
    }
    async fn fake_native(State(f): State<NativeFixture>, req: Request) -> Response {
        match (req.method().clone(), req.uri().path()) {
            (Method::GET, "/api/location") => Json(json!({
                "directory": f.repo,
                "project": { "id": "prj_put_wt", "directory": f.repo, "canonical": f.repo }
            }))
            .into_response(),
            (Method::GET, "/api/worktree") => {
                Json(json!([{ "directory": f.repo }, { "directory": f.linked }])).into_response()
            }
            (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
            _ => Status::NOT_FOUND.into_response(),
        }
    }
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_fixture = NativeFixture { repo: ws_dir.clone(), linked: linked_dir.clone() };
    let native_server = tokio::spawn(async move {
        let router = Router::new().fallback(any(fake_native)).with_state(native_fixture);
        let _ = axum::serve(native_listener, router).await;
    });

    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root_dir.clone(),
        root_dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(native_addr),
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
    ));
    let ws_id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: ws_id,
        request_id: None,
        path: ws_dir.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": ws_dir }),
        temporary: None,
    });

    let linked_slug = crate::worktrees::linked::http_read(
        &app,
        &app.workspace(&ws_id.to_string()).unwrap(),
        crate::worktrees::linked::ReadMode::Fresh,
    )
    .await
    .unwrap()
    .snapshot
    .catalogue()
    .unwrap()
    .by_directory(linked_dir.to_str().unwrap())
    .unwrap()
    .slug
    .clone();

    let sub = app.events.subscribe();
    let drain_changes = |app: &Shared, sub: &crate::events::Sub| -> Vec<Value> {
        let mut out = Vec::new();
        while let crate::events::Next::Frame(frame) = app.events.pop(sub) {
            if let Ok(event) = serde_json::from_str::<Value>(&frame)
                && event["type"] == "workspace.filesChanged"
                && event["workspaceId"] == ws_id.to_string()
            {
                out.push(event["changes"].clone());
            }
        }
        out
    };

    // 1. Root-level save emits path "." for the workspace root.
    let resp = put(
        State(app.clone()),
        Route(ws_id.to_string()),
        Query(Input { path: Some("root.txt".into()), directory: None, worktree: None }),
        HeaderMap::new(),
        Json(Save { contents: "r2\n".into(), expected_version: None }),
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), Status::NO_CONTENT);
    assert_eq!(drain_changes(&app, &sub), vec![json!([{"directory": ws_dir, "path": "."}])]);

    // 2. Unwatched nested subdirectory save emits its parent relative path.
    let resp = put(
        State(app.clone()),
        Route(ws_id.to_string()),
        Query(Input { path: Some("unwatched/nested/note.txt".into()), directory: None, worktree: None }),
        HeaderMap::new(),
        Json(Save { contents: "v2\n".into(), expected_version: None }),
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), Status::NO_CONTENT);
    assert_eq!(drain_changes(&app, &sub), vec![json!([{"directory": ws_dir, "path": "unwatched/nested"}])]);

    // 3. Linked-worktree save emits workspace.filesChanged targeting the linked checkout dir.
    let resp = put(
        State(app.clone()),
        Route(ws_id.to_string()),
        Query(Input { path: Some("sub/wt.txt".into()), directory: None, worktree: Some(linked_slug) }),
        HeaderMap::new(),
        Json(Save { contents: "w2\n".into(), expected_version: None }),
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), Status::NO_CONTENT);
    assert_eq!(drain_changes(&app, &sub), vec![json!([{"directory": linked_dir, "path": "sub"}])]);

    // 4. Failed puts (version conflict or invalid path) must not emit workspace.filesChanged.
    let conflict = put(
        State(app.clone()),
        Route(ws_id.to_string()),
        Query(Input { path: Some("root.txt".into()), directory: None, worktree: None }),
        HeaderMap::new(),
        Json(Save { contents: "r3\n".into(), expected_version: Some("stale-version".into()) }),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.0, Status::CONFLICT);
    let invalid_req = put(
        State(app.clone()),
        Route(ws_id.to_string()),
        Query(Input { path: Some("../outside.txt".into()), directory: None, worktree: None }),
        HeaderMap::new(),
        Json(Save { contents: "bad\n".into(), expected_version: None }),
    )
    .await
    .unwrap_err();
    assert_eq!(invalid_req.0, Status::BAD_REQUEST);
    assert!(drain_changes(&app, &sub).is_empty(), "failed puts must never emit workspace.filesChanged");

    native_server.abort();
    let _ = std::fs::remove_dir_all(dir);
}
