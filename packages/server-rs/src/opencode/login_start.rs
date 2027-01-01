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
#[path = "login_start_folder.rs"]
mod folder;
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
    /// Variables the started process gets; never a secret.
    pub env: &'static [(&'static str, &'static str)],
}

impl Spec {
    /// Only the default configuration folder's server takes over the OpenCode entry.
    fn is_default_folder(&self) -> bool {
        self.task_name == SERVER_SPEC.task_name
    }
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
    env: &[],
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
    env: &[],
};

static SERIAL: std::sync::LazyLock<std::sync::Arc<tokio::sync::Mutex<()>>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Mutex::new(())));

static LOGIN_UNIT_REVIVE_CLAIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// The old OpenCode entry, for the server that takes it over.
fn legacy_owner(spec: Spec) -> Option<platform::Owner> {
    spec.is_default_folder().then(|| host_owner(OPENCODE_SPEC)).flatten()
}

/// Revives the OpenCode login entry when systemd left it `failed` (a start-limit
/// lock-out), gated on the acquisition: only a standalone server, only a unit whose
/// `ExecStart` is the binary acquisition is about to run, only when the unit's
/// environment covers what the lazy spawn would set, at most once per process.
/// No-op (`Idle`) on Windows/macOS and under test/bench isolation.
pub(crate) async fn revive_opencode_login(
    lifecycle: &super::daemon::Lifecycle,
    environment: &[(String, String)],
) -> LoginUnitRevival {
    revive_opencode_login_with(
        crate::config::desktop_daemon(),
        host_owner(OPENCODE_SPEC).as_ref(),
        std::path::Path::new(&lifecycle.binary),
        environment,
        &LOGIN_UNIT_REVIVE_CLAIM,
    )
    .await
}

/// Whether the daemon systemd would start receives every `(key, value)` the lazy spawn
/// would pass in `environment`: a variable the unit's `Environment=` lines pin must match
/// what acquisition would set (the pins override the login session), and every variable
/// the profile sets beyond the inherited session environment must be pinned in the unit
/// (the session delivers the inherited rest; the artifacts carry only `PATH` by design).
fn unit_environment_covers(
    environment: &[(String, String)],
    inherited: &[(String, String)],
    pinned: &[(String, String)],
) -> bool {
    pinned.iter().all(|pair| environment.contains(pair))
        && environment.iter().all(|pair| inherited.contains(pair) || pinned.contains(pair))
}

async fn revive_opencode_login_with<O: LoginOwner>(
    desktop_daemon: bool,
    owner: Option<&O>,
    expected_binary: &std::path::Path,
    environment: &[(String, String)],
    claim: &std::sync::atomic::AtomicBool,
) -> LoginUnitRevival {
    // Desktop-daemon servers migrate or remove this entry; they never revive it.
    if desktop_daemon {
        return LoginUnitRevival::Idle;
    }
    let Some(owner) = owner else { return LoginUnitRevival::Idle };
    let Ok(inherited) = super::launch::daemon_environment_with_overrides(None) else {
        return LoginUnitRevival::Idle;
    };
    let pinned = owner.pinned_environment().await;
    if !unit_environment_covers(environment, &inherited, &pinned) {
        return LoginUnitRevival::Idle;
    }
    owner.revive_failed(expected_binary, claim).await.unwrap_or(LoginUnitRevival::Idle)
}

