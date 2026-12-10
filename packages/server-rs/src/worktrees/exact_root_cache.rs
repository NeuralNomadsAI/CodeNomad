//! Short-lived root checkout proof cache for `exact_root_supported` when the full
//! worktree HTTP inventory has not yet been warmed (e.g. root-checkout prompts).
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

use super::Physical;
use crate::{App, Workspace, opencode::Endpoint};

const TTL: Duration = Duration::from_secs(10);
const MAX_ENTRIES: usize = 64;

const DISCOVERY_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_OBJECT_DIRECTORY",
];

struct CachedExactRoot {
    path: PathBuf,
    native_dir: String,
    scope: PathBuf,
    endpoint: Weak<Endpoint>,
    revision: u64,
    at: Instant,
    last_used: u64,
    local: Physical,
    main: Physical,
}

#[derive(Default)]
struct Cache {
    clock: u64,
    entries: HashMap<Uuid, CachedExactRoot>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

pub(super) fn has_discovery_env() -> bool {
    DISCOVERY_ENV.iter().any(|key| std::env::var_os(key).is_some())
}

pub(super) async fn is_warm(app: &App, workspace: &Workspace) -> bool {
    if has_discovery_env() {
        return false;
    }
    let Some(native_dir) = workspace.location["directory"].as_str() else {
        return false;
    };
    let revision = super::inventory_revision(app);
    let (endpoint, at, local, main) = {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.clock = guard.clock.wrapping_add(1);
        let tick = guard.clock;
        let Some(entry) = guard.entries.get_mut(&workspace.id) else {
            return false;
        };
        let valid = entry.at.elapsed() < TTL
            && entry.revision == revision
            && entry.path == workspace.path
            && entry.native_dir == native_dir
            && entry.scope == app.scope
            && entry.endpoint.upgrade().is_some_and(|ep| app.native.current(&ep));
        if !valid {
            guard.entries.remove(&workspace.id);
            return false;
        }
        entry.last_used = tick;
        (entry.endpoint.clone(), entry.at, entry.local.clone(), entry.main.clone())
    };
    let opened = workspace.path.clone();
    let live = tokio::task::spawn_blocking(move || local.live_for(&opened) && main.live()).await.unwrap_or(false);
    if !live {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if guard.entries.get(&workspace.id).is_some_and(|entry| entry.revision == revision && entry.at == at) {
            guard.entries.remove(&workspace.id);
        }
        return false;
    }
    super::inventory_revision(app) == revision && endpoint.upgrade().is_some_and(|ep| app.native.current(&ep))
}

pub(super) fn store(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    revision: u64,
    local: Physical,
    main: Physical,
) {
    if has_discovery_env() || super::inventory_revision(app) != revision || !app.native.current(endpoint) {
        return;
    }
    let Some(native_dir) = workspace.location["directory"].as_str().map(str::to_owned) else {
        return;
    };
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.retain(|_, entry| entry.at.elapsed() < TTL && entry.endpoint.strong_count() > 0);
    if !guard.entries.contains_key(&workspace.id)
        && guard.entries.len() >= MAX_ENTRIES
        && let Some(oldest) = guard.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| *key)
    {
        guard.entries.remove(&oldest);
    }
    guard.clock = guard.clock.wrapping_add(1);
    let tick = guard.clock;
    guard.entries.insert(
        workspace.id,
        CachedExactRoot {
            path: workspace.path.clone(),
            native_dir,
            scope: app.scope.clone(),
            endpoint: Arc::downgrade(endpoint),
            revision,
            at: Instant::now(),
            last_used: tick,
            local,
            main,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Workspace, auth::Auth, opencode::Native};
    use axum::{Json, Router, http::StatusCode as Status, routing::get};
    use serde_json::json;
    use std::path::Path;

    async fn git_run(path: &Path, args: &[&str]) {
        let output = crate::git::command(path, args).output().await.unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    async fn setup_repo_app(
        label: &str,
        open_linked: bool,
    ) -> (PathBuf, PathBuf, Option<PathBuf>, Arc<App>, Workspace, tokio::task::JoinHandle<()>) {
        let dir = crate::shared::test_dir(label);
        let main = dir.join("main");
        std::fs::create_dir_all(&main).unwrap();
        git_run(&main, &["init", "--quiet"]).await;
        git_run(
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
        let linked = if open_linked {
            let wt = dir.join("linked");
            git_run(&main, &["worktree", "add", "--quiet", "--detach", wt.to_str().unwrap()]).await;
            Some(dunce::canonicalize(&wt).unwrap())
        } else {
            None
        };
        let main = dunce::canonicalize(&main).unwrap();
        let opened = linked.clone().unwrap_or_else(|| main.clone());

        let loc_opened = opened.clone();
        let loc_main = main.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let router = Router::new().route(
                "/api/location",
                get(move || {
                    let o = loc_opened.clone();
                    let m = loc_main.clone();
                    async move {
                        Json(json!({
                            "directory": o,
                            "project": {"id": "prj_exact_root_cache", "directory": o, "canonical": m}
                        }))
                    }
                }),
            );
            let _ = axum::serve(listener, router).await;
        });

        let auth = Auth::new(crate::auth::Settings {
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
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dunce::canonicalize(&dir).unwrap(),
            true,
            settings,
            serde_json::Value::Null,
            Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let ws_id = Uuid::new_v4();
        let ws = Workspace {
            id: ws_id,
            request_id: None,
            path: opened.clone(),
            name: Some("repo".into()),
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            location: json!({"directory": opened}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        (dir, main, linked, app, ws, server)
    }

    #[tokio::test]
    async fn exact_root_cache_invalidates_on_head_objects_config_and_main_checkout_mutations() {
        let _git = crate::git::test_git_serial().await;

        // 1. Removing .git/HEAD invalidates the cached Physical proof so the next check cannot reuse it.
        let (dir, main, _, app, ws, server) = setup_repo_app("exact-root-head", false).await;
        assert!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap());
        assert!(is_warm(&app, &ws).await);
        std::fs::remove_file(main.join(".git").join("HEAD")).unwrap();
        assert!(!is_warm(&app, &ws).await, "removing .git/HEAD must invalidate exact_root_cache");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);

        // 2. Removing .git/objects invalidates the cached Physical proof.
        let (dir, main, _, app, ws, server) = setup_repo_app("exact-root-objects", false).await;
        assert!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap());
        assert!(is_warm(&app, &ws).await);
        std::fs::remove_dir_all(main.join(".git").join("objects")).unwrap();
        assert!(!is_warm(&app, &ws).await, "removing .git/objects must invalidate exact_root_cache");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);

        // 3. Modifying .git/config invalidates the cached Physical proof.
        let (dir, main, _, app, ws, server) = setup_repo_app("exact-root-config", false).await;
        assert!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap());
        assert!(is_warm(&app, &ws).await);
        let cfg = main.join(".git").join("config");
        let mut text = std::fs::read_to_string(&cfg).unwrap();
        text.push_str("\n[codenomad]\n\ttest = 1\n");
        std::fs::write(&cfg, text).unwrap();
        assert!(!is_warm(&app, &ws).await, "modifying .git/config must invalidate exact_root_cache");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);

        // 4. Replacing .git with an invalid gitfile invalidates the cache and fails closed with 503.
        let (dir, main, _, app, ws, server) = setup_repo_app("exact-root-invalid-gitfile", false).await;
        assert!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap());
        assert!(is_warm(&app, &ws).await);
        std::fs::remove_dir_all(main.join(".git")).unwrap();
        std::fs::write(main.join(".git"), "not-a-gitdir-header\n").unwrap();
        assert!(!is_warm(&app, &ws).await, "invalid gitfile must invalidate exact_root_cache");
        assert_eq!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap_err().0, Status::SERVICE_UNAVAILABLE);
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);

        // 5. For a linked worktree workspace, removing the main checkout invalidates `main.live()`.
        let (dir, main, _linked, app, ws, server) = setup_repo_app("exact-root-main-gone", true).await;
        assert!(crate::worktrees::exact_root_supported(&app, &ws).await.unwrap());
        assert!(is_warm(&app, &ws).await);
        std::fs::remove_dir_all(&main).unwrap();
        assert!(!is_warm(&app, &ws).await, "removing main checkout must invalidate linked exact_root_cache");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
