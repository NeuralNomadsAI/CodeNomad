//! Deterministic tests for `verify_session_list_batch` refresh transitions (`Git -> NonGit`
//! after `unresolved` and `has_stale` fresh re-classification).

use super::inventory::{HttpSnapshot, ReadMode, http_read};
use super::proof_batch::{BEFORE_BATCH_REFRESH, SessionListBatchError, verify_session_list_batch};
use crate::opencode::Native;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use uuid::Uuid;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockNative {
    root: PathBuf,
    project_id: String,
    sandboxes: Mutex<Vec<PathBuf>>,
    refreshes: AtomicUsize,
}

async fn fake_opencode(State(state): State<Arc<MockNative>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let sandboxes = state.sandboxes.lock().unwrap().clone();
    match (request.method().clone(), path.as_str()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| state.root.to_string_lossy().into_owned());
            Json(json!({
                "directory": requested,
                "project": {"id": state.project_id, "directory": state.root, "canonical": state.root}
            }))
            .into_response()
        }
        (Method::GET, "/api/project") => Json(json!([
            {"id": "global", "directory": state.root, "canonical": state.root, "sandboxes": []},
            {"id": state.project_id, "directory": state.root, "canonical": state.root, "sandboxes": sandboxes}
        ]))
        .into_response(),
        (Method::GET, "/api/worktree") => {
            let mut entries: Vec<Value> = Vec::with_capacity(1 + sandboxes.len());
            entries.push(json!({"directory": state.root}));
            for dir in sandboxes {
                entries.push(json!({"directory": dir}));
            }
            Json(Value::Array(entries)).into_response()
        }
        (Method::POST, "/api/worktree/refresh") => {
            state.refreshes.fetch_add(1, Ordering::Relaxed);
            Status::NO_CONTENT.into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

async fn git_run(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

struct BatchFixture {
    dir: TempDir,
    root: PathBuf,
    linked_a: PathBuf,
    linked_b: Option<PathBuf>,
    miss_dir: PathBuf,
    mock: Arc<MockNative>,
    app: Arc<crate::App>,
    ws: crate::Workspace,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for BatchFixture {
    fn drop(&mut self) {
        self.http.abort();
    }
}

impl BatchFixture {
    async fn new(label: &str, with_second_linked: bool) -> Self {
        let dir = TempDir(crate::shared::test_dir(label));
        let root = dir.0.join("repo");
        let linked_a = dir.0.join("repo-wt-a");
        let linked_b_raw = dir.0.join("repo-wt-b");
        let miss_dir = dir.0.join("plain-miss");
        let data = dir.0.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&miss_dir).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        git_run(&root, &["init", "-b", "main"]).await;
        git_run(&root, &["config", "user.name", "Test"]).await;
        git_run(&root, &["config", "user.email", "test@example.com"]).await;
        git_run(&root, &["commit", "--allow-empty", "-m", "init"]).await;
        git_run(&root, &["worktree", "add", "-b", "wt-a", linked_a.to_str().unwrap()]).await;
        let linked_b = if with_second_linked {
            git_run(&root, &["worktree", "add", "-b", "wt-b", linked_b_raw.to_str().unwrap()]).await;
            Some(dunce::canonicalize(&linked_b_raw).unwrap())
        } else {
            None
        };

        let root = dunce::canonicalize(&root).unwrap();
        let linked_a = dunce::canonicalize(&linked_a).unwrap();
        let miss_dir = dunce::canonicalize(&miss_dir).unwrap();
        let mut sandboxes = vec![linked_a.clone()];
        if let Some(b) = &linked_b {
            sandboxes.push(b.clone());
        }
        let mock = Arc::new(MockNative {
            root: root.clone(),
            project_id: "proj_owned".into(),
            sandboxes: Mutex::new(sandboxes),
            refreshes: AtomicUsize::new(0),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().fallback(any(fake_opencode)).with_state(Arc::clone(&mock));
        let http = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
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
            data.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(crate::App::new(
            auth,
            0,
            data,
            dunce::canonicalize(&dir.0).unwrap(),
            true,
            settings,
            json!({}),
            Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        let ws = crate::Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::from("opencode"),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        Self { dir, root, linked_a, linked_b, miss_dir, mock, app, ws, http }
    }
}

#[tokio::test]
async fn verify_session_list_batch_git_to_non_git_after_unresolved_handles_project_and_global() {
    let _git = crate::git::test_git_serial().await;

    // 1. Non-global project_id: Git -> NonGit transition after an unresolved miss must return
    //    ForeignProject rather than leaking pass-1 linked acceptances.
    {
        let fx = BatchFixture::new("batch-git-to-nongit-project", false).await;
        let root_s = fx.root.to_string_lossy().into_owned();
        let linked_a_s = fx.linked_a.to_string_lossy().into_owned();
        let miss_s = fx.miss_dir.to_string_lossy().into_owned();

        let warm = verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &[root_s.clone(), linked_a_s.clone()])
            .await
            .unwrap();
        assert_eq!(warm.get(&root_s), Some(&true));
        assert_eq!(warm.get(&linked_a_s), Some(&true));
        let _ = http_read(&fx.app, &fx.ws, ReadMode::Validated).await.unwrap();

        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let barrier = RefCell::new(Some((Arc::clone(&entered), Arc::clone(&release))));
        let app = Arc::clone(&fx.app);
        let ws = fx.ws.clone();
        let dirs = vec![root_s.clone(), linked_a_s.clone(), miss_s.clone()];
        let task = tokio::spawn(async move {
            BEFORE_BATCH_REFRESH
                .scope(barrier, async move { verify_session_list_batch(&app, &ws, "proj_owned", &dirs).await })
                .await
        });

        tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
        std::fs::rename(fx.root.join(".git"), fx.dir.0.join("moved-git")).unwrap();
        let non_git = http_read(&fx.app, &fx.ws, ReadMode::Fresh).await.unwrap();
        assert!(matches!(non_git.snapshot, HttpSnapshot::NonGit));
        release.notify_one();

        let result = task.await.unwrap();
        assert!(matches!(result, Err(SessionListBatchError::ForeignProject)));
    }

    // 2. Global project_id: Git -> NonGit transition after an unresolved miss must clear every
    //    linked directory (including those accepted in pass 1) while keeping fresh root check.
    {
        let fx = BatchFixture::new("batch-git-to-nongit-global", false).await;
        let root_s = fx.root.to_string_lossy().into_owned();
        let linked_a_s = fx.linked_a.to_string_lossy().into_owned();
        let miss_s = fx.miss_dir.to_string_lossy().into_owned();

        let warm = verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &[root_s.clone(), linked_a_s.clone()])
            .await
            .unwrap();
        assert_eq!(warm.get(&root_s), Some(&true));
        assert_eq!(warm.get(&linked_a_s), Some(&true));
        let _ = http_read(&fx.app, &fx.ws, ReadMode::Validated).await.unwrap();

        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let barrier = RefCell::new(Some((Arc::clone(&entered), Arc::clone(&release))));
        let app = Arc::clone(&fx.app);
        let ws = fx.ws.clone();
        let dirs = vec![root_s.clone(), linked_a_s.clone(), miss_s.clone()];
        let task = tokio::spawn(async move {
            BEFORE_BATCH_REFRESH
                .scope(barrier, async move { verify_session_list_batch(&app, &ws, "global", &dirs).await })
                .await
        });

        tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
        std::fs::rename(fx.root.join(".git"), fx.dir.0.join("moved-git")).unwrap();
        let non_git = http_read(&fx.app, &fx.ws, ReadMode::Fresh).await.unwrap();
        assert!(matches!(non_git.snapshot, HttpSnapshot::NonGit));
        release.notify_one();

        let batch = task.await.unwrap().unwrap();
        assert_eq!(batch.get(&root_s), Some(&true));
        assert_eq!(batch.get(&linked_a_s), Some(&false));
        assert_eq!(batch.get(&miss_s), Some(&false));
    }
}

#[tokio::test]
async fn verify_session_list_batch_has_stale_reclassifies_pass1_linked_dirs_against_fresh_catalogue() {
    let _git = crate::git::test_git_serial().await;

    // 1. Direct pass-2 Git branch (retry_authority remains current): linked_a was Owned in pass 1
    //    while linked_b was Stale; after fresh catalogue drops linked_a, linked_a must be false.
    {
        let fx = BatchFixture::new("batch-has-stale-direct", true).await;
        let linked_b = fx.linked_b.as_ref().unwrap().clone();
        let root_s = fx.root.to_string_lossy().into_owned();
        let linked_a_s = fx.linked_a.to_string_lossy().into_owned();
        let linked_b_s = linked_b.to_string_lossy().into_owned();

        let warm = verify_session_list_batch(
            &fx.app,
            &fx.ws,
            "proj_owned",
            &[root_s.clone(), linked_a_s.clone(), linked_b_s.clone()],
        )
        .await
        .unwrap();
        assert_eq!(warm.get(&root_s), Some(&true));
        assert_eq!(warm.get(&linked_a_s), Some(&true));
        assert_eq!(warm.get(&linked_b_s), Some(&true));
        let _ = http_read(&fx.app, &fx.ws, ReadMode::Validated).await.unwrap();

        // Make linked_b stale on disk while root and linked_a stay live for pass 1.
        std::fs::remove_file(linked_b.join(".git")).unwrap();

        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let barrier = RefCell::new(Some((Arc::clone(&entered), Arc::clone(&release))));
        let app = Arc::clone(&fx.app);
        let ws = fx.ws.clone();
        let dirs = vec![root_s.clone(), linked_a_s.clone(), linked_b_s.clone()];
        let task = tokio::spawn(async move {
            BEFORE_BATCH_REFRESH
                .scope(barrier, async move { verify_session_list_batch(&app, &ws, "proj_owned", &dirs).await })
                .await
        });

        tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
        fx.mock.sandboxes.lock().unwrap().clear();
        let fresh = http_read(&fx.app, &fx.ws, ReadMode::Fresh).await.unwrap();
        assert!(matches!(fresh.snapshot, HttpSnapshot::Git(_)));
        release.notify_one();

        let batch = task.await.unwrap().unwrap();
        assert_eq!(batch.get(&root_s), Some(&true));
        assert_eq!(batch.get(&linked_a_s), Some(&false));
        assert_eq!(batch.get(&linked_b_s), Some(&false));
    }

    // 2. Retry-on-authority-bump path (continue after Fresh changes catalogue): no pass-1
    //    acceptance residue survives across iterations.
    {
        let fx = BatchFixture::new("batch-has-stale-retry", true).await;
        let linked_b = fx.linked_b.as_ref().unwrap().clone();
        let root_s = fx.root.to_string_lossy().into_owned();
        let linked_a_s = fx.linked_a.to_string_lossy().into_owned();
        let linked_b_s = linked_b.to_string_lossy().into_owned();

        let warm = verify_session_list_batch(
            &fx.app,
            &fx.ws,
            "proj_owned",
            &[root_s.clone(), linked_a_s.clone(), linked_b_s.clone()],
        )
        .await
        .unwrap();
        assert_eq!(warm.get(&linked_a_s), Some(&true));
        let _ = http_read(&fx.app, &fx.ws, ReadMode::Validated).await.unwrap();
        let refreshes_before = fx.mock.refreshes.load(Ordering::Relaxed);

        std::fs::remove_file(linked_b.join(".git")).unwrap();
        fx.mock.sandboxes.lock().unwrap().clear();

        let batch = verify_session_list_batch(
            &fx.app,
            &fx.ws,
            "proj_owned",
            &[root_s.clone(), linked_a_s.clone(), linked_b_s.clone()],
        )
        .await
        .unwrap();
        assert!(fx.mock.refreshes.load(Ordering::Relaxed) > refreshes_before);
        assert_eq!(batch.get(&root_s), Some(&true));
        assert_eq!(batch.get(&linked_a_s), Some(&false));
        assert_eq!(batch.get(&linked_b_s), Some(&false));
    }
}

#[tokio::test]
async fn verify_session_list_batch_lists_plain_subfolders_without_a_rescan() {
    let _git = crate::git::test_git_serial().await;
    let fx = BatchFixture::new("batch-subfolders", false).await;
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let inside = fx.root.join("sub");
    let linked_inside = fx.linked_a.join("sub");
    let other_repository = fx.root.join("other");
    for folder in [&inside, &linked_inside, &other_repository] {
        std::fs::create_dir(folder).unwrap();
    }
    git_run(&other_repository, &["init"]).await;

    let checkouts = [text(&fx.root), text(&fx.linked_a)];
    verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &checkouts).await.unwrap();
    let scans = fx.mock.refreshes.load(Ordering::Relaxed);

    let plain = [text(&inside), text(&linked_inside)];
    let owned = verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &plain).await.unwrap();
    for folder in &plain {
        assert_eq!(owned.get(folder), Some(&true), "{folder}");
    }
    assert_eq!(fx.mock.refreshes.load(Ordering::Relaxed), scans, "a subfolder is not an inventory miss");

    let foreign = [text(&other_repository), text(&fx.miss_dir)];
    let owned = verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &foreign).await.unwrap();
    for folder in &foreign {
        assert_eq!(owned.get(folder), Some(&false), "{folder}");
    }
}

#[tokio::test]
async fn cold_verify_session_list_batch_skips_full_refresh_and_still_rejects_unregistered_or_foreign() {
    let _git = crate::git::test_git_serial().await;
    let fx = BatchFixture::new("batch-cold-targeted", false).await;
    let foreign = fx.dir.0.join("foreign-repo");
    std::fs::create_dir(&foreign).unwrap();
    git_run(&foreign, &["init"]).await;
    let root_s = fx.root.to_string_lossy().into_owned();
    let linked_a_s = fx.linked_a.to_string_lossy().into_owned();
    let foreign_s = foreign.to_string_lossy().into_owned();

    let miss_s = fx.miss_dir.to_string_lossy().into_owned();
    let batch = verify_session_list_batch(
        &fx.app,
        &fx.ws,
        "proj_owned",
        &[root_s.clone(), linked_a_s.clone(), foreign_s.clone(), miss_s.clone()],
    )
    .await
    .unwrap();
    assert_eq!(batch.get(&root_s), Some(&true));
    assert_eq!(batch.get(&linked_a_s), Some(&true));
    assert_eq!(batch.get(&foreign_s), Some(&false));
    assert_eq!(batch.get(&miss_s), Some(&false));
    assert_eq!(
        fx.mock.refreshes.load(Ordering::Relaxed),
        0,
        "cold small batch with registered linked checkout, foreign repo, and plain non-Git folder must not trigger POST /api/worktree/refresh"
    );

    let unreg = fx.dir.0.join("repo-wt-unreg");
    git_run(&fx.root, &["worktree", "add", "-b", "wt-unreg", unreg.to_str().unwrap()]).await;
    let unreg_s = dunce::canonicalize(&unreg).unwrap().to_string_lossy().into_owned();
    let fallback = verify_session_list_batch(&fx.app, &fx.ws, "proj_owned", &[unreg_s.clone()]).await.unwrap();
    assert_eq!(fallback.get(&unreg_s), Some(&false));
    assert!(
        fx.mock.refreshes.load(Ordering::Relaxed) >= 1,
        "unregistered same-repo worktree must fall back to a validated inventory refresh"
    );
}
