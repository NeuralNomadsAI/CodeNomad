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
            Json(json!({
                "directory": requested,
                "project": {"id": "project_cache", "directory": f.root, "canonical": f.root}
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

#[tokio::test]
async fn many_siblings_use_filesystem_identity_and_configured_roots_use_git() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("many-sibling-layouts").await;
    for i in 0..32 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 33);
    assert_eq!(probes, 1, "only the opened checkout may use rev-parse");
    eprintln!("32 linked worktrees: registered catalogue {elapsed:?}; {probes} rev-parse");

    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    let configured = h._dir.0.join("sibling-0");
    git_ok(&configured, &["config", "--worktree", "fixture.local", "true"]).await;
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 33);
    assert_eq!(probes, 2, "only the opened and specially configured checkouts may use rev-parse");
    eprintln!("32 linked worktrees, one config.worktree: registered catalogue {elapsed:?}; {probes} rev-parse");

    let root = h.root.to_str().unwrap();
    git_ok(&h.root, &["config", "--worktree", "core.worktree", root]).await;
    let (_, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 33, "core.worktree requires Git's effective root for every candidate");
    git_ok(&h.root, &["config", "--worktree", "--unset", "core.worktree"]).await;

    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", "unused-config"]).await;
    let (_, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 33, "a conditional include requires a proof in each checkout's context");
    eprintln!("32 linked worktrees with conditional include: registered catalogue {elapsed:?}; {probes} rev-parse");

    git_ok(&h.root, &["config", "--unset", "includeIf.gitdir:nowhere.path"]).await;
    std::fs::remove_file(configured.join(".git")).unwrap();
    let (catalogue, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 32, "a disappeared Git layout is omitted");
    assert_eq!(probes, 1);
}

#[tokio::test]
#[ignore = "manual timing on a 204-checkout repository"]
async fn catalogue_scaling_204() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("catalogue-scaling").await;
    for i in 0..203 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    for i in 0..2 {
        git_ok(&h._dir.0.join(format!("sibling-{i}")), &["config", "--worktree", "fixture.local", "true"]).await;
    }
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 204);
    eprintln!("204 checkouts, two config.worktree files: registered catalogue {elapsed:?}; {probes} rev-parse");
    assert_eq!(probes, 3);
}

#[tokio::test]
async fn registered_capture_does_not_wait_for_discovery_and_preserves_inventory_errors() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("registered-capture").await;
    let sibling = h.add_linked("sibling").await;
    h.native.gate.arm();
    let (app, ws) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move { http_read(&app, &ws, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;

    let proof =
        tokio::time::timeout(Duration::from_secs(10), capture_directory_with_refresh(&h.app, &h.ws, &sibling, true))
            .await
            .expect("registered ownership must finish while refresh is held")
            .unwrap()
            .unwrap();
    assert!(proof.live(&sibling));
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);
    h.native.gate.open();
    discovery.await.unwrap().unwrap();

    invalidate(&h.app);
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    let failure = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.err().unwrap();
    assert_eq!(failure.0, Status::BAD_GATEWAY);
    assert_eq!(h.refreshes(), 1, "a failed registration read must not start discovery");
    let foreign = h.root.parent().unwrap().join("foreign");
    std::fs::create_dir(&foreign).unwrap();
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &foreign, true).await.unwrap().is_none());
}

#[tokio::test]
async fn missing_root_registration_retries_through_discovery() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("root-not-registered").await;
    let sibling = h.add_linked("sibling").await;
    h.native.root_unregistered.store(true, Ordering::SeqCst);
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    assert!(proof.live(&sibling) && proof.current(&h.app));
    assert_eq!(h.gets(), 2);
    assert_eq!(h.refreshes(), 1);
}

#[tokio::test]
async fn locked_worktree_is_not_offered_for_removal() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("locked-inventory").await;
    let linked = h.add_linked("locked").await;
    git_ok(&h.root, &["worktree", "lock", "--reason", "in use", linked.to_str().unwrap()]).await;
    let inventory = h.list_json(Some("true")).await;
    let tree = &inventory["worktrees"][1];
    assert_eq!(tree["registeredDirectory"], json!(linked));
    assert_eq!(tree["removable"], false);
}

#[tokio::test]
async fn fresh_inventory_restores_event_ownership_after_linked_config_change() {
    use crate::worktrees::{EventOwnership, event_ownership};

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-linked-config").await;
    let linked = h.add_linked("sibling").await;
    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let event = || event_ownership(&h.app, &h.ws, &endpoint, linked.to_str().unwrap());
    assert_eq!(event().await, EventOwnership::Owned);

    git_ok(&linked, &["config", "--worktree", "fixture.local", "true"]).await;
    let fresh = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap().snapshot.catalogue().unwrap();
    assert!(fresh.by_directory(linked.to_str().unwrap()).is_some());
    assert_eq!(event().await, EventOwnership::Owned);
}

#[tokio::test]
async fn discovery_revokes_issued_authority_when_checkout_is_still_on_disk() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("revoke-registered-proof").await;
    let sibling = h.add_linked("sibling").await;
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    assert!(proof.current(&h.app));
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.current(&h.app), "the first discovery agrees with registered authority");
    h.native.extra.lock().unwrap().clear();
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.live(&sibling));
    assert!(!proof.current(&h.app));
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &sibling, false).await.unwrap().is_none());
}

#[tokio::test]
async fn delayed_discovery_cannot_republish_an_older_registration() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("overtaken-discovery").await;
    h.add_linked("sibling").await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let barrier = std::cell::RefCell::new(Some((entered.clone(), release.clone())));
    let (a, w) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move {
        AFTER_NATIVE_LIST.scope(barrier, async { http_read(&a, &w, ReadMode::Fresh).await }).await
    });
    tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
    h.native.extra.lock().unwrap().clear();
    let newest = http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(newest.snapshot.catalogue().unwrap().trees.len(), 1);
    release.notify_one();
    let settled = discovery.await.unwrap().unwrap();
    assert_eq!(settled.snapshot.catalogue().unwrap().trees.len(), 1);
    let cached = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(cached.snapshot.catalogue().unwrap().trees.len(), 1);
}

#[tokio::test]
async fn evicting_a_catalogue_does_not_revoke_an_unchanged_authority() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("authority-after-eviction").await;
    let sibling = h.add_linked("sibling").await;
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    h.app.linked_events.lock().unwrap().http_entries.remove(&(h.id, HttpLane::Registered));
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.current(&h.app));
}

