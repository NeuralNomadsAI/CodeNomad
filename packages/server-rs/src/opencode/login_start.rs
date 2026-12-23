use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode as Status,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Error, Shared, auth_types::Principal, error};

#[path = "appimage_stage.rs"]
mod appimage_stage;
#[cfg(windows)]
#[path = "login_start_windows.rs"]
mod platform;
#[cfg(unix)]
#[path = "login_start_posix.rs"]
mod platform;

#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Spec {
    pub description: &'static str,
    pub task_name: &'static str,
    pub launcher_dir: &'static str,
    pub launcher_name: &'static str,
    pub macos_label: &'static str,
    pub systemd_unit: &'static str,
    pub supervise: bool,
    pub condition_path_exists: bool,
}

const OPENCODE_SPEC: Spec = Spec {
    description: "CodeNomad: start OpenCode at login",
    task_name: "CodeNomad-OpenCode-Login",
    launcher_dir: "CodeNomadOpenCodeLogin",
    launcher_name: "opencode-login-launcher.exe",
    macos_label: "org.codenomad.opencode-login",
    systemd_unit: "codenomad-opencode-login.service",
    supervise: false,
    condition_path_exists: false,
};

const SERVER_SPEC: Spec = Spec {
    description: "CodeNomad: start CodeNomad server at login",
    task_name: "CodeNomad-Server-Login",
    launcher_dir: "CodeNomadServerLogin",
    launcher_name: "server-login-launcher.exe",
    macos_label: "org.codenomad.server-login",
    systemd_unit: "codenomad-server-login.service",
    supervise: true,
    condition_path_exists: true,
};

static SERIAL: std::sync::LazyLock<std::sync::Arc<tokio::sync::Mutex<()>>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Mutex::new(())));

async fn run_serialized<T: Send + 'static>(
    lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    work: impl std::future::Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    tokio::spawn(async move {
        let _guard = lock.lock_owned().await;
        work.await
    })
    .await
    .map_err(|_| Error::from(Failure::Failed))?
}

#[derive(Clone)]
struct Launch {
    command: String,
    args: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Failure {
    Unavailable,
    Unsupported,
    Failed,
}

impl From<Failure> for Error {
    fn from(value: Failure) -> Self {
        let (status, name) = match value {
            Failure::Unavailable => (Status::SERVICE_UNAVAILABLE, "login-start-unavailable"),
            Failure::Unsupported => (Status::UNPROCESSABLE_ENTITY, "login-start-unsupported-binary"),
            Failure::Failed => (Status::INTERNAL_SERVER_ERROR, "login-start-failed"),
        };
        error(status, name)
    }
}

async fn selection(app: &crate::App) -> String {
    if app.native.is_pinned()
        && let Some(pinned) = app.native.binary()
    {
        return pinned;
    }
    if let Some(binary) = super::launch::custom_binary(&app.settings).await {
        return binary;
    }
    let resolved = super::launch::resolve(&super::install::plan::resolve_default().await.0).await;
    super::launch::custom_binary(&app.settings).await.unwrap_or(resolved)
}

fn executable(selected: &str) -> Result<Launch, Failure> {
    use std::path::Path;
    #[cfg(windows)]
    if super::launch::wsl(selected) {
        return platform::wsl_launch(selected);
    }
    let command = super::launch::spec(selected, &["serve", "--service"]).map_err(|_| Failure::Unsupported)?;
    let path = Path::new(&command.command);
    if !path.is_absolute()
        || command.verbatim
        || cfg!(windows) && !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || !path.is_file()
    {
        return Err(Failure::Unsupported);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0) {
            return Err(Failure::Unsupported);
        }
    }
    Ok(Launch { command: command.command, args: command.args })
}

#[cfg(all(windows, test))]
#[path = "login_start_posix.rs"]
#[allow(dead_code)]
mod posix_artifacts;

fn status(on: bool) -> Json<Value> {
    Json(json!({"state":if on { "on" } else { "off" }}))
}

