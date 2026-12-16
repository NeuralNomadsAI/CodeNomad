use super::*;
use crate::{App, auth, opencode, settings};
use axum::{Router, extract::Request, http::Method, response::IntoResponse, routing::any};
use std::{path::PathBuf, process::Command as StdCommand, sync::Arc};
use uuid::Uuid;

struct FixtureGuard {
    dir: PathBuf,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for FixtureGuard {
    fn drop(&mut self) {
        self.http.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn fake_native(State(root): State<PathBuf>, request: Request) -> impl IntoResponse {
    match (request.method().clone(), request.uri().path()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| root.to_string_lossy().into_owned());
            Json(json!({
                "directory": requested,
                "project": { "id": "project_fixture", "directory": root, "canonical": root },
            }))
            .into_response()
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/worktree") => Json(json!([{"directory": root}])).into_response(),
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

async fn response_json(resp: axum::response::Response) -> (axum::http::HeaderMap, Value) {
    assert_eq!(resp.status(), Status::OK);
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024).await.unwrap();
    (headers, serde_json::from_slice(&bytes).unwrap())
}

fn raw_git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let mut cmd = StdCommand::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

#[tokio::test]
async fn local_lfs_filter_allows_stage_unstage_and_commit_while_reads_stay_guarded() {
    let dir = crate::shared::test_dir("git-local-lfs-config");
    let repo_dir = dir.join("repo");
    let empty_hooks = dir.join("empty-hooks");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&empty_hooks).unwrap();
    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "tester"]);
    raw_git(&repo_dir, &["config", "user.email", "tester@example.com"]);
    raw_git(&repo_dir, &["config", "commit.gpgSign", "false"]);
    raw_git(&repo_dir, &["config", "core.hooksPath", empty_hooks.to_str().unwrap()]);
    let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:1111\nsize 18\n";
    raw_git(
        &repo_dir,
        &[
            "config",
            "filter.testlfs.clean",
            "printf 'version https://git-lfs.github.com/spec/v1\\noid sha256:1111\\nsize 18\\n'",
        ],
    );
    raw_git(&repo_dir, &["config", "filter.testlfs.required", "true"]);
    std::fs::write(repo_dir.join(".gitattributes"), "*.bin filter=testlfs -text\n").unwrap();
    std::fs::write(repo_dir.join("asset.bin"), b"\x00\x01LOCAL-LFS-PAYLOAD\xff").unwrap();