#[tokio::test]
async fn shared_config_changed_during_registered_scan_rejects_publication() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("registered-config-race").await;
    h.add_linked("sibling").await;
    h.native.post_get_gate.arm_once();
    let (app, ws) = (h.app.clone(), h.ws.clone());
    let read = tokio::spawn(async move { http_read(&app, &ws, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    git_ok(&h.root, &["config", "fixture.changed", "true"]).await;
    h.native.post_get_gate.open();
    let error = read.await.unwrap().err().unwrap();
    assert_eq!(error.1.0["error"], super::super::CONFIG_CHANGED_ERROR);
}

#[tokio::test]
async fn http_cache_hits_within_ttl_and_lazy_refreshes_after_expiry() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-ttl").await;

    // Cold GET /worktrees populates the 10 s cache once.
    let first = h.list_json(None).await;
    assert_eq!(first["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.gets(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.drain_worktrees_changed(), 0);

    // Subsequent Cached, Validated, and git::repo reads inside the 10 s TTL hit cache (0 new scans).
    let second = h.list_json(None).await;
    assert_eq!(second, first);
    let _ = crate::git::repo(&h.app, &h.id.to_string(), "root").await.unwrap();
    let hit = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert!(hit.from_cache);
    assert_eq!(h.gets(), 1);
    assert_eq!(h.refreshes(), 1);

    // Add a linked worktree and expire the 10 s TTL.
    let _linked = h.add_linked("wt-after-ttl").await;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));

    // Hold the background refresh to prove Cached returns immediately while Validated waits.
    h.native.gate.arm();
    let stale_display = h.list_json(None).await;
    assert_eq!(stale_display["worktrees"].as_array().unwrap().len(), 1);
    h.native.gate.wait_entered().await;
    assert_eq!(h.refreshes(), 2, "expired Cached read starts one background refresh");

    let app_for_val = h.app.clone();
    let ws_for_val = h.ws.clone();
    let validated = tokio::spawn(async move { http_read(&app_for_val, &ws_for_val, ReadMode::Validated).await });
    wait_for("Validated join", || h.app.linked_events.lock().unwrap().test_joins > 0).await;
    assert!(!validated.is_finished(), "Validated must wait for the in-flight refresh, not return expired data");

    h.native.gate.open();
    let val_res = validated.await.unwrap().unwrap();
    assert_eq!(val_res.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), 2, "Validated joined the background refresh without spawning a duplicate scan");
    assert_eq!(h.drain_worktrees_changed(), 1, "changed snapshot emits workspace.worktreesChanged once");

    // An explicit ?fresh=true that sees the same snapshot must NOT re-emit workspace.worktreesChanged.
    let fresh = h.list_json(Some("true")).await;
    assert_eq!(fresh["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(h.gets(), 3);
    assert_eq!(h.drain_worktrees_changed(), 0, "unchanged scan must not cause an SSE reload loop");
}

#[tokio::test]
async fn lazy_invalidation_keeps_display_snapshot_while_blocking_invalidation_waits() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-lazy-blocking").await;

    let initial = h.list_json(None).await;
    assert_eq!(initial["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.gets(), 1);

    // Lazy invalidation (`worktree.updated`): Cached returns the retained snapshot immediately
    // while triggering one background scan.
    let _wt1 = h.add_linked("wt-lazy").await;
    invalidate(&h.app);
    h.native.gate.arm();
    let cached_after_lazy = h.list_json(None).await;
    assert_eq!(cached_after_lazy["worktrees"].as_array().unwrap().len(), 1);
    h.native.gate.wait_entered().await;
    h.native.gate.open();
    // Wait for background scan to settle via Validated.
    let after_lazy = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(after_lazy.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.drain_worktrees_changed(), 1);

    // Blocking invalidation (`create`/`remove`/`place`/`git-init`): even Cached waits for the
    // post-mutation scan instead of returning the pre-mutation display snapshot.
    let _wt2 = h.add_linked("wt-blocking").await;
    invalidate_blocking(&h.app);
    h.native.gate.arm();
    let app_clone = h.app.clone();
    let id_str = h.id.to_string();
    let blocked_cached = tokio::spawn(async move {
        let res = list(State(app_clone), Path(id_str), Ok(Query(Input { fresh: None }))).await.unwrap();
        let bytes = axum::body::to_bytes(res.into_body(), 128 * 1024).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    h.native.gate.wait_entered().await;
    assert!(!blocked_cached.is_finished(), "blocking invalidation must hold even Cached display reads");
    h.native.gate.open();
    let post_mutation = blocked_cached.await.unwrap();
    assert_eq!(post_mutation["worktrees"].as_array().unwrap().len(), 3);
    assert_eq!(h.drain_worktrees_changed(), 1);
}

#[tokio::test]
async fn coalesces_concurrent_reads_fences_invalidated_flight_and_respects_forget() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-coalesce-fence").await;

    // 1. Concurrent cold reads deterministically enter Step::Join and share one native scan.
    h.native.gate.arm();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let r1 = tokio::spawn(async move { http_list(&a1, &w1, ReadMode::Cached).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let r2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    let r3 = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Validated).await });
    wait_for("concurrent Join count", || h.app.linked_events.lock().unwrap().test_joins >= 2).await;
    h.native.gate.open();
    assert!(r1.await.unwrap().is_ok());
    assert!(r2.await.unwrap().is_ok());
    assert!(r3.await.unwrap().is_ok());
    assert_eq!(h.gets(), 1, "concurrent cold reads must share one scan");

    // 2. An invalidation mid-flight puts a late reader into Step::WaitPrevious and serializes
    //    one trailing validated scan after the overtaken flight completes.
    h.native.gate.arm();
    let (af, wf) = (h.app.clone(), h.ws.clone());
    let fresh_task = tokio::spawn(async move { http_list(&af, &wf, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let _wt = h.add_linked("wt-midflight").await;
    invalidate_blocking(&h.app);
    let (aw, ww) = (h.app.clone(), h.ws.clone());
    let wait_prev_task = tokio::spawn(async move { http_read(&aw, &ww, ReadMode::Validated).await });
    wait_for("WaitPrevious count", || h.app.linked_events.lock().unwrap().test_wait_previous >= 1).await;
    h.native.gate.open();
    let fresh_snap = fresh_task.await.unwrap().unwrap();
    let waited_snap = wait_prev_task.await.unwrap().unwrap();
    assert_eq!(fresh_snap.catalogue().unwrap().trees.len(), 2, "must not return the overtaken pre-invalidation scan");
    assert_eq!(waited_snap.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), 3, "initial + overtaken + trailing validated scan");

    // 3. Aborting the inline leader clears `loading` via HttpFlightGuard so a joined follower
    //    recovers and completes the scan on its own.
    let joins_before_abort = h.app.linked_events.lock().unwrap().test_joins;
    h.native.gate.arm();
    let (al, wl) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&al, &wl, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (aj, wj) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&aj, &wj, ReadMode::Fresh).await });
    wait_for("follower Join before abort", || h.app.linked_events.lock().unwrap().test_joins > joins_before_abort)
        .await;
    leader.abort();
    let _ = leader.await;
    h.native.gate.open();
    let recovered = follower.await.unwrap().unwrap();
    assert_eq!(recovered.snapshot.catalogue().unwrap().trees.len(), 2);

    // 4. forget() while a scan is in flight prevents post-disposal publication.
    h.native.gate.arm();
    let (ad, wd) = (h.app.clone(), h.ws.clone());
    let disposed_task = tokio::spawn(async move { http_list(&ad, &wd, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    h.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h.id);
    forget(&h.app, h.id);
    h.native.gate.open();
    let err = match disposed_task.await.unwrap() {
        Err(err) => err,
        Ok(_) => panic!("disposed workspace read must fail"),
    };
    assert_eq!(err.0, Status::NOT_FOUND);
    assert!(!h.app.linked_events.lock().unwrap().http_entries.contains_key(&(h.id, HttpLane::Discovery)));
}

#[tokio::test]
async fn backoff_retains_last_display_snapshot_and_sse_cache_stays_isolated() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-backoff-sse").await;

    // Seed HTTP cache and verify SSE cache stays empty (strict separation).
    let first = h.list_json(None).await;
    assert_eq!(first["worktrees"].as_array().unwrap().len(), 1);
    assert!(
        !h.app.linked_events.lock().unwrap().sse_entries.contains_key(&h.id),
        "HTTP scans must never populate the non-refresh SSE cache"
    );

    // Seed SSE cache independently (no /api/worktree/refresh call).
    let refreshes_before_sse = h.refreshes();
    let sse = event_catalogue(&h.app, &h.ws).await.expect("SSE catalogue");
    assert_eq!(sse.trees.len(), 1);
    assert_eq!(h.refreshes(), refreshes_before_sse, "SSE scan must never call /api/worktree/refresh");

    // Expire HTTP cache and make native fail: Cached retains the last good snapshot with 10 s backoff.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    let retained = h.list_json(None).await;
    assert_eq!(retained, first);
    // Validated joins or sees the failure and sets retry_at backoff.
    let val_err = http_read(&h.app, &h.ws, ReadMode::Validated).await;
    assert!(val_err.is_err());
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.http_entries.get(&(h.id, HttpLane::Discovery)).expect("retained display entry");
        assert!(entry.loading.is_none());
        assert!(entry.retry_at.is_some(), "failed scan must arm 10 s backoff");
    }
    let refreshes_after_fail = h.refreshes();
    // Cached inside the 10 s backoff window returns the last good snapshot without starting a flight.
    let retained_again = h.list_json(None).await;
    assert_eq!(retained_again, first);
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|e| e.loading.is_none()),
        "Cached inside backoff must not spawn a background flight"
    );
    assert_eq!(h.refreshes(), refreshes_after_fail, "Cached must respect the 10 s failure retry backoff");

    // Advance past backoff and recover with a new worktree -> also invalidates SSE cache.
    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let _wt = h.add_linked("wt-recovered").await;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let recovered = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(recovered.snapshot.catalogue().unwrap().trees.len(), 2);
    assert!(
        !h.app.linked_events.lock().unwrap().sse_entries.contains_key(&h.id),
        "HTTP snapshot change must invalidate the stale SSE entry"
    );

    // Cold HTTP/SSE race with empty HTTP cache: an in-flight SSE scan that captured 2 worktrees
    // before the first HTTP scan publishes 3 worktrees (with no prior HTTP snapshot to trigger
    // `http_changed`) must be revoked via the cold-loading SSE branch and never publish stale data.
    forget(&h.app, h.id);
    h.native.post_get_gate.arm_once();
    let (as_sse, ws_sse) = (h.app.clone(), h.ws.clone());
    let sse_task = tokio::spawn(async move { event_catalogue(&as_sse, &ws_sse).await });
    h.native.post_get_gate.wait_entered().await;
    let _wt_cold = h.add_linked("wt-cold-http-sse").await;
    let fresh_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(fresh_http.snapshot.catalogue().unwrap().trees.len(), 3);
    h.native.post_get_gate.open();
    let sse_after = sse_task.await.unwrap().expect("SSE catalogue retries after HTTP revocation");
    assert_eq!(
        sse_after.trees.len(),
        3,
        "revoked cold SSE flight must not return or publish the stale 2-worktree snapshot"
    );
}