fn host_owner(spec: Spec) -> Option<platform::Owner> {
    if cfg!(test) || crate::bench::isolated_opencode() { None } else { platform::Owner::host_for(spec) }
}

fn server_launch_for(command: &str) -> Launch {
    Launch {
        command: command.to_owned(),
        args: vec![
            "serve".into(),
            "--desktop-daemon".into(),
            "--host-from-config".into(),
            "--start-opencode-on-boot".into(),
            "--unrestricted-root".into(),
            "--https".into(),
            "true".into(),
            "--http".into(),
            "true".into(),
        ],
    }
}

fn server_launch_locked(versions_dir: Option<&std::path::Path>, has_lock: bool) -> Result<Launch, Failure> {
    let exe = std::env::current_exe().map_err(|_| Failure::Failed)?;
    let path =
        if cfg!(target_os = "linux") && appimage_stage::is_appimage_exe(&exe, std::env::var_os("APPDIR").as_deref()) {
            let versions_dir = versions_dir.ok_or(Failure::Failed)?;
            appimage_stage::stage_payload_in(&exe, versions_dir, has_lock).map_err(|err| {
                eprintln!("[login-start] failed to stage AppImage server payload: {err}");
                Failure::Failed
            })?
        } else {
            exe
        };
    if !path.is_absolute()
        || (cfg!(windows) && !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
        || !path.is_file()
    {
        return Err(Failure::Unsupported);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0) {
            return Err(Failure::Unsupported);
        }
    }
    let command = path.to_str().ok_or(Failure::Unsupported)?;
    Ok(server_launch_for(command))
}

async fn acquire_stage_guard_async(enabling: bool) -> Result<Option<appimage_stage::StageGuard>, Failure> {
    #[cfg(target_os = "linux")]
    {
        tokio::task::spawn_blocking(move || {
            let Ok(exe) = std::env::current_exe() else { return Ok(None) };
            let appdir = std::env::var_os("APPDIR");
            let xdg = std::env::var_os("XDG_DATA_HOME");
            let home = std::env::var_os("HOME");
            appimage_stage::acquire_guard_for(
                &exe,
                appdir.as_deref(),
                xdg.as_deref(),
                home.as_deref(),
                enabling,
                appimage_stage::LOCK_TIMEOUT,
            )
            .map_err(|err| {
                eprintln!("[login-start] failed to acquire AppImage staging lock: {err}");
                Failure::Failed
            })
        })
        .await
        .map_err(|_| Failure::Failed)?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = enabling;
        Ok(None)
    }
}

fn server_launch_locked_async(
    guard: Option<&appimage_stage::StageGuard>,
) -> impl std::future::Future<Output = Result<Launch, Failure>> + Send + use<> {
    let versions_dir = guard.map(|g| g.versions_dir.clone());
    let has_lock = guard.is_some_and(appimage_stage::StageGuard::has_lock);
    async move {
        tokio::task::spawn_blocking(move || server_launch_locked(versions_dir.as_deref(), has_lock))
            .await
            .map_err(|_| Failure::Failed)?
    }
}

async fn cleanup_locked_async(guard: Option<&appimage_stage::StageGuard>, active_command: Option<&str>) {
    #[cfg(target_os = "linux")]
    {
        let active = active_command.map(std::path::PathBuf::from);
        let unit_file =
            appimage_stage::default_systemd_unit_file(std::env::var_os("HOME").as_deref(), SERVER_SPEC.systemd_unit);
        if let Some(guard) = guard {
            if guard.has_lock() {
                let base = guard.base.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = appimage_stage::cleanup_unused_in(&base, unit_file.as_deref(), active.as_deref());
                })
                .await;
            }
        } else {
            let xdg = std::env::var_os("XDG_DATA_HOME");
            let home = std::env::var_os("HOME");
            let _ = tokio::task::spawn_blocking(move || {
                appimage_stage::cleanup_legacy_bin_only(
                    xdg.as_deref(),
                    home.as_deref(),
                    unit_file.as_deref(),
                    active.as_deref(),
                );
            })
            .await;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (guard, active_command);
}

