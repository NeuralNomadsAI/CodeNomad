use super::super::{CatalogueRead, catalogue_in_at};
use super::*;
use crate::{
    App, Error, Shared, Workspace,
    opencode::Native,
    worktrees::{Input, fence_test_trace::REQUEST, list, ownership::capture_directory_with_refresh, owns},
};
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::{Path as StdPath, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use uuid::Uuid;

#[path = "cache_tests/adaptive_and_shared.rs"]
mod adaptive_and_shared;
#[path = "cache_tests/authority_and_registration.rs"]
mod authority_and_registration;
#[path = "cache_tests/catalogue_and_config.rs"]
mod catalogue_and_config;
#[path = "cache_tests/http_cache_and_refresh.rs"]
mod http_cache_and_refresh;
#[path = "cache_tests/sse_and_diagnostics.rs"]
mod sse_and_diagnostics;

struct Gate {
    hold_all: AtomicBool,
    hold_once: AtomicBool,
    waiting_open: AtomicBool,
    entered: Notify,
    release: Notify,
    entries: AtomicUsize,
    armed_at: AtomicUsize,
}

impl Gate {
    fn new() -> Self {
        Self {
            hold_all: AtomicBool::new(false),
            hold_once: AtomicBool::new(false),
            waiting_open: AtomicBool::new(false),
            entered: Notify::new(),
            release: Notify::new(),
            entries: AtomicUsize::new(0),
            armed_at: AtomicUsize::new(0),
        }
    }

    fn arm(&self) {
        self.armed_at.store(self.entries.load(Ordering::SeqCst), Ordering::SeqCst);
        self.hold_once.store(false, Ordering::SeqCst);
        self.waiting_open.store(true, Ordering::SeqCst);
        self.hold_all.store(true, Ordering::SeqCst);
    }

    /// Block only the first caller that reaches `pass()`; subsequent callers proceed immediately.
    fn arm_once(&self) {
        self.armed_at.store(self.entries.load(Ordering::SeqCst), Ordering::SeqCst);
        self.hold_all.store(false, Ordering::SeqCst);
        self.waiting_open.store(true, Ordering::SeqCst);
        self.hold_once.store(true, Ordering::SeqCst);
    }

    fn open(&self) {
        self.hold_once.store(false, Ordering::SeqCst);
        self.hold_all.store(false, Ordering::SeqCst);
        self.waiting_open.store(false, Ordering::SeqCst);
        self.release.notify_waiters();
    }

    async fn pass(&self) {
        if self.hold_once.swap(false, Ordering::SeqCst) || self.hold_all.load(Ordering::SeqCst) {
            self.entries.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_waiters();
            while self.waiting_open.load(Ordering::SeqCst) {
                self.release.notified().await;
            }
        }
    }

    async fn wait_entered(&self) {
        let baseline = self.armed_at.load(Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.entries.load(Ordering::SeqCst) <= baseline {
                self.entered.notified().await;
            }
        })
        .await
        .expect("timed out waiting for gate entry");
    }
}

async fn wait_for(label: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        tokio::task::yield_now().await;
    }
}

struct FakeNative {
    root: PathBuf,
    extra: Mutex<Vec<PathBuf>>,
    discover_on_refresh: Mutex<Vec<PathBuf>>,
    invalidate_on_refresh: Mutex<Option<Shared>>,
    root_unregistered: AtomicBool,
    fail_worktree: AtomicBool,
    fail_worktree_get: AtomicBool,
    worktree_gets: AtomicUsize,
    worktree_refreshes: AtomicUsize,
    gate: Gate,
    post_get_gate: Gate,
}