#[tokio::test]
async fn refreshed_on_miss_is_atomic_and_passive_refresh_retries_after_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-miss-passive").await;
    let linked = h.add_linked("wt-live").await;
    let foreign1 = h._dir.0.join("foreign-1");
    let foreign2 = h._dir.0.join("foreign-2");
    std::fs::create_dir(&foreign1).unwrap();
    std::fs::create_dir(&foreign2).unwrap();

    // Warm HTTP cache with root + linked.
    assert!(owns(&h.app, &h.ws, linked.to_str().unwrap()).await);
    assert_eq!(h.gets(), 1);
    let warm = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert!(warm.from_cache && !warm.refreshed_on_miss);
    let obs_gen = warm.generation;

    // 1. A RefreshOnMiss joining an in-flight ordinary Validated scan marks `refreshed_on_miss`
    //    atomically on publication, and concurrent RefreshOnMiss calls share one scan.
    let joins_before = h.app.linked_events.lock().unwrap().test_joins;
    h.native.gate.arm();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let m1 = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let m2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::RefreshOnMiss(obs_gen)).await });
    wait_for("RefreshOnMiss joining ordinary scan", || h.app.linked_events.lock().unwrap().test_joins > joins_before)
        .await;
    h.native.gate.open();
    let r1 = m1.await.unwrap().unwrap();
    let r2 = m2.await.unwrap().unwrap();
    assert_eq!(h.gets(), 2, "RefreshOnMiss joining an ordinary scan must share that scan");
    assert!(r1.refreshed_on_miss && r2.refreshed_on_miss);
    assert_eq!(r1.generation, r2.generation);
    assert_ne!(r1.generation, obs_gen);

    // Subsequent RefreshOnMiss with either the old or new generation must NOT scan again.
    let r3 = http_read(&h.app, &h.ws, ReadMode::RefreshOnMiss(obs_gen)).await.unwrap();
    assert!(r3.from_cache && r3.refreshed_on_miss);
    assert!(!owns(&h.app, &h.ws, foreign1.to_str().unwrap()).await);
    assert!(!owns(&h.app, &h.ws, foreign2.to_str().unwrap()).await);
    assert_eq!(h.gets(), 2, "repeated misses inside one TTL must not repeat scans");

    // 2. Passive refresh invalidated mid-flight AFTER capturing the older 2-worktree snapshot
    //    must discard the stale 2-worktree response and automatically run a follow-up scan
    //    that publishes 3 worktrees with no new caller.
    let gets_before_passive = h.gets();
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.post_get_gate.arm_once();
    let stale_display = h.list_json(None).await;
    assert_eq!(stale_display["worktrees"].as_array().unwrap().len(), 2);
    h.native.post_get_gate.wait_entered().await;
    let _wt3 = h.add_linked("wt-passive-retry").await;
    invalidate(&h.app);
    h.native.post_get_gate.open();
    // Wait for the background follow-up scan to publish the 3-worktree snapshot with no caller.
    // Acquire `app.inner` before `app.linked_events` so observing the published snapshot also
    // orders strictly after `finish_http_scan`'s `workspace.worktreesChanged` emission.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ready = {
            let _workspaces = h.app.inner.lock().unwrap();
            let cache = h.app.linked_events.lock().unwrap();
            cache.http_entries.get(&(h.id, HttpLane::Discovery)).is_some_and(|e| {
                e.loading.is_none()
                    && !e.expired
                    && matches!(&e.value, Some(HttpSnapshot::Git(cat)) if cat.trees.len() == 3)
            })
        };
        if ready {
            break;
        }
        assert!(Instant::now() < deadline, "passive refresh did not follow up after mid-flight invalidation");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.gets(), gets_before_passive + 2, "must execute both the overtaken scan and the follow-up scan");
    assert_eq!(h.drain_worktrees_changed(), 1);

    // 3. Local live() check detects removed checkout AND invalid HEAD on the opened root even
    //    while the 10 s cache entry is still warm.
    std::fs::remove_file(linked.join(".git")).unwrap();
    assert!(!owns(&h.app, &h.ws, linked.to_str().unwrap()).await);

    // Corrupting HEAD on the root causes `Step::VerifyRoot` in `http_read(Validated)` to reject
    // the warm cached Git snapshot immediately (without manual invalidation), and replacing `.git`
    // with an incomplete directory leaves strict `resolve_checked` on an internal subfolder
    // returning `Err(())` (unverifiable) through the cached `NonGit` path rather than `Ok(None)`.
    let inside = h.ws.path.join("inside-sub");
    std::fs::create_dir(&inside).unwrap();
    std::fs::write(h.ws.path.join(".git").join("HEAD"), "not-a-valid-head\n").unwrap();
    let after_corrupt_head = http_read(&h.app, &h.ws, ReadMode::Validated).await;
    assert!(
        !matches!(&after_corrupt_head, Ok(hit) if hit.from_cache && matches!(hit.snapshot, HttpSnapshot::Git(_))),
        "Step::VerifyRoot must never serve a warm cached Git snapshot after root HEAD corruption"
    );
    std::fs::remove_dir_all(h.ws.path.join(".git")).unwrap();
    std::fs::create_dir(h.ws.path.join(".git")).unwrap();
    invalidate_blocking(&h.app);
    // Warm the cache with the display `NonGit` classification of the incomplete `.git` dir.
    let display = h.list_json(None).await;
    assert_eq!(display["isGitRepo"], false);
    assert!(
        crate::worktrees::ownership::resolve_checked(&h.app, &h.ws, inside.to_str().unwrap(), true).await.is_err(),
        "strict resolve_checked must treat a cached NonGit over an incomplete .git dir as unverifiable Err(())"
    );
}