/// Removes the login entry of a configuration folder that was deleted.
pub(crate) async fn remove_folder_entry(deleted: &std::path::Path) -> bool {
    let spec = folder::for_folder(SERVER_SPEC, deleted, &crate::settings::document::Location::resolve("").base);
    let Some(owner) = host_owner(spec).filter(|_| !spec.is_default_folder()) else { return true };
    let stage_guard = acquire_stage_guard_async(appimage_stage::GuardMode::Disable).await;
    let removed = owner.remove().await.is_ok();
    // Best effort: without the staging lock the copy stays until a later cleanup.
    if removed && let Ok(stage_guard) = stage_guard {
        cleanup_locked_async(stage_guard.as_ref(), None).await;
    }
    removed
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

async fn acquire_stage_guard_async(
    mode: appimage_stage::GuardMode,
) -> Result<Option<appimage_stage::StageGuard>, Failure> {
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
                mode,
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
        let _ = mode;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InstalledEntry {
    Absent,
    Owned { target: Option<std::path::PathBuf> },
}

impl InstalledEntry {
    pub(super) fn is_owned(&self) -> bool {
        matches!(self, Self::Owned { .. })
    }
}

/// What reviving this machine's OpenCode login unit did: `Started` when the call
/// started the unit, `Registering` when an owned unit is — or, after settling an
/// `activating` state, has become — active (a unit still `activating` after the
/// settle window yields `Idle`), `Idle` when there is nothing to wait for.
#[derive(Debug, PartialEq)]
pub(crate) enum LoginUnitRevival {
    Started,
    Registering,
    Idle,
}

trait LoginOwner {
    async fn entry(&self) -> Result<InstalledEntry, Failure>;
    async fn is_installed(&self) -> Result<bool, Failure> {
        Ok(self.entry().await?.is_owned())
    }
    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure>;
    async fn remove_owned(&self) -> Result<(), Failure>;
    /// Clears a failure the scheduler remembers for this entry (Linux systemd start-limit
    /// lock-out). Never starts a process.
    async fn reset_failed(&self) -> Result<(), Failure> {
        Ok(())
    }

    /// The variables the installed unit's `Environment=` lines pin: the part systemd
    /// hands the daemon outside the login session.
    async fn pinned_environment(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// `reset_failed` plus starting the entry again when systemd left it `failed`
    /// (a start-limit lock-out): `Started` when this call started the unit,
    /// `Registering` when an owned unit is — or, after settling an `activating`
    /// state, has become — active (a unit still `activating` after the settle
    /// window yields `Idle`), `Idle` when there is nothing to wait for. Only a
    /// unit whose installed target is `expected_binary` is considered, and
    /// `claim` is swapped only at the last moment before the reset — one
    /// revival per process. Never touches foreign artifacts.
    async fn revive_failed(
        &self,
        _expected_binary: &std::path::Path,
        _claim: &std::sync::atomic::AtomicBool,
    ) -> Result<LoginUnitRevival, Failure> {
        Ok(LoginUnitRevival::Idle)
    }
}

fn normalized_exe_path(path: &std::path::Path) -> std::path::PathBuf {
    if let Ok(canon) = dunce::canonicalize(path) {
        return canon;
    }
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn same_exe_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let a = normalized_exe_path(a);
    let b = normalized_exe_path(b);
    if cfg!(windows) {
        a.to_string_lossy().replace('/', "\\").to_lowercase() == b.to_string_lossy().replace('/', "\\").to_lowercase()
    } else {
        a == b
    }
}

fn should_refresh_target(
    entry_target: Option<&std::path::Path>,
    current_exe: &std::path::Path,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] appdir: Option<&std::ffi::OsStr>,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] xdg: Option<&std::ffi::OsStr>,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] home: Option<&std::ffi::OsStr>,
) -> bool {
    let Some(target) = entry_target else {
        return false;
    };
    if same_exe_path(target, current_exe) {
        return true;
    }
    if matches!(std::fs::metadata(target), Err(err) if err.kind() == std::io::ErrorKind::NotFound) {
        return true;
    }
    #[cfg(target_os = "linux")]
    if appimage_stage::replaces_per_user_copy(target, current_exe, appdir, xdg, home) {
        return true;
    }
    false
}

async fn refresh_server_locked<O: LoginOwner, F: std::future::Future<Output = Result<Launch, Failure>>>(
    server: &O,
    recheck: bool,
    owns_target: &impl Fn(Option<&std::path::Path>) -> bool,
    build_launch: impl FnOnce() -> F,
) -> Option<Launch> {
    if recheck {
        let Ok(InstalledEntry::Owned { target }) = server.entry().await else { return None };
        if !owns_target(target.as_deref()) {
            return None;
        }
    }
    let launch = build_launch().await.ok()?;
    if recheck {
        let Ok(InstalledEntry::Owned { target }) = server.entry().await else { return None };
        if !owns_target(target.as_deref()) {
            return None;
        }
    }
    server.install_launch(&launch).await.ok().map(|()| launch)
}

/// Migrates a legacy OpenCode entry to the server entry, releasing `guard` (after running
/// `cleanup` on a fresh server install) before touching the unrelated legacy entry.
/// When `recheck` is `true` (Linux, where a cross-process lock wait or payload copy occurred),
/// state is re-verified under the lock and `legacy` is re-checked after `build_launch`.
async fn migrate_owners_async<
    O: LoginOwner,
    G,
    F: std::future::Future<Output = Result<Launch, Failure>>,
    C: std::future::Future<Output = ()>,
>(
    legacy: &O,
    server: &O,
    guard: G,
    recheck: bool,
    build_launch: impl FnOnce(&G) -> F,
    cleanup: impl FnOnce(G, String) -> C,
) -> Result<(bool, bool), Failure> {
    if recheck {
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
    }
    let Ok(launch) = build_launch(&guard).await else {
        drop(guard);
        return Ok((false, false));
    };
    if recheck && legacy.is_installed().await != Ok(true) {
        drop(guard);
        return Ok((false, false));
    }
    if server.install_launch(&launch).await.is_ok() {
        cleanup(guard, launch.command).await;
        let _ = legacy.remove_owned().await;
        return Ok((true, true));
    }
    drop(guard);
    Ok((false, false))
}

#[allow(clippy::too_many_arguments)]
async fn refresh_desktop_daemon<
    O: LoginOwner,
    G,
    AG: std::future::Future<Output = Result<G, Failure>>,
    BL: std::future::Future<Output = Result<Launch, Failure>>,
    CL: std::future::Future<Output = ()>,
