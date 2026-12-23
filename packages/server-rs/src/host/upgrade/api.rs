//! HTTP administration endpoints for server self-update and restart.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use super::{Context, DEFAULT_REPO, Feed, GITHUB_API_BASE, Outcome, current_server_target, desktop_managed_dir, run};
use crate::{
    Shared,
    host::relaunch::{RestartRequest, ShutdownIntent},
};

static UPDATE_LOCK: LazyLock<Arc<Mutex<()>>> = LazyLock::new(|| Arc::new(Mutex::new(())));

fn dir_writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let Ok(cstr) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `cstr` is a valid NUL-terminated path passed to POSIX `access(2)`.
        unsafe { libc::access(cstr.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir() && !meta.permissions().readonly())
    }
}

/// Evaluates whether the running server binary can safely perform a signed in-place self-update.
pub(crate) fn capability() -> Value {
    match capability_check() {
        Ok(()) => json!({ "supported": true }),
        Err(reason) => json!({ "supported": false, "reason": reason }),
    }
}

/// True when the running server can restart itself or request a supervisor restart.
pub(crate) fn restart_supported() -> bool {
    crate::host::relaunch::restart_mode().is_ok()
}

fn standalone_mode_in(exe_dir: &Path) -> Result<(), &'static str> {
    if !crate::config::serve() {
        return Err("not_standalone");
    }
    if crate::host::native_parent::available() || crate::config::desktop_daemon() {
        return Err("desktop_managed");
    }
    if desktop_managed_dir(exe_dir) {
        return Err("desktop_managed");
    }
    Ok(())
}

fn standalone_mode() -> Result<PathBuf, &'static str> {
    if !crate::config::serve() {
        return Err("not_standalone");
    }
    if crate::host::native_parent::available() || crate::config::desktop_daemon() {
        return Err("desktop_managed");
    }
    let exe = std::env::current_exe().map_err(|_| "exe_unavailable")?;
    let exe_dir = exe.parent().ok_or("exe_unavailable")?;
    standalone_mode_in(exe_dir)?;
    Ok(exe)
}

fn capability_check() -> Result<(), &'static str> {
    let exe = standalone_mode()?;
    if crate::config::UPDATER_PUBKEY.map(str::trim).filter(|s| !s.is_empty()).is_none() {
        return Err("no_pubkey");
    }
    if current_server_target().is_none() {
        return Err("unsupported_target");
    }
    let exe_dir = exe.parent().ok_or("exe_unavailable")?;
    if !dir_writable(exe_dir) {
        return Err("unwritable");
    }
    Ok(())
}

fn build_context(app: &Shared, check_only: bool) -> Result<Context, &'static str> {
    let exe_path = standalone_mode()?;
    let pubkey_raw =
        crate::config::UPDATER_PUBKEY.map(str::trim).filter(|s| !s.is_empty()).ok_or("no_pubkey")?.to_owned();
    let target = current_server_target().ok_or("unsupported_target")?.to_owned();
    let exe_dir = exe_path.parent().ok_or("exe_unavailable")?;
    if !check_only && !dir_writable(exe_dir) {
        return Err("unwritable");
    }
    let configured = app
        .settings
        .with_server_owner_locked(|server| server.get("updateFeed").and_then(Value::as_str).map(str::to_owned));
    let feed =
        configured.as_deref().and_then(Feed::parse).unwrap_or_else(|| Feed::resolve(None, crate::config::VERSION));
    let repo = std::env::var("CODENOMAD_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_owned());
    Ok(Context {
        api_base: GITHUB_API_BASE.to_owned(),
        download_base: "https://github.com".to_owned(),
        repo,
        current_version: crate::config::VERSION.to_owned(),
        target,
        pubkey_raw,
        exe_path,
        feed,
        check_only,
        allow_loopback_http: false,
    })
}