trait LoginOwner {
    async fn is_installed(&self) -> Result<bool, Failure>;
    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure>;
    async fn remove_owned(&self) -> Result<(), Failure>;
}

async fn refresh_server_locked<O: LoginOwner, F: std::future::Future<Output = Result<Launch, Failure>>>(
    server: &O,
    build_launch: impl FnOnce() -> F,
) -> Option<Launch> {
    if server.is_installed().await != Ok(true) {
        return None;
    }
    let launch = build_launch().await.ok()?;
    if server.is_installed().await != Ok(true) {
        return None;
    }
    server.install_launch(&launch).await.ok().map(|()| launch)
}

/// Migrates a legacy OpenCode entry to the server entry, releasing `guard` (after running
/// `cleanup` on a fresh server install) before touching the unrelated legacy entry.
async fn migrate_owners_async<
    O: LoginOwner,
    G,
    F: std::future::Future<Output = Result<Launch, Failure>>,
    C: std::future::Future<Output = ()>,
>(
    legacy: &O,
    server: &O,
    guard: G,
    build_launch: impl FnOnce(&G) -> F,
    cleanup: impl FnOnce(G, String) -> C,
) -> Result<(bool, bool), Failure> {
    if server.is_installed().await? {
        drop(guard);
        if legacy.is_installed().await == Ok(true) {
            let _ = legacy.remove_owned().await;
        }
        return Ok((true, false));
    }
    if legacy.is_installed().await != Ok(true) {
        drop(guard);
        return Ok((false, false));
    }
    let Ok(launch) = build_launch(&guard).await else {
        drop(guard);
        return Ok((false, false));
    };
    if server.install_launch(&launch).await.is_ok() {
        cleanup(guard, launch.command).await;
        let _ = legacy.remove_owned().await;
        return Ok((true, true));
    }
    drop(guard);
    Ok((false, false))
}

#[cfg(test)]
async fn migrate_owners<O: LoginOwner>(
    legacy: &O,
    server: &O,
    build_launch: impl FnOnce() -> Result<Launch, Failure>,
) -> Result<(bool, bool), Failure> {
    migrate_owners_async(legacy, server, (), |()| std::future::ready(build_launch()), |(), _| std::future::ready(()))
        .await
}

pub(super) async fn read() -> Result<Json<Value>, Error> {
    if crate::config::desktop_daemon() {
        let Some(server) = host_owner(SERVER_SPEC) else { return Ok(Json(json!({"state":"unavailable"}))) };
        return run_serialized(SERIAL.clone(), async move {
            let on = if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                if server.installed().await? {
                    if legacy.installed().await == Ok(true) {
                        let _ = legacy.remove().await;
                    }
                    true
                } else if legacy.installed().await == Ok(true) {
                    match acquire_stage_guard_async(true).await {
                        Ok(stage_guard) => {
                            let (installed, _) = migrate_owners_async(
                                &legacy,
                                &server,
                                stage_guard,
                                |g| server_launch_locked_async(g.as_ref()),
                                |g, cmd| async move {
                                    cleanup_locked_async(g.as_ref(), Some(&cmd)).await;
                                    drop(g);
                                },
                            )
                            .await?;
                            installed
                        }
                        Err(_) => {
                            eprintln!("[login-start] deferring legacy migration because AppImage staging lock failed");
                            false
                        }
                    }
                } else {
                    false
                }
            } else {
                server.installed().await?
            };
            Ok(status(on))
        })
        .await;
    }
    let Some(owner) = host_owner(OPENCODE_SPEC) else { return Ok(Json(json!({"state":"unavailable"}))) };
    run_serialized(SERIAL.clone(), async move { Ok(status(owner.installed().await?)) }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    enabled: bool,
}