    let root = dunce::canonicalize(&repo_dir).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = opencode::Native::test_connection(listener.local_addr().unwrap());
    let stub_root = root.clone();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap()
    });
    let _guard = FixtureGuard { dir: dir.clone(), http };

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
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": root}),
        temporary: None,
    });
    let id_str = id.to_string();

    // Passive status read succeeds on a repo with local LFS filter without executing the filter.
    let marker = dir.join("passive-filter-ran");
    raw_git(
        &repo_dir,
        &[
            "config",
            "filter.testlfs.smudge",
            &format!("sh -c 'touch \"{}\" && cat'", marker.to_string_lossy().replace('\\', "/")),
        ],
    );
    let (_, status_rows) = response_json(
        status_read::status(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap(),
    )
    .await;
    assert!(
        status_rows.as_array().unwrap().iter().any(|r| r["path"] == "asset.bin"),
        "status must include asset.bin: {status_rows}"
    );
    assert!(!marker.exists(), "passive status read must neutralize local filter drivers");

    // Explicit stage honors the local LFS filter and indexes the pointer, not raw binary bytes.
    assert_eq!(
        stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["asset.bin".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert_eq!(raw_git(&repo_dir, &["cat-file", "-p", ":asset.bin"]), pointer.as_bytes());

    // Explicit unstage succeeds on the same locally configured repository.
    assert_eq!(
        unstage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["asset.bin".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert!(raw_git(&repo_dir, &["ls-files", "--cached"]).is_empty());

    // Re-stage and commit through the explicit mutation routes.
    assert_eq!(
        stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["asset.bin".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    let committed =
        commit(State(app.clone()), Route((id_str, "root".into())), Json(Commit { message: "add lfs asset".into() }))
            .await
            .unwrap()
            .0;
    assert_eq!(committed["ok"], true);
    assert!(committed["commitSha"].as_str().is_some_and(sha), "{committed}");
    assert_eq!(raw_git(&repo_dir, &["show", "HEAD:asset.bin"]), pointer.as_bytes());
}

#[test]
fn read_command_preserves_global_and_system_git_config() {
    let dir = crate::shared::test_dir("git-read-preserves-config");
    let cmd = command(&dir, &["rev-parse", "--show-toplevel"]);
    let envs: Vec<(String, Option<String>)> = cmd
        .as_std()
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|s| s.to_string_lossy().into_owned())))
        .collect();
    for forbidden_override in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_NOSYSTEM", "GIT_ATTR_NOSYSTEM"] {
        assert!(
            !envs.iter().any(|(k, _)| k.eq_ignore_ascii_case(forbidden_override)),
            "git::command must not override or strip {forbidden_override}: {envs:?}"
        );
    }
    assert!(
        envs.iter().any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v.as_deref() == Some("0")),
        "git::command must keep GIT_TERMINAL_PROMPT=0"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reserve_git_init_blocks_overlapping_ancestor_and_descendant_paths() {
    let dir = crate::shared::test_dir("git-init-overlap");
    let parent = dir.join("parent");
    let child = parent.join("child");
    let sibling = dir.join("sibling");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();

    let guard = reserve_git_init(&parent).expect("first reservation succeeds");
    assert!(reserve_git_init(&parent).is_err(), "duplicate reservation must fail");
    assert!(reserve_git_init(&child).is_err(), "descendant reservation must fail while parent initializes");
    let sibling_guard = reserve_git_init(&sibling).expect("disjoint sibling must be allowed");
    drop(guard);
    let child_guard = reserve_git_init(&child).expect("child allowed after parent finishes");
    assert!(reserve_git_init(&parent).is_err(), "ancestor reservation must fail while child initializes");
    drop(child_guard);
    drop(sibling_guard);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn git_init_notifies_sibling_and_nested_workspaces_but_skips_nested_git_repos() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-init-notify");
    let root = dir.join("project");
    let nested = root.join("sub");
    let nested_repo = root.join("nested-repo");
    let nested_repo_pkg = nested_repo.join("pkg");
    let outside = dir.join("other");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&nested_repo_pkg).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    raw_git(&nested_repo, &["init", "-q"]);
    let (app, _id, _guard) = build_git_fixture("git-init-notify", &root).await;
    let root_canon = dunce::canonicalize(&root).unwrap();
    let nested_canon = dunce::canonicalize(&nested).unwrap();
    let nested_repo_canon = dunce::canonicalize(&nested_repo).unwrap();
    let nested_repo_pkg_canon = dunce::canonicalize(&nested_repo_pkg).unwrap();
    let outside_canon = dunce::canonicalize(&outside).unwrap();
    let sibling_id = Uuid::new_v4();
    let nested_id = Uuid::new_v4();
    let nested_repo_id = Uuid::new_v4();
    let nested_repo_pkg_id = Uuid::new_v4();
    let outside_id = Uuid::new_v4();
    {
        let mut store = app.inner.lock().unwrap();
        let base = store.workspaces[0].clone();
        let mut sib = base.clone();
        sib.id = sibling_id;
        let mut sub = base.clone();
        sub.id = nested_id;
        sub.path = nested_canon.clone();
        sub.location = json!({"directory": nested_canon});
        let mut nr = base.clone();
        nr.id = nested_repo_id;
        nr.path = nested_repo_canon.clone();
        nr.location = json!({"directory": nested_repo_canon});
        let mut nr_pkg = base.clone();
        nr_pkg.id = nested_repo_pkg_id;
        nr_pkg.path = nested_repo_pkg_canon.clone();
        nr_pkg.location = json!({"directory": nested_repo_pkg_canon});
        let mut ext = base;
        ext.id = outside_id;
        ext.path = outside_canon.clone();
        ext.location = json!({"directory": outside_canon});
        store.workspaces.push(sib);
        store.workspaces.push(sub);
        store.workspaces.push(nr);
        store.workspaces.push(nr_pkg);
        store.workspaces.push(ext);
    }
    let stream = app.events.subscribe();
    worktrees::linked::emit_git_init_changed(&app, &root_canon).await;
    let mut worktree_events = std::collections::HashSet::new();
    let mut file_events = std::collections::HashSet::new();
    while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
        let event: Value = serde_json::from_str(&frame).unwrap();
        if let Some(wid) = event["workspaceId"].as_str() {
            if event["type"] == "workspace.worktreesChanged" {
                worktree_events.insert(wid.to_owned());
            } else if event["type"] == "workspace.filesChanged" {
                file_events.insert(wid.to_owned());
            }
        }
    }
    assert!(worktree_events.contains(&sibling_id.to_string()));
    assert!(worktree_events.contains(&nested_id.to_string()));
    assert!(!worktree_events.contains(&nested_repo_id.to_string()), "nested independent Git repo must not be notified");
    assert!(
        !worktree_events.contains(&nested_repo_pkg_id.to_string()),
        "subfolder inside nested independent Git repo must not be notified"
    );
    assert!(!worktree_events.contains(&outside_id.to_string()));
    assert!(file_events.contains(&sibling_id.to_string()));
    assert!(file_events.contains(&nested_id.to_string()));
    assert!(!file_events.contains(&nested_repo_id.to_string()));
    assert!(!file_events.contains(&nested_repo_pkg_id.to_string()));
    assert!(!file_events.contains(&outside_id.to_string()));
}

#[tokio::test]
async fn git_init_refuses_retired_endpoint_and_cancellation_releases_reservation_and_invalidates_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    let _serial = test_git_serial().await;

    struct MockInitState {
        root: PathBuf,
        app: std::sync::Mutex<Option<Shared>>,
        retire_on_location: std::sync::atomic::AtomicBool,
        vcs_init_calls: AtomicUsize,
        vcs_init_entered: Notify,
        vcs_init_release: Notify,
    }

    async fn mock_init_native(State(state): State<Arc<MockInitState>>, request: Request) -> impl IntoResponse {
        match (request.method().clone(), request.uri().path()) {
            (Method::GET, "/api/location") => {
                if state.retire_on_location.load(Ordering::SeqCst) {
                    if let Some(app) = state.app.lock().unwrap().as_ref()
                        && let Some(ep) = app.native.endpoint()
                    {
                        app.native.invalidate_test_endpoint(&ep);
                    }
                }
                Json(json!({
                    "directory": state.root,
                    "project": { "id": "global", "directory": state.root, "canonical": state.root },
                }))
                .into_response()
            }
            (Method::POST, "/api/vcs/init") => {
                state.vcs_init_calls.fetch_add(1, Ordering::SeqCst);
                state.vcs_init_entered.notify_waiters();
                state.vcs_init_release.notified().await;
                Json(json!({"ok": true})).into_response()
            }
            _ => Status::NOT_IMPLEMENTED.into_response(),
        }
    }

    let make_env = |label: &'static str, retire_on_location: bool| async move {
        let dir = crate::shared::test_dir(label);
        let folder = dir.join("plain");
        std::fs::create_dir_all(&folder).unwrap();
        let root = dunce::canonicalize(&folder).unwrap();
        let state = Arc::new(MockInitState {
            root: root.clone(),
            app: std::sync::Mutex::new(None),
            retire_on_location: std::sync::atomic::AtomicBool::new(retire_on_location),
            vcs_init_calls: AtomicUsize::new(0),
            vcs_init_entered: Notify::new(),
            vcs_init_release: Notify::new(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = opencode::Native::test_connection(listener.local_addr().unwrap());
        let http = tokio::spawn({
            let state = Arc::clone(&state);
            async move {
                axum::serve(listener, Router::new().fallback(any(mock_init_native)).with_state(state)).await.unwrap()
            }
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
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        *state.app.lock().unwrap() = Some(app.clone());
        (app, id.to_string(), root, state, FixtureGuard { dir, http })
    };

    // 1. Endpoint retired mid-flight during /api/location must fail with 502 git_init_failed
    //    and must never dispatch POST /api/vcs/init.
    {
        let (app, id, root, state, _guard) = make_env("git-init-retired", true).await;
        let principal = crate::auth::Principal(CancellationToken::new());
        let err = init(
            State(app.clone()),
            Route(id),
            axum::Extension(principal),
            Json(Init { directory: root.to_string_lossy().into_owned() }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::BAD_GATEWAY);
        assert_eq!(err.1.0["code"], "git_init_failed");
        assert_eq!(state.vcs_init_calls.load(Ordering::SeqCst), 0);
        // Reservation must also be released on failure.
        drop(reserve_git_init(&root).expect("reservation released after retired endpoint refusal"));
    }

    // 2. Dropping/cancelling the client future while POST /api/vcs/init is in flight must let
    //    the detached task finish, release the reservation, and invalidate the cache exactly once.
    {
        let (app, id, root, state, _guard) = make_env("git-init-cancel", false).await;
        let rev_before = worktrees::inventory_revision(&app);
        let stream = app.events.subscribe();
        let principal = crate::auth::Principal(CancellationToken::new());
        let mut req = Box::pin(init(
            State(app.clone()),
            Route(id.clone()),
            axum::Extension(principal),
            Json(Init { directory: root.to_string_lossy().into_owned() }),
        ));
        let entered = state.vcs_init_entered.notified();
        tokio::select! {
            _ = entered => {}
            res = &mut req => panic!("init returned before vcs.init was released: {res:?}"),
        }
        // Drop the outer HTTP handler future while POST /api/vcs/init is in flight.
        drop(req);
        // Reservation is still held while the detached vcs.init is running.
        assert!(reserve_git_init(&root).is_err(), "reservation must remain held during in-flight vcs.init");
        state.vcs_init_release.notify_waiters();

        // Wait for the detached task to complete and release the reservation.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(guard) = reserve_git_init(&root) {
                drop(guard);
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "detached git::init did not release reservation");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(state.vcs_init_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            worktrees::inventory_revision(&app),
            rev_before + 1,
            "successful detached git::init must invalidate cache exactly once"
        );
        let mut saw_worktrees_changed = false;
        while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
            let event: Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "workspace.worktreesChanged" && event["workspaceId"] == id {
                saw_worktrees_changed = true;
            }
        }
        assert!(saw_worktrees_changed, "detached git::init must still emit workspace.worktreesChanged");
    }
}

async fn build_git_fixture(label: &str, repo_dir: &Path) -> (Shared, String, FixtureGuard) {
    let dir = repo_dir.parent().unwrap().to_path_buf();
    let root = dunce::canonicalize(repo_dir).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = opencode::Native::test_connection(listener.local_addr().unwrap());
    let stub_root = root.clone();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap()
    });
    let guard = FixtureGuard { dir: dir.clone(), http };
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
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: root.clone(),
        name: Some(label.into()),
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": root}),
        temporary: None,
    });
    (app, id.to_string(), guard)
}

mod cross_lot_c07_c08_tests;
mod diff_warm_perf;
mod status_and_staging;