async fn fake_native(State(f): State<Arc<FakeNative>>, request: Request) -> Response {
    match (request.method().clone(), request.uri().path()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
            let req_path = StdPath::new(&requested);
            let project_dir = f
                .extra
                .lock()
                .unwrap()
                .iter()
                .filter(|dir| req_path.starts_with(dir.as_path()))
                .max_by_key(|dir| dir.as_os_str().len())
                .cloned()
                .unwrap_or_else(|| f.root.clone());
            Json(json!({
                "directory": requested,
                "project": {"id": "project_cache", "directory": project_dir, "canonical": f.root}
            }))
            .into_response()
        }
        (Method::POST, "/api/worktree/refresh") => {
            f.worktree_refreshes.fetch_add(1, Ordering::SeqCst);
            f.gate.pass().await;
            if f.fail_worktree.load(Ordering::SeqCst) {
                return Status::INTERNAL_SERVER_ERROR.into_response();
            }
            f.root_unregistered.store(false, Ordering::SeqCst);
            let mut pending = f.discover_on_refresh.lock().unwrap();
            if !pending.is_empty() {
                f.extra.lock().unwrap().append(&mut pending);
            }
            if let Some(app) = f.invalidate_on_refresh.lock().unwrap().clone() {
                invalidate(&app);
            }
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, "/api/worktree") => {
            f.worktree_gets.fetch_add(1, Ordering::SeqCst);
            if f.fail_worktree.load(Ordering::SeqCst) || f.fail_worktree_get.load(Ordering::SeqCst) {
                return Status::INTERNAL_SERVER_ERROR.into_response();
            }
            let mut rows = Vec::new();
            if !f.root_unregistered.load(Ordering::SeqCst) {
                rows.push(json!({"directory": f.root}));
            }
            for dir in f.extra.lock().unwrap().iter() {
                rows.push(json!({"directory": dir}));
            }
            // Capture rows before passing `post_get_gate` so tests can mutate `extra` after a
            // flight has already observed the older snapshot.
            f.post_get_gate.pass().await;
            Json(json!(rows)).into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Harness {
    _dir: TempDir,
    root: PathBuf,
    native: Arc<FakeNative>,
    app: Shared,
    id: Uuid,
    ws: Workspace,
    events: Arc<crate::events::Sub>,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.http.abort();
    }
}

async fn git_ok(path: &StdPath, args: &[&str]) {
    let out = crate::git::command(path, args).output().await.unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

impl Harness {
    async fn new(label: &str) -> Self {
        let dir = TempDir(crate::shared::test_dir(label));
        let root = dir.0.join("repo");
        std::fs::create_dir(&root).unwrap();
        git_ok(&root, &["init", "--quiet"]).await;
        git_ok(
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
                "init",
            ],
        )
        .await;
        let native_state = Arc::new(FakeNative {
            root: root.clone(),
            extra: Mutex::new(Vec::new()),
            discover_on_refresh: Mutex::new(Vec::new()),
            invalidate_on_refresh: Mutex::new(None),
            root_unregistered: AtomicBool::new(false),
            fail_worktree: AtomicBool::new(false),
            fail_worktree_get: AtomicBool::new(false),
            worktree_gets: AtomicUsize::new(0),
            worktree_refreshes: AtomicUsize::new(0),
            gate: Gate::new(),
            post_get_gate: Gate::new(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(listener.local_addr().unwrap());
        let state_for_srv = Arc::clone(&native_state);
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(state_for_srv)).await.unwrap()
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
            dir.0.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.0.clone(),
            dir.0.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let events = app.events.subscribe();
        let id = Uuid::new_v4();
        let canon_root = dunce::canonicalize(&root).unwrap();
        let ws = Workspace {
            id,
            request_id: None,
            path: canon_root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": canon_root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        Self { _dir: dir, root: canon_root, native: native_state, app, id, ws, events, http }
    }

    async fn add_linked(&self, name: &str) -> PathBuf {
        let linked = self._dir.0.join(name);
        git_ok(&self.root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
        let canon = dunce::canonicalize(&linked).unwrap();
        self.native.extra.lock().unwrap().push(canon.clone());
        canon
    }

    async fn list_json(&self, fresh: Option<&str>) -> Value {
        let res = list(
            State(self.app.clone()),
            Path(self.id.to_string()),
            Ok(Query(Input { fresh: fresh.map(str::to_owned) })),
        )
        .await
        .unwrap();
        assert_eq!(res.status(), Status::OK);
        let bytes = axum::body::to_bytes(res.into_body(), 128 * 1024).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn drain_worktrees_changed(&mut self) -> usize {
        let mut count = 0;
        while let crate::events::Next::Frame(text) = self.app.events.pop(&self.events) {
            if let Ok(ev) = serde_json::from_str::<Value>(&text)
                && ev["type"] == "workspace.worktreesChanged"
            {
                count += 1;
            }
        }
        count
    }

    fn gets(&self) -> usize {
        self.native.worktree_gets.load(Ordering::SeqCst)
    }

    fn refreshes(&self) -> usize {
        self.native.worktree_refreshes.load(Ordering::SeqCst)
    }
}

async fn measured_catalogue(h: &Harness) -> Result<(Catalogue, usize, Duration), Error> {
    let trace = Arc::new(Mutex::new(Vec::new()));
    let endpoint = h.app.native.endpoint().unwrap();
    let started = Instant::now();
    let result = REQUEST
        .scope(
            ("catalogue", trace.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await?;
    let elapsed = started.elapsed();
    let probes = trace.lock().unwrap().iter().filter(|line| *line == "catalogue git command rev-parse").count();
    Ok((result, probes, elapsed))
}