>(
    server: &O,
    legacy: Option<&O>,
    recheck: bool,
    owns_target: impl Fn(Option<&std::path::Path>) -> bool,
    acquire_guard: impl FnOnce() -> AG,
    build_launch: impl FnOnce(&G) -> BL,
    cleanup: impl FnOnce(G, String) -> CL,
) {
    let server_entry = match server.entry().await {
        Ok(entry) => entry,
        Err(_) => return,
    };
    let server_on = match server_entry {
        InstalledEntry::Owned { target } => {
            if !owns_target(target.as_deref()) {
                return;
            }
            true
        }
        InstalledEntry::Absent => false,
    };
    let legacy_on = if !server_on && let Some(leg) = legacy { leg.is_installed().await == Ok(true) } else { false };
    if !server_on && !legacy_on {
        return;
    }
    if server_on {
        // The server's own unit: clear a remembered failure (a start-limit lock-out) before
        // the rebuild, so a failed rebuild still clears it. This process is the server, so
        // the unit is never started here; it starts on the next boot.
        let _ = server.reset_failed().await;
    }
    let Ok(stage_guard) = acquire_guard().await else { return };
    if server_on {
        if let Some(launch) = refresh_server_locked(server, recheck, &owns_target, || build_launch(&stage_guard)).await
        {
            cleanup(stage_guard, launch.command).await;
            if let Some(legacy) = legacy
                && legacy.is_installed().await == Ok(true)
            {
                let _ = legacy.remove_owned().await;
            }
        } else {
            drop(stage_guard);
        }
    } else if let Some(legacy) = legacy {
        let _ = migrate_owners_async(legacy, server, stage_guard, recheck, build_launch, cleanup).await;
    }
}

#[cfg(test)]
async fn migrate_owners<O: LoginOwner>(
    legacy: &O,
    server: &O,
    build_launch: impl FnOnce() -> Result<Launch, Failure>,
) -> Result<(bool, bool), Failure> {
    migrate_owners_async(
        legacy,
        server,
        (),
        true,
        |()| std::future::ready(build_launch()),
        |(), _| std::future::ready(()),
    )
    .await
}

pub(super) async fn read(State(app): State<Shared>) -> Result<Json<Value>, Error> {
    if crate::config::desktop_daemon() {
        let spec = folder::current(&app);
        let Some((spec, server)) = spec.and_then(|spec| host_owner(spec).map(|server| (spec, server))) else {
            return Ok(Json(json!({"state":"unavailable"})));
        };
        return run_serialized(SERIAL.clone(), async move {
            let on = if let Some(legacy) = legacy_owner(spec) {
                if server.installed().await? {
                    if legacy.installed().await == Ok(true) {
                        let _ = legacy.remove().await;
                    }
                    true
                } else if legacy.installed().await == Ok(true) {
                    match acquire_stage_guard_async(appimage_stage::GuardMode::Opportunistic).await {
                        Ok(stage_guard) => {
                            let (installed, _) = migrate_owners_async(
                                &legacy,
                                &server,
                                stage_guard,
                                cfg!(target_os = "linux"),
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
        let spec = folder::current(&app).ok_or(Failure::Unavailable)?;
        let server = host_owner(spec).ok_or(Failure::Unavailable)?;
        return run_serialized(SERIAL.clone(), async move {
            principal.live()?;
            if enabled {
                let stage_guard = acquire_stage_guard_async(appimage_stage::GuardMode::Enable).await?;
                let launch = server_launch_locked_async(stage_guard.as_ref()).await?;
                server.install(&launch).await?;
                cleanup_locked_async(stage_guard.as_ref(), Some(&launch.command)).await;
                drop(stage_guard);
                if let Some(legacy) = legacy_owner(spec) {
                    let _ = legacy.remove().await;
                }
            } else {
                let stage_guard = acquire_stage_guard_async(appimage_stage::GuardMode::Disable).await?;
                server.remove().await?;
                cleanup_locked_async(stage_guard.as_ref(), None).await;
                drop(stage_guard);
                if let Some(legacy) = legacy_owner(spec) {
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
        let Some(spec) = folder::current(app) else { return };
        let Some(server) = host_owner(spec) else { return };
        tokio::spawn(async move {
            let _guard = SERIAL.clone().lock_owned().await;
            let Ok(current_exe) = std::env::current_exe() else { return };
            let appdir = std::env::var_os("APPDIR");
            let xdg = std::env::var_os("XDG_DATA_HOME");
            let home = std::env::var_os("HOME");
            let legacy = legacy_owner(spec);
            refresh_desktop_daemon(
                &server,
                legacy.as_ref(),
                cfg!(target_os = "linux"),
                |target| {
                    should_refresh_target(target, &current_exe, appdir.as_deref(), xdg.as_deref(), home.as_deref())
                },
                || acquire_stage_guard_async(appimage_stage::GuardMode::Opportunistic),
                |g| server_launch_locked_async(g.as_ref()),
                |g, cmd| async move {
                    cleanup_locked_async(g.as_ref(), Some(&cmd)).await;
                    drop(g);
                },
            )
            .await;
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
#[path = "login_start_tests.rs"]
mod tests;
