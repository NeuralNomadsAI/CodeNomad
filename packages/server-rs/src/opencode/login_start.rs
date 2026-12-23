use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode as Status,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Error, Shared, auth_types::Principal, error};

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

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn is_appimage_exe(
    exe: &std::path::Path,
    appimage_env: Option<&std::ffi::OsStr>,
    appdir_env: Option<&std::ffi::OsStr>,
) -> bool {
    if appimage_env.is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if let Some(dir) = appdir_env.filter(|v| !v.is_empty())
        && exe.starts_with(std::path::Path::new(dir))
    {
        return true;
    }
    exe.to_string_lossy().starts_with("/tmp/.mount_")
}

fn stage_linux_appimage_binary(
    exe: &std::path::Path,
    xdg_data_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Result<std::path::PathBuf, Failure> {
    use std::{io::Write, path::PathBuf};
    let base = match xdg_data_home.filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(dir) => dir,
        None => {
            let home =
                home.filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()).ok_or(Failure::Failed)?;
            home.join(".local").join("share")
        }
    };
    let bin_dir = base.join("CodeNomad").join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|_| Failure::Failed)?;
    let target = bin_dir.join("codenomad-rs");
    if let Ok(meta) = std::fs::symlink_metadata(&target)
        && (!meta.is_file() || meta.file_type().is_symlink())
    {
        return Err(Failure::Failed);
    }
    let bytes = std::fs::read(exe).map_err(|_| Failure::Failed)?;
    if std::fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
        let temporary = bin_dir.join(format!(".codenomad-rs.{}.tmp", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o700);
        }
        let mut file = options.open(&temporary).map_err(|_| Failure::Failed)?;
        let res = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        let res = res.and_then(|_| std::fs::rename(&temporary, &target));
        if res.is_err() {
            let _ = std::fs::remove_file(&temporary);
            return Err(Failure::Failed);
        }
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(target)
}

fn server_launch() -> Result<Launch, Failure> {
    let exe = std::env::current_exe().map_err(|_| Failure::Failed)?;
    let path = if cfg!(target_os = "linux")
        && is_appimage_exe(&exe, std::env::var_os("APPIMAGE").as_deref(), std::env::var_os("APPDIR").as_deref())
    {
        stage_linux_appimage_binary(
            &exe,
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )?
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

trait LoginOwner {
    async fn is_installed(&self) -> Result<bool, Failure>;
    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure>;
    async fn remove_owned(&self) -> Result<(), Failure>;
}

/// Returns `(server_installed, freshly_installed)` so callers avoid redundant host probes/writes.
async fn migrate_owners<O: LoginOwner>(
    legacy: &O,
    server: &O,
    build_launch: impl FnOnce() -> Result<Launch, Failure>,
) -> Result<(bool, bool), Failure> {
    if server.is_installed().await? {
        if legacy.is_installed().await == Ok(true) {
            let _ = legacy.remove_owned().await;
        }
        return Ok((true, false));
    }
    if legacy.is_installed().await != Ok(true) {
        return Ok((false, false));
    }
    let Ok(launch) = build_launch() else { return Ok((false, false)) };
    if server.install_launch(&launch).await.is_ok() {
        let _ = legacy.remove_owned().await;
        return Ok((true, true));
    }
    Ok((false, false))
}

pub(super) async fn read() -> Result<Json<Value>, Error> {
    if crate::config::desktop_daemon() {
        let Some(server) = host_owner(SERVER_SPEC) else { return Ok(Json(json!({"state":"unavailable"}))) };
        let _guard = SERIAL.lock().await;
        let on = if let Some(legacy) = host_owner(OPENCODE_SPEC) {
            migrate_owners(&legacy, &server, server_launch).await?.0
        } else {
            server.installed().await?
        };
        return Ok(status(on));
    }
    let Some(owner) = host_owner(OPENCODE_SPEC) else { return Ok(Json(json!({"state":"unavailable"}))) };
    let _guard = SERIAL.lock().await;
    Ok(status(owner.installed().await?))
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
    if crate::config::desktop_daemon() {
        let server = host_owner(SERVER_SPEC).ok_or(Failure::Unavailable)?;
        let _guard = SERIAL.lock().await;
        principal.live()?;
        if input.enabled {
            server.install(&server_launch()?).await?;
            if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                let _ = legacy.remove().await;
            }
        } else {
            server.remove().await?;
            if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                legacy.remove().await?;
            }
        }
        return Ok(status(server.installed().await?));
    }
    let owner = host_owner(OPENCODE_SPEC).ok_or(Failure::Unavailable)?;
    let _guard = SERIAL.lock().await;
    principal.live()?;
    if input.enabled {
        let selected = selection(&app).await;
        owner.install(&executable(&selected)?).await?;
    } else {
        owner.remove().await?;
    }
    Ok(status(owner.installed().await?))
}

