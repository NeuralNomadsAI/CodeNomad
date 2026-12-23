//! Autonomous detached desktop daemon attachment and launch (`--desktop-daemon`).
//!
//! Launches `codenomad-rs` outside any parent Job Object and without `CODENOMAD_NATIVE_PARENT=1`,
//! so closing the CodeNomad window leaves the background server (and OpenCode) running.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use codenomad_client::backend::Backend;

use super::{LaunchConfig, ManagedRenewal, config, runtime};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const VERSION_UPGRADE_GRACE: Duration = Duration::from_secs(5);

pub(crate) struct DetachedHost {
    pub(crate) backend: Backend,
    pub(crate) data_dir: PathBuf,
    pub(crate) url: String,
    pub(crate) cookie_name: String,
    pub(crate) session_id: Option<String>,
    pub(crate) identity: crate::platform::automation::HostIdentity,
}

fn make_identity(config: &LaunchConfig) -> crate::platform::automation::HostIdentity {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let native_identity = format!(
        "rune:{}",
        config::scope_suffix(&config.profile, &config.config_identity)
    );
    let run_id = codenomad_client::http::random_uuid_v4()
        .unwrap_or_else(|_| format!("run-{}-{nonce}", std::process::id()));
    crate::platform::automation::HostIdentity {
        native_identity,
        run_id,
    }
}

fn try_attach_existing(
    data_dir: &Path,
    expected_version: &str,
    allow_version_restart: bool,
    identity: &crate::platform::automation::HostIdentity,
) -> Option<DetachedHost> {
    let record = runtime::read_verified(data_dir)?;
    if allow_version_restart
        && !runtime::versions_match(&record, expected_version)
        && record.attach_token.is_some()
        && runtime::is_server_lock_held(data_dir)
    {
        let _ = runtime::request_graceful_shutdown(data_dir, VERSION_UPGRADE_GRACE);
        return None;
    }
    let meta_server_id = runtime::probe_meta_server_id(record.port)?;
    if record.server_id.is_some() && meta_server_id != record.server_id {
        return None;
    }
    let (backend, cookie_name, session_id) = match record.attach_token.as_deref() {
        Some(token) => {
            let (cookie_name, session_id) = runtime::exchange_attach_token(record.port, token)?;
            let backend =
                Backend::connect_with_session_cookie(&record.url, &cookie_name, &session_id)
                    .ok()?;
            (backend, cookie_name, Some(session_id))
        }
        None => {
            let backend = Backend::unauthenticated(&record.url).ok()?;
            (backend, record.cookie_name.clone(), None)
        }
    };
    Some(DetachedHost {
        backend,
        data_dir: data_dir.to_path_buf(),
        url: record.url,
        cookie_name,
        session_id,
        identity: identity.clone(),
    })
}

fn build_detached_command(config: &LaunchConfig) -> io::Result<Command> {
    if !config.executable.is_absolute() || !config.working_directory.is_absolute() {
        return Err(io::Error::other("Desktop server executable unavailable"));
    }
    let mut command = Command::new(&config.executable);
    command
        .env_clear()
        .envs(&config.environment)
        .current_dir(&config.working_directory)
        .args([
            "serve",
            "--desktop-daemon",
            "--host-from-config",
            "--unrestricted-root",
            "--https",
            "true",
            "--http",
            "true",
        ])
        .env("CLI_CONFIG", &config.config_file)
        .env("CODENOMAD_PROFILE", &config.profile)
        .env("CODENOMAD_UPDATE_CHANNEL", &config.profile)
        .env("CODENOMAD_PROFILE_CONFIG_IDENTITY", &config.config_identity)
        .env(
            "CODENOMAD_NATIVE_BROWSER_AUTOMATION",
            if cfg!(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            )) {
                "1"
            } else {
                "0"
            },
        )
        .env_remove("CODENOMAD_NATIVE_PARENT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if config.ephemeral_ports {
        command.args(["--http-port", "0", "--https-port", "0"]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    Ok(command)
}

fn spawn_detached(config: &LaunchConfig) -> io::Result<Child> {
    build_detached_command(config)?.spawn()
}

/// Attaches to an already-running autonomous desktop daemon for `config`'s data directory, or
/// spawns one detached and waits until its verified `runtime.json` is live.
pub(crate) fn connect_or_start(
    config: &LaunchConfig,
    stopping: &AtomicBool,
) -> io::Result<DetachedHost> {
    if stopping.load(Ordering::SeqCst) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Backend startup cancelled",
        ));
    }
    let data_dir = config
        .config_file
        .parent()
        .ok_or_else(|| io::Error::other("Server data directory unavailable"))?;
    let expected_version = crate::platform::updater::current_app_version();
    let identity = make_identity(config);

    if let Some(host) = try_attach_existing(data_dir, expected_version, true, &identity) {
        return Ok(host);
    }

    let mut spawned = if !runtime::is_server_lock_held(data_dir) {
        Some(spawn_detached(config)?)
    } else {
        None
    };

    let deadline = Instant::now() + config.startup_timeout;
    let mut respawned = false;
    loop {
        if stopping.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Backend startup cancelled",
            ));
        }
        if let Some(host) = try_attach_existing(data_dir, expected_version, false, &identity) {
            return Ok(host);
        }
        if let Some(child) = spawned.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            spawned = None;
            if !runtime::is_server_lock_held(data_dir) {
                return Err(io::Error::other(format!(
                    "Desktop server exited before becoming ready ({status})"
                )));
            }
        } else if spawned.is_none() && !respawned && !runtime::is_server_lock_held(data_dir) {
            // The competing daemon exited before publishing runtime.json; take over once.
            respawned = true;
            spawned = Some(spawn_detached(config)?);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Timed out waiting for desktop server to become ready",
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Renews a managed local session against an autonomous desktop daemon via `<data>/runtime.json`.
pub(crate) fn renew_session(data_dir: &Path) -> ManagedRenewal {
    let Some(record) = runtime::read_verified(data_dir) else {
        return ManagedRenewal::Transient;
    };
    let Some(token) = record.attach_token.as_deref() else {
        return ManagedRenewal::Denied;
    };
    let Some((cookie_name, session_id)) = runtime::exchange_attach_token(record.port, token) else {
        return if runtime::probe_meta_server_id(record.port).is_some() {
            ManagedRenewal::Denied
        } else {
            ManagedRenewal::Transient
        };
    };
    match Backend::connect_with_session_cookie(&record.url, &cookie_name, &session_id) {
        Ok(backend) => ManagedRenewal::Renewed(backend),
        Err(_) => ManagedRenewal::Transient,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn detached_command_uses_desktop_daemon_without_native_parent() {
        let exe = std::env::current_exe().unwrap();
        let root =
            std::env::temp_dir().join(format!("codenomad-detached-cmd-{}", std::process::id()));
        let cfg = LaunchConfig::explicit(
            exe,
            root.clone(),
            root.join("config.yaml"),
            "stable",
            BTreeMap::new(),
        )
        .unwrap();
        let cmd = build_detached_command(&cfg).unwrap();
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"serve".to_owned()));
        assert!(args.contains(&"--desktop-daemon".to_owned()));
        assert!(args.contains(&"--host-from-config".to_owned()));
        let envs: Vec<_> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|x| x.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(
            !envs
                .iter()
                .any(|(k, v)| k == "CODENOMAD_NATIVE_PARENT" && v.is_some()),
            "detached daemon must not set CODENOMAD_NATIVE_PARENT"
        );
    }
}