pub(super) async fn set(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    input: Result<Json<Input>, JsonRejection>,
) -> Result<Json<Value>, Error> {
    let Json(input) = input.map_err(|_| error(Status::BAD_REQUEST, "login-start-input-invalid"))?;
    if !app.auth.human(&principal) {
        return Err(error(Status::UNAUTHORIZED, "login-start-human-required"));
    }
    let enabled = input.enabled;
    if crate::config::desktop_daemon() {
        let server = host_owner(SERVER_SPEC).ok_or(Failure::Unavailable)?;
        return run_serialized(SERIAL.clone(), async move {
            principal.live()?;
            if enabled {
                let stage_guard = acquire_stage_guard_async(true).await?;
                let launch = server_launch_locked_async(stage_guard.as_ref()).await?;
                server.install(&launch).await?;
                cleanup_locked_async(stage_guard.as_ref(), Some(&launch.command)).await;
                drop(stage_guard);
                if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                    let _ = legacy.remove().await;
                }
            } else {
                let stage_guard = acquire_stage_guard_async(false).await?;
                server.remove().await?;
                cleanup_locked_async(stage_guard.as_ref(), None).await;
                drop(stage_guard);
                if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                    legacy.remove().await?;
                }
            }
            Ok(status(server.installed().await?))
        })
        .await;
    }
    let owner = host_owner(OPENCODE_SPEC).ok_or(Failure::Unavailable)?;
    run_serialized(SERIAL.clone(), async move {
        principal.live()?;
        if enabled {
            let selected = selection(&app).await;
            owner.install(&executable(&selected)?).await?;
        } else {
            owner.remove().await?;
        }
        Ok(status(owner.installed().await?))
    })
    .await
}

pub(crate) fn refresh(app: &Shared) {
    if crate::config::desktop_daemon() {
        let Some(server) = host_owner(SERVER_SPEC) else { return };
        tokio::spawn(async move {
            let _guard = SERIAL.clone().lock_owned().await;
            let legacy = host_owner(OPENCODE_SPEC);
            let server_on = server.installed().await == Ok(true);
            let legacy_on =
                if !server_on && let Some(leg) = &legacy { leg.installed().await == Ok(true) } else { false };
            if !server_on && !legacy_on {
                return;
            }
            let Ok(stage_guard) = acquire_stage_guard_async(true).await else { return };
            if server_on {
                if let Some(launch) =
                    refresh_server_locked(&server, || server_launch_locked_async(stage_guard.as_ref())).await
                {
                    cleanup_locked_async(stage_guard.as_ref(), Some(&launch.command)).await;
                }
                drop(stage_guard);
                if let Some(legacy) = legacy
                    && server.installed().await == Ok(true)
                    && legacy.installed().await == Ok(true)
                {
                    let _ = legacy.remove().await;
                }
            } else if let Some(legacy) = legacy {
                let _ = migrate_owners_async(
                    &legacy,
                    &server,
                    stage_guard,
                    |g| server_launch_locked_async(g.as_ref()),
                    |g, cmd| async move {
                        cleanup_locked_async(g.as_ref(), Some(&cmd)).await;
                        drop(g);
                    },
                )
                .await;
            }
        });
        return;
    }
    let Some(owner) = host_owner(OPENCODE_SPEC) else { return };
    let app = app.clone();
    tokio::spawn(async move {
        let _guard = SERIAL.clone().lock_owned().await;
        if owner.installed().await == Ok(true) {
            if let Ok(launch) = executable(&selection(&app).await) {
                let _ = owner.install(&launch).await;
            }
        }
    });
}

async fn command(mut cmd: tokio::process::Command, seconds: u64) -> Result<String, Failure> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = crate::bench::spawn(&mut cmd).map_err(|_| Failure::Failed)?;
    let out = child.stdout.take().ok_or(Failure::Failed)?;
    let (bytes, status) = tokio::time::timeout(std::time::Duration::from_secs(seconds), async {
        tokio::try_join!(crate::shared::read_capped(out, 64 * 1024), child.wait())
    })
    .await
    .map_err(|_| Failure::Failed)?
    .map_err(|_| Failure::Failed)?;
    if !status.success() {
        return Err(Failure::Failed);
    }
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