fn no_store_json(status: Status, body: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

pub fn routes(shutdown: CancellationToken, intent: ShutdownIntent) -> Router<Shared> {
    let update_shutdown = shutdown.clone();
    let update_intent = intent.clone();
    let restart_shutdown = shutdown;
    let restart_intent = intent;
    Router::new()
        .route(
            "/api/server/update",
            get(check).post(move |state: State<Shared>| apply(state, update_shutdown.clone(), update_intent.clone())),
        )
        .route(
            "/api/server/restart",
            post(move |state: State<Shared>| restart(state, restart_shutdown.clone(), restart_intent.clone())),
        )
}

async fn check(State(app): State<Shared>) -> Response {
    if let Err(reason) = capability_check() {
        return no_store_json(
            Status::OK,
            json!({
                "supported": false,
                "reason": reason,
                "currentVersion": crate::config::VERSION,
            }),
        );
    }
    let ctx = match build_context(&app, true) {
        Ok(ctx) => ctx,
        Err(reason) => {
            return no_store_json(
                Status::OK,
                json!({
                    "supported": false,
                    "reason": reason,
                    "currentVersion": crate::config::VERSION,
                }),
            );
        }
    };
    let feed = ctx.feed.as_str();
    match run(&ctx).await {
        Ok(Outcome::UpToDate(version)) => no_store_json(
            Status::OK,
            json!({
                "supported": true,
                "feed": feed,
                "currentVersion": version,
                "status": "up_to_date",
            }),
        ),
        Ok(Outcome::Available { current, next, tag }) => no_store_json(
            Status::OK,
            json!({
                "supported": true,
                "feed": feed,
                "currentVersion": current,
                "status": "available",
                "nextVersion": next,
                "tag": tag,
            }),
        ),
        Ok(Outcome::Upgraded { from, to, tag }) => no_store_json(
            Status::OK,
            json!({
                "supported": true,
                "feed": feed,
                "currentVersion": from,
                "status": "available",
                "nextVersion": to,
                "tag": tag,
            }),
        ),
        Err(err) => {
            crate::host::log_file::error("upgrade", &format!("Server update check failed: {err}"));
            no_store_json(
                Status::BAD_GATEWAY,
                json!({ "error": "Failed to check for server updates", "code": "check_failed" }),
            )
        }
    }
}

async fn apply(State(app): State<Shared>, shutdown: CancellationToken, intent: ShutdownIntent) -> Response {
    if let Err(reason) = capability_check() {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server self-update is unavailable", "code": reason }),
        );
    }
    let Ok(guard) = UPDATE_LOCK.clone().try_lock_owned() else {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server update is already in progress", "code": "update_in_progress" }),
        );
    };
    if intent.shutdown_requested() {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server shutdown is already in progress", "code": "shutdown_in_progress" }),
        );
    }
    if intent.restart_requested() {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server restart is already in progress", "code": "restart_in_progress" }),
        );
    }
    let ctx = match build_context(&app, false) {
        Ok(ctx) => ctx,
        Err(reason) => {
            return no_store_json(
                Status::CONFLICT,
                json!({ "error": "Server self-update is unavailable", "code": reason }),
            );
        }
    };
    // Keep the owned lock and post-upgrade restart in a detached task so a client disconnect
    // or relay timeout mid-swap cannot release UPDATE_LOCK early or skip the restart.
    let result = tokio::spawn(async move {
        let _guard = guard;
        let outcome = run(&ctx).await;
        match &outcome {
            Ok(Outcome::Upgraded { from, to, tag }) => {
                crate::host::log_file::info(
                    "upgrade",
                    &format!("Upgraded codenomad-rs {from} -> {to} ({tag}); restarting"),
                );
                schedule_restart(shutdown, intent);
            }
            Err(err) => {
                crate::host::log_file::error("upgrade", &format!("Server update failed: {err}"));
            }
            Ok(Outcome::UpToDate(_) | Outcome::Available { .. }) => {}
        }
        outcome
    })
    .await;
    match result {
        Ok(Ok(Outcome::UpToDate(version))) => no_store_json(
            Status::OK,
            json!({
                "outcome": "up_to_date",
                "version": version,
                "restarting": false,
            }),
        ),
        Ok(Ok(Outcome::Upgraded { from, to, tag })) => no_store_json(
            Status::OK,
            json!({
                "outcome": "upgraded",
                "from": from,
                "to": to,
                "tag": tag,
                "restarting": true,
            }),
        ),
        Ok(Ok(Outcome::Available { current, next, tag })) => no_store_json(
            Status::OK,
            json!({
                "outcome": "available",
                "from": current,
                "to": next,
                "tag": tag,
                "restarting": false,
            }),
        ),
        Ok(Err(_)) | Err(_) => no_store_json(
            Status::BAD_GATEWAY,
            json!({ "error": "Failed to install server update", "code": "update_failed" }),
        ),
    }
}

async fn restart(State(_app): State<Shared>, shutdown: CancellationToken, intent: ShutdownIntent) -> Response {
    if let Err(reason) = crate::host::relaunch::restart_mode() {
        let message = match reason {
            "desktop_managed" => "Server restart is unavailable when managed by a native parent process",
            "exe_unavailable" => "Server executable path is unavailable",
            _ => "Server restart requires serve mode",
        };
        return no_store_json(Status::CONFLICT, json!({ "error": message, "code": reason }));
    }
    let Ok(_guard) = UPDATE_LOCK.try_lock() else {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server update is already in progress", "code": "update_in_progress" }),
        );
    };
    match schedule_restart(shutdown, intent) {
        RestartRequest::Started => {
            crate::host::log_file::info("app", "Server restart requested via API");
            no_store_json(Status::OK, json!({ "ok": true, "restarting": true }))
        }
        RestartRequest::AlreadyRestarting => no_store_json(Status::OK, json!({ "ok": true, "restarting": true })),
        RestartRequest::BlockedByShutdown => no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server shutdown is already in progress", "code": "shutdown_in_progress" }),
        ),
    }
}

