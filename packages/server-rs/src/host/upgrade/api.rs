//! HTTP administration endpoints for standalone `codenomad-rs serve` self-update and restart.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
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
use crate::Shared;

static UPDATE_LOCK: LazyLock<Arc<Mutex<()>>> = LazyLock::new(|| Arc::new(Mutex::new(())));
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn restart_requested() -> bool {
    RESTART_REQUESTED.load(Ordering::SeqCst)
}

#[cfg(test)]
pub(crate) fn clear_restart_requested_for_test() {
    RESTART_REQUESTED.store(false, Ordering::SeqCst);
}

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

/// True when the server runs as a standalone supervised daemon (neither desktop-parented nor colocated
/// with desktop-app binaries) and may safely request a supervisor restart.
pub(crate) fn restart_supported() -> bool {
    standalone_mode().is_ok()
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

pub fn routes(shutdown: CancellationToken) -> Router<Shared> {
    let update_shutdown = shutdown.clone();
    let restart_shutdown = shutdown;
    Router::new()
        .route("/api/server/update", get(check).post(move |state: State<Shared>| apply(state, update_shutdown.clone())))
        .route("/api/server/restart", post(move |state: State<Shared>| restart(state, restart_shutdown.clone())))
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

async fn apply(State(app): State<Shared>, shutdown: CancellationToken) -> Response {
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
    if restart_requested() {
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
                schedule_restart(shutdown);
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

async fn restart(State(_app): State<Shared>, shutdown: CancellationToken) -> Response {
    if let Err(reason) = standalone_mode() {
        let message = if reason == "desktop_managed" {
            "Server restart is unavailable for desktop-managed servers"
        } else {
            "Server restart requires standalone serve mode"
        };
        return no_store_json(Status::CONFLICT, json!({ "error": message, "code": reason }));
    }
    let Ok(_guard) = UPDATE_LOCK.try_lock() else {
        return no_store_json(
            Status::CONFLICT,
            json!({ "error": "Server update is already in progress", "code": "update_in_progress" }),
        );
    };
    crate::host::log_file::info("app", "Server restart requested via API");
    schedule_restart(shutdown);
    no_store_json(Status::OK, json!({ "ok": true, "restarting": true }))
}

fn schedule_restart(shutdown: CancellationToken) {
    if !RESTART_REQUESTED.swap(true, Ordering::SeqCst) {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            shutdown.cancel();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn restart_flag_round_trips() {
        clear_restart_requested_for_test();
        assert!(!restart_requested());
        RESTART_REQUESTED.store(true, Ordering::SeqCst);
        assert!(restart_requested());
        clear_restart_requested_for_test();
        assert!(!restart_requested());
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
                "{sibling} must refuse standalone mode"
            );
        }
        let macos = root.join("CodeNomad.app").join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        assert!(desktop_managed_dir(&macos));
        assert_eq!(crate::config::with_serve_for_test(|| standalone_mode_in(&macos)), Err("desktop_managed"));

        let standalone = root.join("standalone");
        std::fs::create_dir_all(standalone.join("codenomad")).unwrap();
        assert!(!desktop_managed_dir(&standalone), "a sibling directory must not match");
        if !crate::host::native_parent::available() {
            assert_eq!(crate::config::with_serve_for_test(|| standalone_mode_in(&standalone)), Ok(()));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
