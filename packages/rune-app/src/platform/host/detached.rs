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

/// The launch path for a window that lost its server. It never stops a running server of another
/// version: an open window joins it.
pub(crate) fn rejoin(config: &LaunchConfig, stopping: &AtomicBool) -> io::Result<DetachedHost> {
    attach_or_start(config, stopping, false)
}

fn attach_or_start(
    config: &LaunchConfig,
    stopping: &AtomicBool,
    allow_version_restart: bool,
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

    if let Some(host) =
        try_attach_existing(data_dir, expected_version, allow_version_restart, &identity)
    {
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
            reap_in_background(spawned);
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Backend startup cancelled",
            ));
        }
        if let Some(host) = try_attach_existing(data_dir, expected_version, false, &identity) {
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
            spawned = Some(spawn_detached(config)?);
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

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "codenomad-detached-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_identity() -> crate::platform::automation::HostIdentity {
        crate::platform::automation::HostIdentity {
            native_identity: "rune:test".to_owned(),
            run_id: "run-test".to_owned(),
        }
    }

    #[test]
    fn try_attach_existing_exchanges_token_before_authenticated_meta() {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let dir = temp_dir("attach-token");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-a",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-a",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": "tok-a"
        });
        std::fs::write(
            dir.join(runtime::RUNTIME_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n1 = s1.read(&mut buf).unwrap();
            let req1 = String::from_utf8_lossy(&buf[..n1]);
            assert!(req1.starts_with("POST /api/auth/token HTTP/1.1"));
            assert!(req1.contains("X-CodeNomad-Expected-Server-Id: srv-a\r\n"));
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=sess-a; HttpOnly\r\nContent-Length: 2\r\n\r\n{}",
            )
            .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let n2 = s2.read(&mut buf).unwrap();
            let req2 = String::from_utf8_lossy(&buf[..n2]);
            assert!(req2.starts_with("GET /api/meta HTTP/1.1"));
            assert!(req2.contains("Cookie: codenomad_session=sess-a\r\n"));
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"serverId\":\"srv-a\"}")
                .unwrap();
        });

        let host = try_attach_existing(&dir, "2.0.8", false, &test_identity()).unwrap();
        assert_eq!(host.cookie_name, "codenomad_session");
        assert_eq!(host.session_id.as_deref(), Some("sess-a"));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn try_attach_existing_without_token_probes_public_auth_status() {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let dir = temp_dir("attach-password");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-pw",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-pw",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": null
        });
        std::fs::write(
            dir.join(runtime::RUNTIME_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /api/auth/status HTTP/1.1"));
            assert!(req.contains("X-CodeNomad-Expected-Server-Id: srv-pw\r\n"));
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 23\r\n\r\n{\"authenticated\":false}")
                .unwrap();
        });

        let host = try_attach_existing(&dir, "2.0.8", false, &test_identity()).unwrap();
        assert_eq!(host.session_id, None);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_attach_token_opens_the_window_without_a_session() {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let dir = temp_dir("attach-revoked");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-revoked",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-pw",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": "revoked-tok"
        });
        std::fs::write(
            dir.join(runtime::RUNTIME_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let server = std::thread::spawn(move || {
            for (path, reply) in [
                (
                    "POST /api/auth/token",
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
                ),
                (
                    "GET /api/auth/status",
                    "HTTP/1.1 200 OK\r\nContent-Length: 23\r\n\r\n{\"authenticated\":false}",
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 1024];
                let n = stream.read(&mut buf).unwrap();
                assert!(String::from_utf8_lossy(&buf[..n]).starts_with(path));
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });

        let host = try_attach_existing(&dir, "2.0.8", false, &test_identity());
        assert_eq!(host.expect("attached").session_id, None);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renew_session_classifies_denied_via_public_auth_status() {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let dir = temp_dir("renew-denied");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-r",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-r",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": "revoked-tok"
        });
        std::fs::write(
            dir.join(runtime::RUNTIME_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = s1.read(&mut buf).unwrap();
            s1.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let n2 = s2.read(&mut buf).unwrap();
            let req2 = String::from_utf8_lossy(&buf[..n2]);
            assert!(req2.starts_with("GET /api/auth/status HTTP/1.1"));
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 23\r\n\r\n{\"authenticated\":false}")
                .unwrap();
        });

        let (outcome, session) = renew_session(&dir);
        assert!(matches!(outcome, ManagedRenewal::Denied));
        assert!(session.is_none());
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn try_attach_existing_stops_a_server_of_another_version() {
        use std::fs::OpenOptions;
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let dir = temp_dir("version-restart");
        let lock_path = dir.join(runtime::LOCK_FILE);
        let lock_file = {
            let mut opts = OpenOptions::new();
            opts.read(true).write(true).create(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                opts.share_mode(0);
            }
            let file = opts.open(&lock_path).unwrap();
            #[cfg(not(windows))]
            file.try_lock().unwrap();
            file
        };
        assert!(runtime::is_server_lock_held(&dir));

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-old",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-old",
            "serverVersion": "2.0.7",
            "cookieName": "codenomad_session",
            "attachToken": "tok-upgrade"
        });
        let runtime_path = dir.join(runtime::RUNTIME_FILE);
        std::fs::write(&runtime_path, serde_json::to_vec(&record).unwrap()).unwrap();

        let server_runtime = runtime_path.clone();
        let server = std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            let (mut s, _) = listener.accept().unwrap();
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("POST /api/auth/token HTTP/1.1"));
            s.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=up; HttpOnly\r\nContent-Length: 2\r\n\r\n{}",
            )
            .unwrap();
            drop(s);

            let (mut s, _) = listener.accept().unwrap();
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("POST /api/host/shutdown HTTP/1.1"));
            assert!(req.contains("Cookie: codenomad_session=up\r\n"));
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            let _ = std::fs::remove_file(&server_runtime);
            drop(lock_file);
        });

        assert!(try_attach_existing(&dir, "2.0.8", true, &test_identity()).is_none());
        assert!(!runtime_path.exists());
        assert!(!runtime::is_server_lock_held(&dir));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