fn install_file(file: &std::path::Path, bytes: &[u8]) -> Result<(), Failure> {
    use std::io::Write;
    let dir = file.parent().ok_or(Failure::Failed)?;
    std::fs::create_dir_all(dir).map_err(|_| Failure::Failed)?;
    let temporary = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let mut target =
        std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|_| Failure::Failed)?;
    let result = target.write_all(bytes).and_then(|_| target.sync_all());
    drop(target);
    let result = result.and_then(|_| std::fs::rename(&temporary, file));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|_| Failure::Failed)
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn selection_honors_pinned_binary_over_settings() {
        let data = crate::shared::test_dir("login-start-pinned");
        std::fs::create_dir_all(&data).unwrap();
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
        let _ = settings.patch(
            crate::settings::Kind::Config,
            "server",
            &json!({"opencodeBinary": "/other/configured-opencode"}),
        );
        let native = crate::opencode::Native::connect("/pinned/opencode").unwrap();
        native.pin_binary();
        let app = crate::App::new(
            auth,
            0,
            data.clone(),
            data.clone(),
            true,
            settings,
            json!({}),
            native,
            "/pinned/opencode".into(),
            None,
            crate::files::watch::Watches::new(tx),
        );

        assert_eq!(selection(&app).await, "/pinned/opencode");

        let _ = std::fs::remove_dir_all(&data);
    }
}

#[cfg(test)]
mod host_owner_tests {
    use super::*;

    #[tokio::test]
    async fn test_builds_never_touch_the_host_login_unit() {
        assert!(host_owner(OPENCODE_SPEC).is_none());
        assert!(host_owner(SERVER_SPEC).is_none());
        let Json(state) = read().await.unwrap();
        assert_eq!(state, json!({"state":"unavailable"}));
    }

    #[tokio::test]
    async fn client_disconnect_keeps_locks_held_until_detached_work_completes() {
        use std::sync::Arc;
        use std::time::Duration;

        let root = crate::shared::test_dir("login-start-disconnect");
        let xdg = root.join("xdg data");
        let unit_file = root.join("codenomad-server-login.service");
        let src1 = root.join("app1");
        let src2 = root.join("app2");
        for (dir, tag) in [(&src1, "v1"), (&src2, "v2")] {
            std::fs::create_dir_all(dir.join("public")).unwrap();
            std::fs::create_dir_all(dir.join("plugins").join("codenomad")).unwrap();
            std::fs::write(dir.join("codenomad-rs"), format!("bin-{tag}")).unwrap();
            std::fs::write(dir.join("public").join("index.html"), format!("<html>{tag}</html>")).unwrap();
            std::fs::write(
                dir.join("plugins").join("codenomad").join("plugin.mjs"),
                format!("export default '{tag}';"),
            )
            .unwrap();
        }

        let serial = Arc::new(tokio::sync::Mutex::new(()));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();

        // Start a serialized request that holds SERIAL + StageGuard, then drop its future mid-flight.
        let req = run_serialized(Arc::clone(&serial), {
            let xdg = xdg.clone();
            let src1_exe = src1.join("codenomad-rs");
            let unit_file = unit_file.clone();
            async move {
                let guard = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_secs(5))
                    .map_err(|_| Failure::Failed)?;
                let staged1 = appimage_stage::stage_payload_in(&src1_exe, &guard.versions_dir, guard.has_lock())
                    .map_err(|_| Failure::Failed)?;
                let _ = entered_tx.send(staged1.clone());
                let _ = release_rx.await;
                let s = staged1.to_string_lossy();
                let cond = s.replace('%', "%%");
                let exec = s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
                std::fs::write(
                    &unit_file,
                    format!(
                        "[Unit]\nDescription=CodeNomad: start CodeNomad server at login\nConditionPathExists={cond}\n\n[Service]\nExecStart=\"{exec}\" \"serve\"\n"
                    ),
                )
                .map_err(|_| Failure::Failed)?;
                let _ = appimage_stage::cleanup_unused_in(&guard.base, Some(&unit_file), Some(&staged1));
                drop(guard);
                let _ = done_tx.send(());
                Ok(())
            }
        });
        let mut req = Box::pin(req);
        // Poll the request until the detached task has acquired both locks and reached the pause gate.
        let staged1 = tokio::select! {
            res = &mut req => panic!("request finished before pause: {res:?}"),
            staged = entered_rx => staged.unwrap(),
        };
        // Simulate client disconnect: drop the request future while the detached task is mid-operation.
        drop(req);