#[test]
fn worktree_error_wrappers_report_real_caller_line() {
    let capture = crate::automation::diagnostics::TestCapture::new();
    let (direct_line, closure_line, probe_line) = capture.scope_sync(|| {
        let direct_line = line!() + 1;
        let _ = crate::worktrees::linked::native_error();
        let closure_line = line!() + 1;
        let _: Result<(), Error> = None.ok_or_else(|| crate::worktrees::linked::native_error());
        let probe_line = line!() + 1;
        let _ = crate::worktrees::probe_error();
        (direct_line, closure_line, probe_line)
    });
    let added = capture.snapshot();
    let file = file!();
    assert_eq!(
        added,
        vec![
            format!("Rust server error 502 at {file}:{direct_line}: Native worktree operation could not be verified"),
            format!("Rust server error 502 at {file}:{closure_line}: Native worktree operation could not be verified"),
            format!("Rust server error 503 at {file}:{probe_line}: Git ownership could not be verified"),
        ],
        "wrapper diagnostics must point to exact caller lines"
    );
}

#[tokio::test]
async fn swallowed_worktree_probes_do_not_pollute_diagnostics() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("quiet-worktree-probes").await;
    let live_sibling = h.add_linked("live-sibling").await;
    let gone_sibling = h.add_linked("gone-sibling").await;
    let non_git = h._dir.0.join("plain-dir");
    std::fs::create_dir(&non_git).unwrap();

    // Capture a live Physical layout before tampering with it so we can test Physical::live() failure.
    let layout = super::super::layout::checkout(&gone_sibling).await.unwrap();
    assert!(layout.live());

    let capture = crate::automation::diagnostics::TestCapture::new();
    capture
        .scope(async {
            // 1. ROOT_REGISTRATION_MISSING sentinel caught and retried via discovery.
            h.native.root_unregistered.store(true, Ordering::SeqCst);
            let proof = capture_directory_with_refresh(&h.app, &h.ws, &live_sibling, true).await.unwrap().unwrap();
            assert!(proof.live(&live_sibling));

            // 2. Physical::live() failure and layout_gone omission during sibling scan.
            std::fs::remove_file(gone_sibling.join(".git")).unwrap();
            assert!(!layout.live());
            let fresh = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
            let cat = fresh.snapshot.catalogue().unwrap();
            assert_eq!(cat.trees.len(), 2, "gone sibling must be omitted cleanly");

            // 3. readable_checkout on a non-Git directory.
            assert!(super::super::readable_checkout(&non_git).await);

            let swallowed_diags = capture.take();
            assert!(swallowed_diags.is_empty(), "swallowed probes must not record diagnostics: {swallowed_diags:?}");

            // 4. Real 502 error returned to caller still records with its real call site (not linked.rs:42).
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            let err = http_read(&h.app, &h.ws, ReadMode::Fresh).await.err().unwrap();
            assert_eq!(err.0, Status::BAD_GATEWAY);
            let real_diags: Vec<String> = capture
                .take()
                .into_iter()
                .filter(|t| t.contains("Native worktree operation could not be verified"))
                .collect();
            assert!(!real_diags.is_empty(), "real HTTP 502 failure must still record in diagnostics");
            assert!(
                real_diags.iter().all(|t| !t.contains("linked.rs:42:") && !t.contains("function.rs:")),
                "track_caller must point to the failing site, not native_error's definition or core::ops::FnOnce: {real_diags:?}"
            );
        })
        .await;
}