pub(crate) fn refresh(app: &Shared) {
    if crate::config::desktop_daemon() {
        let Some(server) = host_owner(SERVER_SPEC) else { return };
        tokio::spawn(async move {
            let _guard = SERIAL.lock().await;
            let (installed, freshly_installed) = if let Some(legacy) = host_owner(OPENCODE_SPEC) {
                migrate_owners(&legacy, &server, server_launch).await.unwrap_or((false, false))
            } else {
                (server.installed().await == Ok(true), false)
            };
            if installed
                && !freshly_installed
                && let Ok(launch) = server_launch()
            {
                let _ = server.install(&launch).await;
            }
        });
        return;
    }
    let Some(owner) = host_owner(OPENCODE_SPEC) else { return };
    let app = app.clone();
    tokio::spawn(async move {
        let _guard = SERIAL.lock().await;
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

    #[test]
    fn appimage_detection_and_binary_staging_copy_and_update_atomically() {
        use std::ffi::OsStr;
        assert!(is_appimage_exe(
            std::path::Path::new("/usr/bin/codenomad-rs"),
            Some(OsStr::new("/home/u/CodeNomad.AppImage")),
            None,
        ));
        assert!(is_appimage_exe(std::path::Path::new("/tmp/.mount_CodeNomad123/usr/bin/codenomad-rs"), None, None,));
        assert!(is_appimage_exe(
            std::path::Path::new("/opt/mount/usr/bin/codenomad-rs"),
            None,
            Some(OsStr::new("/opt/mount")),
        ));
        assert!(!is_appimage_exe(std::path::Path::new("/usr/bin/codenomad-rs"), None, None));

        let root = crate::shared::test_dir("login-start-appimage");
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source-bin");
        let xdg = root.join("xdg-data");
        std::fs::write(&source, b"version-1").unwrap();

        let staged = stage_linux_appimage_binary(&source, Some(xdg.as_os_str()), None).unwrap();
        assert_eq!(staged, xdg.join("CodeNomad").join("bin").join("codenomad-rs"));
        assert_eq!(std::fs::read(&staged).unwrap(), b"version-1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777, 0o700);
        }

        // Identical bytes are a no-op; updated bytes atomically replace the staged binary.
        let staged_same = stage_linux_appimage_binary(&source, Some(xdg.as_os_str()), None).unwrap();
        assert_eq!(staged_same, staged);
        std::fs::write(&source, b"version-2").unwrap();
        let staged_updated = stage_linux_appimage_binary(&source, Some(xdg.as_os_str()), None).unwrap();
        assert_eq!(staged_updated, staged);
        assert_eq!(std::fs::read(&staged).unwrap(), b"version-2");

        // Fallback to HOME/.local/share when XDG_DATA_HOME is absent or relative.
        let home = root.join("home");
        let staged_home =
            stage_linux_appimage_binary(&source, Some(OsStr::new("relative/xdg")), Some(home.as_os_str())).unwrap();
        assert_eq!(staged_home, home.join(".local").join("share").join("CodeNomad").join("bin").join("codenomad-rs"));

        // Refuse staging when the target path is a directory (or non-file).
        let blocked = root.join("blocked-xdg");
        std::fs::create_dir_all(blocked.join("CodeNomad").join("bin").join("codenomad-rs")).unwrap();
        assert_eq!(stage_linux_appimage_binary(&source, Some(blocked.as_os_str()), None), Err(Failure::Failed));

        let _ = std::fs::remove_dir_all(&root);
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
}
