//! Deterministic regression tests for `worktrees?fresh=true` root-proof reuse,
//! `git worktree list` overlap with `POST /api/worktree/refresh`, and edge-case invalidation.
use super::{HttpSnapshot, ReadMode, http_read, invalidate_blocking};
use crate::{
    App, Shared, Workspace, auth,
    opencode::Native,
    settings,
    worktrees::fence_test_trace::{REQUEST, Trace},
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Notify;
use uuid::Uuid;

struct Gate {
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
            hold_once: AtomicBool::new(false),
            waiting_open: AtomicBool::new(false),
            entered: Notify::new(),
            release: Notify::new(),
            entries: AtomicUsize::new(0),
            armed_at: AtomicUsize::new(0),
        }
    }

    fn arm_once(&self) {
        self.armed_at.store(self.entries.load(Ordering::SeqCst), Ordering::SeqCst);
        self.waiting_open.store(true, Ordering::SeqCst);
        self.hold_once.store(true, Ordering::SeqCst);
    }

    fn open(&self) {
        self.hold_once.store(false, Ordering::SeqCst);
        self.waiting_open.store(false, Ordering::SeqCst);
        self.release.notify_waiters();
    }

    async fn pass(&self) {
        if self.hold_once.swap(false, Ordering::SeqCst) {
            self.entries.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_waiters();
            loop {
                let notified = self.release.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !self.waiting_open.load(Ordering::SeqCst) {
                    break;
                }
                notified.await;
            }
        }
    }

    async fn wait_entered(&self) {
        let baseline = self.armed_at.load(Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let notified = self.entered.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.entries.load(Ordering::SeqCst) > baseline {
                    break;
                }
                notified.await;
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

struct MockNative {
    main_root: PathBuf,
    project_dir: Mutex<PathBuf>,
    extra: Mutex<Vec<PathBuf>>,
    refreshes: AtomicUsize,
    gets: AtomicUsize,
    refresh_gate: Gate,
}

async fn mock_native(State(f): State<Arc<MockNative>>, request: Request) -> Response {
    match (request.method().clone(), request.uri().path()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| f.main_root.to_string_lossy().into_owned());
            let project_dir = f.project_dir.lock().unwrap().clone();
            Json(json!({
                "directory": requested,
                "project": {"id": "project_fresh_perf", "directory": project_dir, "canonical": f.main_root}
            }))
            .into_response()
        }
        (Method::POST, "/api/worktree/refresh") => {
            f.refreshes.fetch_add(1, Ordering::SeqCst);
            f.refresh_gate.pass().await;
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, "/api/worktree") => {
            f.gets.fetch_add(1, Ordering::SeqCst);
            let mut rows = vec![json!({"directory": f.main_root})];
            for dir in f.extra.lock().unwrap().iter() {
                rows.push(json!({"directory": dir}));
            }
            Json(json!(rows)).into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

async fn git_ok(dir: &Path, args: &[&str]) {
    let out = crate::git::command(dir, args).output().await.unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

struct Fixture {
    dir: PathBuf,
    main_root: PathBuf,
    app: Shared,
    ws: Workspace,
    native: Arc<MockNative>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let dir = crate::shared::test_dir(label);
        let main = dir.join("main");
        std::fs::create_dir_all(&main).unwrap();
        git_ok(&main, &["init", "--quiet"]).await;
        git_ok(
            &main,
            &[
                "-c",
                "user.name=Fix",
                "-c",
                "user.email=fix@invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "init",
            ],
        )
        .await;
        let main_root = dunce::canonicalize(&main).unwrap();
        let native = Arc::new(MockNative {
            main_root: main_root.clone(),
            project_dir: Mutex::new(main_root.clone()),
            extra: Mutex::new(Vec::new()),
            refreshes: AtomicUsize::new(0),
            gets: AtomicUsize::new(0),
            refresh_gate: Gate::new(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().fallback(any(mock_native)).with_state(native.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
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
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let cfg = settings::Settings::new(settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dunce::canonicalize(&dir).unwrap(),
            true,
            cfg,
            serde_json::Value::Null,
            Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let ws = add_workspace(&app, main_root.clone());
        Self { dir, main_root, app, ws, native, server }
    }

    async fn add_linked(&self, name: &str) -> PathBuf {
        let wt = self.dir.join(name);
        git_ok(&self.main_root, &["worktree", "add", "--quiet", "--detach", wt.to_str().unwrap()]).await;
        let canon = dunce::canonicalize(&wt).unwrap();
        self.native.extra.lock().unwrap().push(canon.clone());
        canon
    }
}

fn add_workspace(app: &Shared, opened: PathBuf) -> Workspace {
    let id = Uuid::new_v4();
    let ws = Workspace {
        id,
        request_id: None,
        path: opened.clone(),
        name: Some("repo".into()),
        status: "ready",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00.000Z".into(),
        updated_at: "2026-01-01T00:00:00.000Z".into(),
        location: json!({"directory": opened}),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    ws
}

fn count_cmd(trace: &Trace, label: &str, cmd: &str) -> usize {
    let needle = format!("{label} git command {cmd}");
    trace.lock().unwrap().iter().filter(|line| line.as_str() == needle).count()
}

async fn run_env_child(test_name: &str, marker: &str, env_key: &str, env_val: &std::ffi::OsStr) {
    let scratch = crate::shared::test_dir("fresh-perf-env-child");
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", test_name]).kill_on_drop(true);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            child.env_remove(key);
        }
    }
    child
        .env(marker, "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", scratch.join("gitconfig"))
        .env(env_key, env_val);
    #[cfg(windows)]
    child.creation_flags(0x0800_0000);
    let output = crate::shared::test_child_output(&mut child).await.unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn fresh_scan_overlaps_worktree_list_with_refresh_and_reuses_live_root_proof() {
    let _git = crate::git::test_git_serial().await;
    let f = Fixture::new("fresh-overlap-reuse").await;
    f.add_linked("sibling").await;

    // 1. Cold Fresh scan: `git worktree list` starts while `POST /api/worktree/refresh` is held.
    let trace = Trace::default();
    f.native.refresh_gate.arm_once();
    let (a1, w1, t1) = (f.app.clone(), f.ws.clone(), trace.clone());
    let cold_task = tokio::spawn(async move {
        REQUEST.scope(("cold", t1), http_read(&a1, &w1, ReadMode::Fresh)).await
    });
    f.native.refresh_gate.wait_entered().await;
    wait_for("git worktree list started during cold POST /api/worktree/refresh", || {
        count_cmd(&trace, "cold", "worktree") >= 1
    })
    .await;
    f.native.refresh_gate.open();
    let cold_hit = cold_task.await.unwrap().unwrap();
    assert_eq!(cold_hit.git_probed, Some(true));
    assert_eq!(cold_hit.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(count_cmd(&trace, "cold", "rev-parse"), 1);
    assert_eq!(count_cmd(&trace, "cold", "config"), 1);
    assert_eq!(count_cmd(&trace, "cold", "worktree"), 1);
    assert_eq!(f.native.refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(f.native.gets.load(Ordering::SeqCst), 1);

    // EffectiveConfig::load from the cold scan seeded `filter_disables` (0 extra `git config`).
    let _flags = REQUEST
        .scope(("seeded-filter", trace.clone()), crate::git::filter_disables(&f.main_root))
        .await
        .unwrap();
    assert_eq!(count_cmd(&trace, "seeded-filter", "config"), 0);

    // 2. Subsequent Fresh scan (exact `worktrees?fresh=true` after `git-status`): reuses verified
    //    live root/main/config proof (0 `rev-parse`, 0 `config`) and overlaps `worktree list`
    //    with `POST /api/worktree/refresh`.
    f.native.refresh_gate.arm_once();
    let (a2, w2, t2) = (f.app.clone(), f.ws.clone(), trace.clone());
    let warm_task = tokio::spawn(async move {
        REQUEST.scope(("warm-fresh", t2), http_read(&a2, &w2, ReadMode::Fresh)).await
    });
    f.native.refresh_gate.wait_entered().await;
    wait_for("git worktree list started during warm Fresh POST /api/worktree/refresh", || {
        count_cmd(&trace, "warm-fresh", "worktree") >= 1
    })
    .await;
    f.native.refresh_gate.open();
    let warm_hit = warm_task.await.unwrap().unwrap();
    assert_eq!(warm_hit.git_probed, Some(true));
    assert_eq!(warm_hit.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(count_cmd(&trace, "warm-fresh", "rev-parse"), 0);
    assert_eq!(count_cmd(&trace, "warm-fresh", "config"), 0);
    assert_eq!(count_cmd(&trace, "warm-fresh", "worktree"), 1);
    assert_eq!(f.native.refreshes.load(Ordering::SeqCst), 2);
    assert_eq!(f.native.gets.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn fresh_scan_preserves_linked_subfolder_nested_moved_config_blocking_and_non_git_invariants() {
    let _git = crate::git::test_git_serial().await;

    // 1. Linked worktree opened directly: reuses both local + main proof on second Fresh, and
    //    falls back to `rev-parse` immediately if main checkout's `.git/HEAD` disappears.
    {
        let f = Fixture::new("fresh-linked-edge").await;
        let linked = f.add_linked("linked").await;
        *f.native.project_dir.lock().unwrap() = linked.clone();
        let linked_ws = add_workspace(&f.app, linked.clone());
        let trace = Trace::default();

        let first = REQUEST
            .scope(("linked-1", trace.clone()), http_read(&f.app, &linked_ws, ReadMode::Fresh))
            .await
            .unwrap();
        assert_eq!(first.snapshot.catalogue().unwrap().trees.len(), 2);
        assert_eq!(count_cmd(&trace, "linked-1", "rev-parse"), 2, "linked cold probes local + main");

        let second = REQUEST
            .scope(("linked-2", trace.clone()), http_read(&f.app, &linked_ws, ReadMode::Fresh))
            .await
            .unwrap();
        assert_eq!(second.snapshot.catalogue().unwrap().trees.len(), 2);
        assert_eq!(count_cmd(&trace, "linked-2", "rev-parse"), 0);
        assert_eq!(count_cmd(&trace, "linked-2", "config"), 0);
        assert_eq!(count_cmd(&trace, "linked-2", "worktree"), 1);

        std::fs::remove_file(f.main_root.join(".git").join("HEAD")).unwrap();
        let after_head_rm = REQUEST
            .scope(("linked-rm-head", trace.clone()), http_read(&f.app, &linked_ws, ReadMode::Fresh))
            .await;
        assert!(
            count_cmd(&trace, "linked-rm-head", "rev-parse") >= 1,
            "removing main .git/HEAD must invalidate cached linked root proof"
        );
        assert!(
            after_head_rm.is_err()
                || matches!(after_head_rm.as_ref().ok().map(|h| &h.snapshot), Some(HttpSnapshot::NonGit)),
            "corrupted main checkout must never return a cached Git catalogue"
        );
    }

    // 2. Subfolder workspace + nested independent repo appearing between scans.
    {
        let f = Fixture::new("fresh-nested-edge").await;
        let sub = f.main_root.join("packages").join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub = dunce::canonicalize(&sub).unwrap();
        let sub_ws = add_workspace(&f.app, sub.clone());
        let trace = Trace::default();

        let s1 = REQUEST.scope(("sub-1", trace.clone()), http_read(&f.app, &sub_ws, ReadMode::Fresh)).await.unwrap();
        assert_eq!(s1.snapshot.catalogue().unwrap().trees.len(), 1);
        assert_eq!(count_cmd(&trace, "sub-1", "rev-parse"), 1);

        let s2 = REQUEST.scope(("sub-2", trace.clone()), http_read(&f.app, &sub_ws, ReadMode::Fresh)).await.unwrap();
        assert_eq!(s2.snapshot.catalogue().unwrap().trees.len(), 1);
        assert_eq!(count_cmd(&trace, "sub-2", "rev-parse"), 0);
        assert_eq!(count_cmd(&trace, "sub-2", "config"), 0);

        // Creating a nested Git repository in `sub` invalidates ancestor markers immediately.
        git_ok(&sub, &["init", "--quiet"]).await;
        let s3 = REQUEST.scope(("sub-nested", trace.clone()), http_read(&f.app, &sub_ws, ReadMode::Fresh)).await;
        assert!(count_cmd(&trace, "sub-nested", "rev-parse") >= 1);
        assert_eq!(s3.err().unwrap().0, Status::CONFLICT, "nested repo diverging from /api/location must conflict");
    }

    // 3. `.git/config` edit, `invalidate_blocking`, removed `.git/HEAD`, empty `.git` dir, and NonGit.
    {
        let f = Fixture::new("fresh-mutations-edge").await;
        let trace = Trace::default();
        REQUEST.scope(("m-warm", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();

        let cfg = f.main_root.join(".git").join("config");
        let mut text = std::fs::read_to_string(&cfg).unwrap();
        text.push_str("\n[codenomad]\n\tb05 = true\n");
        std::fs::write(&cfg, text).unwrap();
        REQUEST.scope(("m-cfg", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
        assert_eq!(count_cmd(&trace, "m-cfg", "rev-parse"), 1, "editing .git/config must invalidate root proof");
        assert_eq!(count_cmd(&trace, "m-cfg", "config"), 1);

        invalidate_blocking(&f.app);
        REQUEST.scope(("m-block", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
        assert_eq!(count_cmd(&trace, "m-block", "rev-parse"), 1, "invalidate_blocking must clear root proof");

        std::fs::remove_file(f.main_root.join(".git").join("HEAD")).unwrap();
        let after_head =
            REQUEST.scope(("m-no-head", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
        assert_eq!(count_cmd(&trace, "m-no-head", "rev-parse"), 1);
        assert!(
            matches!(after_head.snapshot, HttpSnapshot::NonGit),
            "removing .git/HEAD must never trust .git directory presence"
        );

        let refreshes_before = f.native.refreshes.load(Ordering::SeqCst);
        let empty_git = f.dir.join("empty-dot-git");
        std::fs::create_dir_all(empty_git.join(".git")).unwrap();
        let empty_ws = add_workspace(&f.app, dunce::canonicalize(&empty_git).unwrap());
        let empty_hit = http_read(&f.app, &empty_ws, ReadMode::Fresh).await.unwrap();
        assert!(matches!(empty_hit.snapshot, HttpSnapshot::NonGit));

        let non_git = f.dir.join("plain-non-git");
        std::fs::create_dir_all(&non_git).unwrap();
        let non_git_ws = add_workspace(&f.app, dunce::canonicalize(&non_git).unwrap());
        let non_git_hit = http_read(&f.app, &non_git_ws, ReadMode::Fresh).await.unwrap();
        assert!(matches!(non_git_hit.snapshot, HttpSnapshot::NonGit));
        assert_eq!(f.native.refreshes.load(Ordering::SeqCst), refreshes_before);
    }
}

#[tokio::test]
async fn fresh_scan_reuses_root_proof_under_git_ceiling_directories() {
    const MARKER: &str = "CNRS_TEST_FRESH_PERF_CEILING";
    if std::env::var_os(MARKER).is_none() {
        let ceiling = dunce::canonicalize(std::env::temp_dir()).unwrap();
        let test = concat!(module_path!(), "::fresh_scan_reuses_root_proof_under_git_ceiling_directories");
        run_env_child(test.split_once("::").unwrap().1, MARKER, "GIT_CEILING_DIRECTORIES", ceiling.as_os_str()).await;
        return;
    }
    let _git = crate::git::test_git_serial().await;
    let f = Fixture::new("fresh-ceiling").await;
    let trace = Trace::default();

    REQUEST.scope(("c1", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
    assert_eq!(count_cmd(&trace, "c1", "rev-parse"), 1);

    REQUEST.scope(("c2", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
    assert_eq!(count_cmd(&trace, "c2", "rev-parse"), 0, "stable GIT_CEILING_DIRECTORIES allows root proof reuse");
    assert_eq!(count_cmd(&trace, "c2", "config"), 0);
    assert_eq!(count_cmd(&trace, "c2", "worktree"), 1);
}

#[tokio::test]
async fn fresh_scan_bypasses_root_proof_when_git_override_env_is_set() {
    const MARKER: &str = "CNRS_TEST_FRESH_PERF_OVERRIDE";
    if std::env::var_os(MARKER).is_none() {
        let test = concat!(module_path!(), "::fresh_scan_bypasses_root_proof_when_git_override_env_is_set");
        run_env_child(
            test.split_once("::").unwrap().1,
            MARKER,
            "GIT_DISCOVERY_ACROSS_FILESYSTEM",
            std::ffi::OsStr::new("1"),
        )
        .await;
        return;
    }
    let _git = crate::git::test_git_serial().await;
    let f = Fixture::new("fresh-override").await;
    let trace = Trace::default();

    REQUEST.scope(("o1", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
    assert_eq!(count_cmd(&trace, "o1", "rev-parse"), 1);

    REQUEST.scope(("o2", trace.clone()), http_read(&f.app, &f.ws, ReadMode::Fresh)).await.unwrap();
    assert_eq!(count_cmd(&trace, "o2", "rev-parse"), 1, "OVERRIDE_ENV must bypass cached root proof");
    assert_eq!(count_cmd(&trace, "o2", "config"), 1);
}

#[tokio::test]
async fn fresh_scan_does_not_reuse_root_proof_when_main_worktree_config_exists() {
    let _git = crate::git::test_git_serial().await;
    let f = Fixture::new("fresh-main-wt-config").await;
    let linked = f.add_linked("linked").await;
    *f.native.project_dir.lock().unwrap() = linked.clone();
    let linked_ws = add_workspace(&f.app, linked);

    git_ok(&f.main_root, &["config", "core.repositoryformatversion", "1"]).await;
    git_ok(&f.main_root, &["config", "extensions.worktreeConfig", "true"]).await;
    let included = f.main_root.parent().unwrap().join("main-extra.gitconfig");
    std::fs::write(&included, "[fixture]\n\tmode = initial\n").unwrap();
    let included_git = included.to_string_lossy().replace('\\', "/");
    git_ok(&f.main_root, &["config", "--worktree", "include.path", &included_git]).await;
    assert!(f.main_root.join(".git").join("config.worktree").is_file());
    assert!(!f.main_root.join(".git").join("worktrees").join("linked").join("config.worktree").exists());

    let trace = Trace::default();
    let first = REQUEST
        .scope(("wt-main-1", trace.clone()), http_read(&f.app, &linked_ws, ReadMode::Fresh))
        .await
        .unwrap();
    assert_eq!(first.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(count_cmd(&trace, "wt-main-1", "rev-parse"), 2, "cold linked scan probes local + main");
    assert_eq!(count_cmd(&trace, "wt-main-1", "config"), 1);

    // Edit only the file included by `main.admin/config.worktree` (leaving `config.worktree`
    // itself untouched) and confirm the next `ReadMode::Fresh` does not reuse the root proof
    // and fails main checkout verification on the updated include.
    let refreshes_before = f.native.refreshes.load(Ordering::SeqCst);
    std::fs::write(&included, "[broken\n").unwrap();
    let second = REQUEST.scope(("wt-main-2", trace.clone()), http_read(&f.app, &linked_ws, ReadMode::Fresh)).await;
    assert_eq!(
        count_cmd(&trace, "wt-main-2", "rev-parse"),
        2,
        "main config.worktree under extensions.worktreeConfig must prevent cached root-proof reuse"
    );
    assert_eq!(
        count_cmd(&trace, "wt-main-2", "worktree"),
        0,
        "re-probing main must fail before git worktree list runs"
    );
    assert_eq!(
        f.native.refreshes.load(Ordering::SeqCst),
        refreshes_before,
        "re-probing main must fail before POST /api/worktree/refresh"
    );
    assert!(second.is_err(), "modifying a file included by main config.worktree must be detected");
}