fn schedule_restart(shutdown: CancellationToken, intent: ShutdownIntent) -> RestartRequest {
    let decision = intent.request_restart();
    if decision == RestartRequest::Started {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            shutdown.cancel();
        });
    }
    decision
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, files, opencode, settings};

    fn test_app(dir: &Path) -> Shared {
        let auth_svc = auth::Auth::new(auth::Settings {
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
        Arc::new(App::new(
            auth_svc,
            0,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap())),
            Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ))
    }

    #[test]
    fn capability_refuses_non_standalone_mode() {
        // Test binaries run without `--serve`, so `crate::config::serve()` is false.
        if !crate::config::serve() {
            let cap = capability();
            assert_eq!(cap["supported"], false);
            assert_eq!(cap["reason"], "not_standalone");
            assert!(!restart_supported());
        }
    }

    #[test]
    fn desktop_daemon_supports_restart_but_not_self_update() {
        crate::config::with_serve_for_test(|| {
            crate::config::with_desktop_daemon_for_test(|| {
                assert!(restart_supported());
                let cap = capability();
                assert_eq!(cap["supported"], false);
                assert_eq!(cap["reason"], "desktop_managed");
            });
        });
    }

    #[tokio::test]
    async fn quick_second_restart_stays_harmless_and_shutdown_wins_over_restart() {
        let dir = crate::shared::test_dir("restart-vs-shutdown");
        let app = test_app(&dir);
        let shutdown = CancellationToken::new();
        let intent = ShutdownIntent::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = routes(shutdown.clone(), intent.clone())
            .merge(crate::service::shutdown_routes(shutdown.clone(), intent.clone()))
            .with_state(app);
        let server = tokio::spawn(axum::serve(listener, router).into_future());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        // Exercise restart handler directly on a current_thread runtime via thread-local serve mode.
        let first = crate::config::with_serve_for_test(|| {
            crate::config::with_desktop_daemon_for_test(|| schedule_restart(shutdown.clone(), intent.clone()))
        });
        assert_eq!(first, RestartRequest::Started);
        assert!(intent.restart_requested());

        // Quick second restart is harmless.
        let second = schedule_restart(shutdown.clone(), intent.clone());
        assert_eq!(second, RestartRequest::AlreadyRestarting);
        assert!(intent.restart_requested());

        // Shutdown request after restart overrides restart so shutdown wins.
        let stop_res = client.post(format!("{base}/api/host/shutdown")).send().await.unwrap();
        assert_eq!(stop_res.status(), Status::OK);
        assert!(!intent.restart_requested());
        assert!(intent.shutdown_requested());

        // A restart after shutdown is refused and cannot revive restart.
        let late = schedule_restart(shutdown.clone(), intent.clone());
        assert_eq!(late, RestartRequest::BlockedByShutdown);
        assert!(!intent.restart_requested());

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn desktop_managed_dir_refuses_codenomad_and_rune_binaries() {
        let root = crate::shared::test_dir("upgrade-desktop-managed");
        for sibling in
            ["CodeNomad.exe", "codenomad.exe", "codenomad-rune.exe", "CodeNomad", "codenomad", "codenomad-rune"]
        {
            let dir = root.join(format!("has-{sibling}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(sibling), b"bin").unwrap();
            assert!(desktop_managed_dir(&dir), "{sibling} must mark desktop-managed");
            assert_eq!(
                crate::config::with_serve_for_test(|| standalone_mode_in(&dir)),
                Err("desktop_managed"),
                "{sibling} must refuse standalone self-update"
            );
            assert_eq!(
                crate::host::relaunch::restart_mode_for(true, false, false, Some(&dir)),
                Ok(crate::host::relaunch::RestartMode::SelfRelaunch),
                "{sibling} must allow self-relaunch restart"
            );
        }
        let macos = root.join("CodeNomad.app").join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        assert!(desktop_managed_dir(&macos));
        assert_eq!(crate::config::with_serve_for_test(|| standalone_mode_in(&macos)), Err("desktop_managed"));
        assert_eq!(
            crate::host::relaunch::restart_mode_for(true, false, false, Some(&macos)),
            Ok(crate::host::relaunch::RestartMode::SelfRelaunch)
        );

        let standalone = root.join("standalone");
        std::fs::create_dir_all(standalone.join("codenomad")).unwrap();
        assert!(!desktop_managed_dir(&standalone), "a sibling directory must not match");
        if !crate::host::native_parent::available() {
            assert_eq!(crate::config::with_serve_for_test(|| standalone_mode_in(&standalone)), Ok(()));
            assert_eq!(
                crate::host::relaunch::restart_mode_for(true, false, false, Some(&standalone)),
                Ok(crate::host::relaunch::RestartMode::SupervisorExit)
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