#[tokio::test]
async fn sse_catalogue_backs_off_after_failure_and_retries_after_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-failure-backoff").await;
    let _sibling = h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    let capture = crate::automation::diagnostics::TestCapture::new();
    capture
        .scope(async {
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
            let gets_after_first = h.gets();
            assert!(gets_after_first >= 1);

            // Burst of subsequent SSE events during backoff must NOT trigger additional scans.
            for _ in 0..8 {
                assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
            }
            assert_eq!(
                h.gets(),
                gets_after_first,
                "failing SSE scan must back off instead of rescanning on every event"
            );

            // Invalidation clears backoff so the next SSE event retries immediately.
            invalidate(&h.app);
            h.native.fail_worktree.store(false, Ordering::SeqCst);
            let cat =
                event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("must retry immediately after invalidate");
            assert_eq!(cat.trees.len(), 2);
            assert_eq!(h.gets(), gets_after_first + 1);

            // Stale-hit background refresh failure also backs off instead of rescanning on every event.
            h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(5));
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            let stale = event_catalogue_at(&h.app, &h.ws, &endpoint).await;
            assert!(stale.is_some(), "stale cache entry should still be served during background refresh");
            wait_for("failed SSE background refresh settles", || {
                h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.loading.is_none())
            })
            .await;
            let gets_after_bg_fail = h.gets();
            assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());
            assert_eq!(h.gets(), gets_after_bg_fail, "failed background refresh must not respawn on next event");

            // Advancing past MAX_AGE expires backoff and allows recovery.
            h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
            h.native.fail_worktree.store(false, Ordering::SeqCst);
            let recovered =
                event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("must recover after backoff expires");
            assert_eq!(recovered.trees.len(), 2);
            assert_eq!(h.gets(), gets_after_bg_fail + 1);

            let sse_diags = capture.take();
            assert!(
                sse_diags.is_empty(),
                "swallowed SSE catalogue failures must not pollute diagnostics: {sse_diags:?}"
            );
        })
        .await;
}

#[tokio::test]
async fn sse_backoff_clears_on_http_recovery_with_unchanged_snapshot() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-http-recovery-same-snapshot").await;
    let _sibling = h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    // Prime HTTP discovery cache so subsequent unchanged HTTP discovery yields `http_changed == false`.
    let initial_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(initial_http.snapshot.catalogue().unwrap().trees.len(), 2);

    // Case 1: SSE succeeds -> expires -> SSE refresh fails (enters backoff and clears expired value)
    // -> HTTP discovery succeeds with the same unchanged snapshot -> SSE recovers immediately.
    let initial_sse = event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("initial SSE catalogue");
    assert_eq!(initial_sse.trees.len(), 2);
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.sse_entries.get(&h.id).expect("backed-off SSE entry");
        assert!(entry.value.is_none(), "expired SSE entry must clear stale snapshot on refresh failure");
        assert!(entry.retry_at.is_some(), "failed SSE refresh must record backoff");
    }
    let gets_while_backed_off = h.gets();
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    assert_eq!(h.gets(), gets_while_backed_off, "SSE must remain backed off before HTTP recovery");

    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let recovered_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(recovered_http.snapshot.catalogue().unwrap().trees.len(), 2);
    let gets_after_http = h.gets();
    let recovered_sse =
        event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("HTTP recovery must clear SSE backoff immediately");
    assert_eq!(recovered_sse.trees.len(), 2);
    assert_eq!(h.gets(), gets_after_http + 1);

    // Case 2: SSE succeeds -> stale background refresh fails (retains `Some(old)` with `retry_at`)
    // -> entry expires while still in backoff -> HTTP discovery succeeds with the same unchanged snapshot
    // -> `invalidate_sse_for_http_change` still clears backoff and expired entry so SSE recovers immediately.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(5));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());
    wait_for("stale SSE background refresh settles", || {
        h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.loading.is_none())
    })
    .await;
    // Advance 6 s: `entry.at` is now 11 s old (expired), while `retry_at` is still 4 s in the future
    // and `entry.value` is still `Some(old)` matching the unchanged HTTP snapshot.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(6));
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.sse_entries.get(&h.id).expect("expired backed-off SSE entry");
        assert!(entry.value.is_some(), "stale background failure retains snapshot until expiry");
        assert!(entry.retry_at.is_some_and(|t| t > Instant::now()), "backoff must still be active");
    }
    let gets_while_backed_off = h.gets();
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    assert_eq!(h.gets(), gets_while_backed_off, "expired entry in backoff must stay backed off before HTTP recovery");

    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let recovered_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(recovered_http.snapshot.catalogue().unwrap().trees.len(), 2);
    let gets_after_http = h.gets();
    let recovered_sse = event_catalogue_at(&h.app, &h.ws, &endpoint)
        .await
        .expect("HTTP recovery with matching snapshot must still clear SSE backoff");
    assert_eq!(recovered_sse.trees.len(), 2);
    assert_eq!(h.gets(), gets_after_http + 1);
}

#[tokio::test]
async fn pre_dispatch_recheck_falls_back_to_validated_without_refresh_on_miss() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("recheck-validated-fallback").await;
    let sibling = h._dir.0.join("discovered-only");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", sibling.to_str().unwrap()]).await;
    let sibling = dunce::canonicalize(&sibling).unwrap();
    // Native only knows `sibling` after discovery (`POST /api/worktree/refresh`), so the
    // initial `ReadMode::Registered` pass misses while `ReadMode::Validated` succeeds.
    h.native.discover_on_refresh.lock().unwrap().push(sibling.clone());

    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, false)
        .await
        .unwrap()
        .expect("pre-dispatch recheck must fall back to ReadMode::Validated on Registered miss");
    assert!(proof.live(&sibling) && proof.current(&h.app));
    assert_eq!(h.refreshes(), 1);
    // GET 1: cold Registered miss ([root]); GET 2: Validated discovery ([root, sibling])
    // bumps authority revision; GET 3: Registered re-read binds proof to the new authority.
    assert_eq!(h.gets(), 3);

    // When both Registered and a warm Validated snapshot with a live root miss,
    // `refresh_on_miss = false` must NOT trigger a RefreshOnMiss scan.
    let missing = h._dir.0.join("unregistered");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", missing.to_str().unwrap()]).await;
    let missing = dunce::canonicalize(&missing).unwrap();
    let refreshes_before = h.refreshes();
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &missing, false).await.unwrap().is_none());
    assert_eq!(h.refreshes(), refreshes_before, "refresh_on_miss = false must not refresh a live Validated cache");
}