        // Both SERIAL and the cross-process .stage.lock must stay held until the detached task completes.
        assert!(serial.try_lock().is_err(), "SERIAL must remain held after request drop");
        let lock_err = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_millis(80))
            .err()
            .expect(".stage.lock must remain held after request drop");
        assert_eq!(lock_err.kind(), std::io::ErrorKind::TimedOut);

        // A second concurrent operation waits on SERIAL + .stage.lock and then preserves v1 named by the unit.
        let second = tokio::spawn({
            let serial = Arc::clone(&serial);
            let xdg = xdg.clone();
            let src2_exe = src2.join("codenomad-rs");
            let unit_file = unit_file.clone();
            async move {
                run_serialized(serial, async move {
                    let guard =
                        appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_secs(5))
                            .map_err(|_| Failure::Failed)?;
                    let staged2 = appimage_stage::stage_payload_in(&src2_exe, &guard.versions_dir, guard.has_lock())
                        .map_err(|_| Failure::Failed)?;
                    let _ = appimage_stage::cleanup_unused_in(&guard.base, Some(&unit_file), Some(&staged2));
                    Ok(())
                })
                .await
            }
        });

        // Release the first task and verify both complete cleanly with the unit's version intact.
        let _ = release_tx.send(());
        done_rx.await.unwrap();
        second.await.unwrap().unwrap();
        assert!(staged1.is_file(), "version named by the unit must survive");
        assert!(staged1.parent().unwrap().join("public").join("index.html").is_file());
        assert!(serial.try_lock().is_ok(), "SERIAL must be released once work finishes");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn refresh_rechecks_installed_state_under_lock_and_after_staging() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct FakeOwner {
            installed: AtomicBool,
            installs: AtomicUsize,
        }
        impl LoginOwner for FakeOwner {
            async fn is_installed(&self) -> Result<bool, Failure> {
                Ok(self.installed.load(Ordering::SeqCst))
            }
            async fn install_launch(&self, _launch: &Launch) -> Result<(), Failure> {
                self.installs.fetch_add(1, Ordering::SeqCst);
                self.installed.store(true, Ordering::SeqCst);
                Ok(())
            }
            async fn remove_owned(&self) -> Result<(), Failure> {
                self.installed.store(false, Ordering::SeqCst);
                Ok(())
            }
        }

        // 1. Turned off while waiting for lock -> build_launch and install_launch are both skipped.
        let owner = FakeOwner { installed: AtomicBool::new(false), installs: AtomicUsize::new(0) };
        let built = AtomicBool::new(false);
        let res = refresh_server_locked(&owner, || {
            built.store(true, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for("/staged/codenomad-rs")))
        })
        .await;
        assert!(res.is_none());
        assert!(!built.load(Ordering::SeqCst));
        assert_eq!(owner.installs.load(Ordering::SeqCst), 0);

        // 2. Turned off by a concurrent disable during staging -> refresh does not reinstall it.
        let owner = FakeOwner { installed: AtomicBool::new(true), installs: AtomicUsize::new(0) };
        let res = refresh_server_locked(&owner, || {
            owner.installed.store(false, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for("/staged/codenomad-rs")))
        })
        .await;
        assert!(res.is_none());
        assert!(!owner.installed.load(Ordering::SeqCst));
        assert_eq!(owner.installs.load(Ordering::SeqCst), 0);
    }
}
