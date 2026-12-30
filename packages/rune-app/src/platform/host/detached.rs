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
/// What a closing window gives a server it is starting again to publish, before ending it. With
/// one attach already under way, this stays within what `settle_server_starts` allows.
const CLOSING_GRACE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 7 });
/// How long a server that other windows may use stays silent before Retry stops it.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

pub(crate) struct DetachedHost {
    pub(crate) backend: Backend,
    pub(crate) data_dir: PathBuf,
    pub(crate) url: String,
    pub(crate) cookie_name: String,
    pub(crate) session_id: Option<String>,
    pub(crate) identity: crate::platform::automation::HostIdentity,
    pub(crate) start_id: String,
}

pub(crate) struct RenewedSession {
    pub(crate) start_id: String,
    pub(crate) url: String,
    pub(crate) cookie_name: String,
    pub(crate) session_id: String,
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
    let expected_server_id = record.server_id.as_deref();
    // A server that refuses the published token, or publishes none, asks for its password instead.
    let exchanged = record
        .attach_token
        .as_deref()
        .and_then(|token| runtime::exchange_attach_token(record.port, token, expected_server_id));
    let (backend, cookie_name, session_id) = match exchanged {
        Some((cookie_name, session_id)) => {
            let cookie_pair = format!("{cookie_name}={session_id}");
            let meta_server_id = runtime::probe_meta_server_id(record.port, &cookie_pair)?;
            if record.server_id.is_some() && meta_server_id != record.server_id {
                return None;
            }
            let backend =
                Backend::connect_with_session_cookie(&record.url, &cookie_name, &session_id)
                    .ok()?;
            (backend, cookie_name, Some(session_id))
        }
        None => {
            if !runtime::probe_auth_status(record.port, expected_server_id) {
                return None;
            }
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
        start_id: record.start_id,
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
        .env_remove("CODENOMAD_NATIVE_PARENT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if config.ephemeral_ports {
        command.args(["--http-port", "0", "--https-port", "0"]);
    }
    Ok(command)
}

fn spawn_detached(config: &LaunchConfig) -> io::Result<Child> {
    let mut command = build_detached_command(config)?;
    codenomad_host_process::spawn_detached(&mut command)
}

fn reap_in_background(spawned: Option<Child>) {
    #[cfg(unix)]
    if let Some(mut child) = spawned {
        let _ = std::thread::Builder::new()
            .name("codenomad-daemon-reaper".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }
    #[cfg(not(unix))]
    let _ = spawned;
}

/// Attaches to an already-running autonomous desktop daemon for `config`'s data directory, or
/// spawns one detached and waits until its verified `runtime.json` is live.
pub(crate) fn connect_or_start(
    config: &LaunchConfig,
    stopping: &AtomicBool,
) -> io::Result<DetachedHost> {
    attach_or_start(config, stopping, true)
}

/// Retry after a failed start. A server that holds the profile and stays silent for `SILENCE` is
/// asked to stop, which it does by itself when hung. It is never attached to after that: the launch
/// path runs once it is gone.
pub(crate) fn replace_or_start(
    config: &LaunchConfig,
    stopping: &AtomicBool,
) -> io::Result<DetachedHost> {
    if let Some(data_dir) = config.config_file.parent()
        && let Some(silent) = runtime::read_verified(data_dir)
    {
        let present = || {
            runtime::is_server_lock_held(data_dir)
                && runtime::read_verified(data_dir).is_some_and(|r| r.start_id == silent.start_id)
        };
        let mut deadline = Instant::now() + SILENCE;
        let mut condemned = false;
        while present() {
            if stopping.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            if !condemned && !matches!(renew_session(data_dir).0, ManagedRenewal::Transient) {
                break;
            }
            // The check took seconds: another window may have started a healthy server meanwhile.
            if Instant::now() >= deadline && present() {
                if condemned {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Timed out waiting for the silent desktop server to stop",
                    ));
                }
                condemned = true;
                deadline = Instant::now() + config.startup_timeout;
                let _ = runtime::request_graceful_shutdown(data_dir, Duration::ZERO);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
    connect_or_start(config, stopping)
}

/// The launch path for a window that lost its server. It never stops a running server of another
/// version (an open window joins it) and never starts one that no record shows to have died.
pub(crate) fn rejoin(config: &LaunchConfig, stopping: &AtomicBool) -> io::Result<DetachedHost> {
    attach_or_start(config, stopping, false)
}

fn attach_or_start(
    config: &LaunchConfig,
    stopping: &AtomicBool,
    launching: bool,
) -> io::Result<DetachedHost> {
    if stopping.load(Ordering::SeqCst) {
        return Err(cancelled());
    }
    let data_dir = config
        .config_file
        .parent()
        .ok_or_else(|| io::Error::other("Server data directory unavailable"))?;
    let expected_version = crate::platform::updater::current_app_version();
    let identity = make_identity(config);

    if let Some(host) = try_attach_existing(data_dir, expected_version, launching, &identity) {
        return Ok(host);
    }

    // Nothing is started for a closing window, nor again after a deliberate stop. A server that
    // stops removes its record before it releases the lock: callers read the lock first.
    let start = || {
        if stopping.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        if !launching && runtime::read_verified(data_dir).is_none() {
            return Err(server_stopped());
        }
        spawn_detached(config)
    };
    let mut spawned = if runtime::is_server_lock_held(data_dir) {
        None
    } else {
        Some(start()?)
    };

    let deadline = Instant::now() + config.startup_timeout;
    let mut respawned = false;
    let mut closing = None;
    loop {
        if stopping.load(Ordering::SeqCst) {
            let Some(child) = spawned.as_mut().filter(|_| !launching) else {
                reap_in_background(spawned);
                return Err(cancelled());
            };
            // A server this window starts again is waited for, so that the next launch finds
            // it once published. One still unpublished after the grace would outlive the window.
            if matches!(child.try_wait(), Ok(None))
                && runtime::read_verified(data_dir).is_none_or(|record| record.pid != child.id())
            {
                if closing.get_or_insert_with(Instant::now).elapsed() >= CLOSING_GRACE {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(cancelled());
                }
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
        }
        if let Some(host) = try_attach_existing(data_dir, expected_version, false, &identity) {
            // Another window's server answered. Ours, still starting, would take the lock once
            // that one stops, and serve after a deliberate stop.
            if let Some(child) = spawned.as_mut()
                && runtime::read_verified(data_dir).is_some_and(|record| record.pid != child.id())
            {
                let _ = child.kill();
            }
            reap_in_background(spawned);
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
            spawned = Some(start()?);
        }
        if Instant::now() >= deadline {
            reap_in_background(spawned);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Timed out waiting for desktop server to become ready",
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Backend startup cancelled")
}

fn server_stopped() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "Desktop server stopped")
}

/// Renews a managed local session against an autonomous desktop daemon via `<data>/runtime.json`.
pub(crate) fn renew_session(data_dir: &Path) -> (ManagedRenewal, Option<RenewedSession>) {
    let Some(record) = runtime::read_verified(data_dir) else {
        return (ManagedRenewal::Transient, None);
    };
    let expected_server_id = record.server_id.as_deref();
    let Some(token) = record.attach_token.as_deref() else {
        return (ManagedRenewal::Denied, None);
    };
    let Some((cookie_name, session_id)) =
        runtime::exchange_attach_token(record.port, token, expected_server_id)
    else {
        let outcome = if runtime::probe_auth_status(record.port, expected_server_id) {
            ManagedRenewal::Denied
        } else {
            ManagedRenewal::Transient
        };
        return (outcome, None);
    };
    match Backend::connect_with_session_cookie(&record.url, &cookie_name, &session_id) {
        Ok(backend) => (
            ManagedRenewal::Renewed(backend),
            Some(RenewedSession {
                start_id: record.start_id,
                url: record.url,
                cookie_name,
                session_id,
            }),
        ),
        Err(_) => (ManagedRenewal::Transient, None),
    }
}

#[cfg(test)]
mod tests;