#[tokio::test]
async fn cross_lane_same_fingerprint_observation_does_not_restart_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("same-fingerprint-overtake").await;
    h.add_linked("sibling").await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let barrier = std::cell::RefCell::new(Some((entered.clone(), release.clone())));
    let (a, w) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move {
        AFTER_NATIVE_LIST.scope(barrier, async { http_read(&a, &w, ReadMode::Fresh).await }).await
    });
    tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();

    // Registered completes with a higher observation and the exact same authority fingerprint.
    let reg = http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(reg.snapshot.catalogue().unwrap().trees.len(), 2);
    let gets_before_release = h.gets();
    let refreshes_before_release = h.refreshes();
    let latest_obs_before =
        h.app.linked_events.lock().unwrap().http_authority.get(&h.id).unwrap().latest.as_ref().unwrap().observation;

    release.notify_one();
    let settled = discovery.await.unwrap().unwrap();
    assert_eq!(settled.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), gets_before_release, "same-fingerprint overtaking must not restart the discovery scan");
    assert_eq!(
        h.refreshes(),
        refreshes_before_release,
        "same-fingerprint overtaking must not repeat native worktree refresh"
    );
    let latest_obs_after =
        h.app.linked_events.lock().unwrap().http_authority.get(&h.id).unwrap().latest.as_ref().unwrap().observation;
    assert_eq!(
        latest_obs_after, latest_obs_before,
        "older same-fingerprint publication must not regress latest observation"
    );
}

#[tokio::test]
async fn sse_join_retries_when_invalidated_during_in_flight_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-join-invalidate-retry").await;
    h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    h.native.post_get_gate.arm_once();
    let (a1, w1, ep1) = (h.app.clone(), h.ws.clone(), endpoint.clone());
    let first = tokio::spawn(async move { event_catalogue_at(&a1, &w1, &ep1).await });
    h.native.post_get_gate.wait_entered().await;

    let (a2, w2, ep2) = (h.app.clone(), h.ws.clone(), endpoint.clone());
    let second = tokio::spawn(async move { event_catalogue_at(&a2, &w2, &ep2).await });
    tokio::task::yield_now().await;

    // Invalidate while the first SSE flight is paused after GET /api/worktree.
    invalidate(&h.app);
    h.native.post_get_gate.open();

    let (r1, r2) = tokio::join!(first, second);
    let cat1 = r1.unwrap().expect("SSE flight overtaken by invalidate must retry instead of returning None");
    let cat2 = r2.unwrap().expect("SSE joiner overtaken by invalidate must retry instead of returning None");
    assert_eq!(cat1.trees.len(), 2);
    assert_eq!(cat2.trees.len(), 2);
}

#[tokio::test]
async fn forget_removes_and_prevents_http_authority_reinsertion() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("forget-http-authority").await;
    let hit = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(hit.snapshot.catalogue().unwrap().trees.len(), 1);
    assert!(
        h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "cold HTTP scan must populate http_authority"
    );

    // Removing the workspace and forgetting it clears http_authority.
    h.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h.id);
    forget(&h.app, h.id);
    assert!(
        !h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "forget must remove the workspace's http_authority entry"
    );

    // A late spawned scan obtaining native_list_gate after forget must not re-insert a leaked entry.
    let _gate = super::native_list_gate(&h.app, h.id);
    assert!(
        !h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "native_list_gate for a forgotten workspace must not leak an http_authority entry"
    );

    // Completing an in-flight scan after workspace removal also prunes any remaining http_authority entry.
    let h2 = Harness::new("forget-http-authority-inflight").await;
    h2.native.gate.arm();
    let (app2, ws2) = (h2.app.clone(), h2.ws.clone());
    let inflight = tokio::spawn(async move { http_read(&app2, &ws2, ReadMode::Fresh).await });
    h2.native.gate.wait_entered().await;
    assert!(
        h2.app.linked_events.lock().unwrap().http_authority.contains_key(&h2.id),
        "in-flight scan must have created http_authority before removal"
    );
    h2.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h2.id);
    h2.native.gate.open();
    let err = match inflight.await.unwrap() {
        Err(err) => err,
        Ok(_) => panic!("removed workspace scan must fail with 404"),
    };
    assert_eq!(err.0, Status::NOT_FOUND);
    assert!(
        !h2.app.linked_events.lock().unwrap().http_authority.contains_key(&h2.id),
        "finishing an in-flight scan for a removed workspace must prune http_authority"
    );
}

#[tokio::test]
async fn discovery_refresh_self_invalidation_does_not_restart_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-self-invalidation").await;
    let sibling = h._dir.0.join("wt-discovered");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", sibling.to_str().unwrap()]).await;
    let sibling = dunce::canonicalize(&sibling).unwrap();
    h.native.discover_on_refresh.lock().unwrap().push(sibling);
    // Simulate OpenCode emitting `worktree.updated` (which calls `invalidate(&app)`) during
    // `POST /api/worktree/refresh` before HTTP 204 returns.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());

    // 1. Cold Fresh scan with a joined follower must complete in a single refresh + GET.
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before self-invalidation", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();
    let r1 = leader.await.unwrap().unwrap();
    let r2 = follower.await.unwrap().unwrap();
    assert_eq!(r1.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(r2.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.refreshes(), 1, "self-invalidation during POST /api/worktree/refresh must not restart refresh");
    assert_eq!(h.gets(), 1, "self-invalidation during POST /api/worktree/refresh must not repeat GET /api/worktree");

    // 2. Passive Cached refresh after TTL expiry must also complete in a single scan without
    //    spawning a spurious follow-up scan.
    let refreshes_before = h.refreshes();
    let gets_before = h.gets();
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let _display = h.list_json(None).await;
    wait_for("passive refresh settles", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|e| e.loading.is_none() && !e.expired && e.at.elapsed() < MAX_AGE)
    })
    .await;
    assert_eq!(h.refreshes(), refreshes_before + 1);
    assert_eq!(h.gets(), gets_before + 1);

    // 3. An external invalidation arriving AFTER GET /api/worktree must still invalidate and
    //    restart the scan so the newly added worktree is observed.
    *h.native.invalidate_on_refresh.lock().unwrap() = None;
    h.native.post_get_gate.arm_once();
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let read = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Fresh).await });
    h.native.post_get_gate.wait_entered().await;
    h.add_linked("wt-external-after-get").await;
    invalidate(&h.app);
    h.native.post_get_gate.open();
    let settled = read.await.unwrap().unwrap();
    assert_eq!(
        settled.snapshot.catalogue().unwrap().trees.len(),
        3,
        "external invalidation after GET /api/worktree must still trigger a restart"
    );
}

#[tokio::test]
async fn unchanged_config_skips_second_git_config_probe_and_detects_edits() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("config-stamp-skip").await;
    h.add_linked("sibling").await;

    // 1. When no config file changes during the scan (and no un-prestamped `include.path` is
    //    present), only one `git config` subprocess may run.
    let trace = Arc::new(Mutex::new(Vec::new()));
    let endpoint = h.app.native.endpoint().unwrap();
    let cat = REQUEST
        .scope(
            ("cfg-scan", trace.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    assert_eq!(cat.trees.len(), 2);
    let config_calls = trace.lock().unwrap().iter().filter(|line| *line == "cfg-scan git command config").count();
    assert_eq!(config_calls, 1, "unchanged config files must avoid a second `git config` spawn");

    // 2. Adding an `include.path` file outside `base_paths` fails closed on the stamp fast-path
    //    (running 2 `git config` probes to avoid any TOCTOU window), and editing it mid-scan
    //    rejects publication with CONFIG_CHANGED_ERROR.
    let included = h._dir.0.join("included.gitconfig");
    std::fs::write(&included, "[user]\n\tname = Included\n").unwrap();
    git_ok(&h.root, &["config", "include.path", &included.to_string_lossy().replace('\\', "/")]).await;
    let trace_inc = Arc::new(Mutex::new(Vec::new()));
    let cat_inc = REQUEST
        .scope(
            ("cfg-inc", trace_inc.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    assert_eq!(cat_inc.trees.len(), 2);
    let inc_calls = trace_inc.lock().unwrap().iter().filter(|line| *line == "cfg-inc git command config").count();
    assert_eq!(inc_calls, 2, "un-prestamped include.path target must fail closed to a second `git config` check");

    h.native.post_get_gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let read1 = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&included, "[user]\n\tname = Changed\n").unwrap();
    h.native.post_get_gate.open();
    let err1 = read1.await.unwrap().err().unwrap();
    assert_eq!(err1.1.0["error"], super::super::CONFIG_CHANGED_ERROR);

    // 3. Creating a previously absent `include.path` file mid-scan must reject publication.
    let absent = h._dir.0.join("created-midscan.gitconfig");
    git_ok(&h.root, &["config", "--add", "include.path", &absent.to_string_lossy().replace('\\', "/")]).await;
    h.native.post_get_gate.arm_once();
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let read2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&absent, "[user]\n\tname = Appeared\n").unwrap();
    h.native.post_get_gate.open();
    let err2 = read2.await.unwrap().err().unwrap();
    assert_eq!(err2.1.0["error"], super::super::CONFIG_CHANGED_ERROR);

    // 4. An unmatched `includeIf` target keeps the single `git config` fast-path (removing the
    //    `include.path` entries first) AND editing it mid-scan rejects with CONFIG_CHANGED_ERROR.
    git_ok(&h.root, &["config", "--unset-all", "include.path"]).await;
    let cond = h._dir.0.join("cond.gitconfig");
    std::fs::write(&cond, "[user]\n\temail = before@example.invalid\n").unwrap();
    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", &cond.to_string_lossy().replace('\\', "/")]).await;
    let trace_cond = Arc::new(Mutex::new(Vec::new()));
    let _ = REQUEST
        .scope(
            ("cfg-cond", trace_cond.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    let cond_calls = trace_cond.lock().unwrap().iter().filter(|line| *line == "cfg-cond git command config").count();
    assert_eq!(cond_calls, 1, "unmatched includeIf target verified via include_if_files keeps single git config");

    h.native.post_get_gate.arm_once();
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let read3 = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&cond, "[core]\n\tworktree = elsewhere\n").unwrap();
    h.native.post_get_gate.open();
    let err3 = read3.await.unwrap().err().unwrap();
    assert_eq!(err3.1.0["error"], super::super::CONFIG_CHANGED_ERROR);
}

#[tokio::test]
async fn include_if_without_topology_keys_keeps_filesystem_verifier_and_fails_closed() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("include-if-narrow").await;
    for i in 0..4 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    let profile = h._dir.0.join("work-profile.gitconfig");
    let profile_str = profile.to_string_lossy().replace('\\', "/");
    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", &profile_str]).await;

    // 1. User-only profile (no topology keys) keeps RootVerifier::Filesystem (1 rev-parse total).
    std::fs::write(
        &profile,
        "[user]\n\temail = work@example.invalid\n\tsigningkey = ABC123\n[core]\n\tautocrlf = false\n\tbare = false\n",
    )
    .unwrap();
    let (cat, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(cat.trees.len(), 5);
    assert_eq!(probes, 1, "includeIf without topology keys must keep filesystem verification");

    // 2. Topology keys, nested includes, extensions, malformed syntax, and missing files must
    //    all fail closed to RootVerifier::Git (1 + 4 = 5 rev-parse probes).
    let root_str = h.root.to_string_lossy().replace('\\', "/");
    for (label, content) in [
        ("core.worktree", format!("[core]\n\tworktree = {root_str}\n")),
        ("inline core.worktree", format!("[core] worktree = {root_str}\n")),
        ("core.bare true", "[core]\n\tbare = true\n".into()),
        ("core.bare valueless", "[core]\n\tbare\n".into()),
        ("extensions.worktreeConfig", "[extensions]\n\tworktreeConfig = true\n".into()),
        ("nested include", "[include]\n\tpath = other.gitconfig\n".into()),
        ("nested includeIf", "[includeIf \"gitdir:foo/\"]\n\tpath = other.gitconfig\n".into()),
        ("malformed syntax", "[user]\n\temail = \"unclosed\n".into()),
    ] {
        std::fs::write(&profile, content).unwrap();
        let (_, probes, _) = measured_catalogue(&h).await.unwrap();
        assert_eq!(probes, 5, "includeIf case `{label}` must fail closed to RootVerifier::Git");
    }

    // 3. Missing includeIf target file fails closed to RootVerifier::Git.
    std::fs::remove_file(&profile).unwrap();
    let (_, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 5, "missing includeIf target file must fail closed to RootVerifier::Git");
}

#[tokio::test]
async fn post_refresh_error_after_self_invalidation_returns_immediately_and_arms_backoff() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-error-backoff").await;

    // Seed warm cache so `retry_at` and passive refresh behavior can be observed on the retained entry.
    let warm = h.list_json(None).await;
    assert_eq!(warm["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // 1. Explicit Fresh scan + joined Validated follower: `POST /api/worktree/refresh` emits
    //    `worktree.updated` (via `invalidate_on_refresh`), then `GET /api/worktree` fails after
    //    `advance_refresh_epoch`. Both callers must receive the real scan error immediately
    //    without restarting, and `retry_at` must be armed.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());
    h.native.fail_worktree_get.store(true, Ordering::SeqCst);
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before failing GET", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();

    let upstream_msg = crate::opencode::upstream_error().1.0["error"].clone();
    let leader_err = leader.await.unwrap().err().expect("leader must fail on failing GET /api/worktree");
    let follower_err = follower.await.unwrap().err().expect("joined follower must receive the same failure");
    assert_ne!(leader_err.1.0["error"], upstream_msg, "error must not be masked by RESTART_LIMIT exhaustion");
    assert_eq!(follower_err.1.0["error"], leader_err.1.0["error"]);
    assert_eq!(h.refreshes(), 2, "must not restart POST /api/worktree/refresh on post-refresh error");
    assert_eq!(h.gets(), 2, "must not restart GET /api/worktree on post-refresh error");
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.retry_at.is_some() && entry.loading.is_none()),
        "valid post-refresh error must arm retry_at backoff"
    );

    // 2. Passive Cached refresh after backoff expires must also stop after one attempt and re-arm
    //    `retry_at` instead of spinning in an unbounded follow-up loop.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let retained = h.list_json(None).await;
    assert_eq!(retained["worktrees"].as_array().unwrap().len(), 1);
    wait_for("passive refresh error settles with retry_at", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.loading.is_none() && entry.retry_at.is_some_and(|t| t > Instant::now()))
    })
    .await;
    assert_eq!(h.refreshes(), 3, "passive refresh error must not spin in follow-up retries");
    assert_eq!(h.gets(), 3, "passive refresh error must execute GET /api/worktree once");
}

#[tokio::test]
async fn error_between_self_invalidating_refresh_and_native_get_arms_backoff_without_looping() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-pre-get-error").await;

    let warm = h.list_json(None).await;
    assert_eq!(warm["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // Trigger an error after `POST /api/worktree/refresh` succeeds (and emits `worktree.updated`)
    // but before `fetch_worktree_candidates` / `GET /api/worktree` executes.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());
    h.app.linked_events.lock().unwrap().test_fail_after_refresh = true;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));

    // 1. Explicit Fresh scan + joined Validated follower must surface the real error immediately
    //    without restarting and must arm `retry_at` without calling `GET /api/worktree`.
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before pre-GET error", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();

    let upstream_msg = crate::opencode::upstream_error().1.0["error"].clone();
    let leader_err = leader.await.unwrap().err().expect("leader must fail on pre-GET error");
    let follower_err = follower.await.unwrap().err().expect("joined follower must receive pre-GET error");
    assert_ne!(leader_err.1.0["error"], upstream_msg, "pre-GET error must not be masked by RESTART_LIMIT");
    assert_eq!(follower_err.1.0["error"], leader_err.1.0["error"]);
    assert_eq!(h.refreshes(), 2, "must not restart POST /api/worktree/refresh on pre-GET error");
    assert_eq!(h.gets(), 1, "GET /api/worktree must not run when scan fails before fetch_worktree_candidates");
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.retry_at.is_some() && entry.loading.is_none()),
        "pre-GET error after self-invalidating refresh must arm retry_at"
    );

    // 2. Passive Cached refresh must also stop after one refresh and re-arm `retry_at`.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let retained = h.list_json(None).await;
    assert_eq!(retained["worktrees"].as_array().unwrap().len(), 1);
    wait_for("passive pre-GET error settles with retry_at", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.loading.is_none() && entry.retry_at.is_some_and(|t| t > Instant::now()))
    })
    .await;
    assert_eq!(h.refreshes(), 3, "passive pre-GET error must not spin in follow-up retries");
    assert_eq!(h.gets(), 1);
}

#[tokio::test]
async fn cold_fresh_scan_overlaps_location_refresh_and_worktree_list() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("cold-fresh-overlap").await;
    h.add_linked("sibling").await;

    let first = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(first.git_probed, Some(true));
    let cat1 = first.snapshot.catalogue().expect("cold fresh scan must return Git catalogue");
    assert_eq!(cat1.trees.len(), 2);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    let second = h.list_json(Some("true")).await;
    assert_eq!(second["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(h.refreshes(), 2);
    assert_eq!(h.gets(), 2);

    let make_ws = |dir: PathBuf| {
        let canon = dunce::canonicalize(&dir).unwrap();
        let id = Uuid::new_v4();
        let ws = Workspace {
            id,
            request_id: None,
            path: canon.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": canon}),
            temporary: None,
        };
        h.app.inner.lock().unwrap().workspaces.push(ws.clone());
        ws
    };

    // NonGit workspace must never emit POST /api/worktree/refresh and marks git_probed = Some(true).
    let non_git_dir = h._dir.0.join("plain-non-git");
    std::fs::create_dir_all(&non_git_dir).unwrap();
    let non_git_ws = make_ws(non_git_dir);
    let non_git_hit = http_read(&h.app, &non_git_ws, ReadMode::Fresh).await.unwrap();
    assert!(matches!(non_git_hit.snapshot, HttpSnapshot::NonGit));
    assert_eq!(non_git_hit.git_probed, Some(true));
    assert_eq!(h.refreshes(), 2, "NonGit scan must never trigger POST /api/worktree/refresh");

    // FallbackNonGit (broken `.git` file) must leave git_probed = None and never trigger refresh.
    let broken_dir = h._dir.0.join("broken-gitfile");
    std::fs::create_dir_all(&broken_dir).unwrap();
    std::fs::write(broken_dir.join(".git"), "not-a-gitdir-header\n").unwrap();
    let broken_ws = make_ws(broken_dir);
    let broken_hit = http_read(&h.app, &broken_ws, ReadMode::Fresh).await.unwrap();
    assert!(matches!(broken_hit.snapshot, HttpSnapshot::NonGit));
    assert_eq!(broken_hit.git_probed, None, "FallbackNonGit must not claim host Git availability was proved");
    assert_eq!(h.refreshes(), 2, "FallbackNonGit scan must never trigger POST /api/worktree/refresh");

    // Conflicting Git checkout (different repo than /api/location's project root) must fail
    // with 409 Conflict without ever triggering POST /api/worktree/refresh.
    let conflict_dir = h._dir.0.join("conflict-repo");
    std::fs::create_dir_all(&conflict_dir).unwrap();
    git_ok(&conflict_dir, &["init", "--quiet"]).await;
    let conflict_ws = make_ws(conflict_dir);
    let conflict_err = http_read(&h.app, &conflict_ws, ReadMode::Fresh).await.err().unwrap();
    assert_eq!(conflict_err.0, Status::CONFLICT);
    assert_eq!(h.refreshes(), 2, "conflicting checkout must never trigger speculative POST /api/worktree/refresh");
}
