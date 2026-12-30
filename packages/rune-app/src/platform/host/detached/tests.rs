use super::*;
use std::collections::BTreeMap;

#[test]
fn detached_command_uses_desktop_daemon_without_native_parent() {
    let exe = std::env::current_exe().unwrap();
    let root = std::env::temp_dir().join(format!("codenomad-detached-cmd-{}", std::process::id()));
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

fn hold_lock(dir: &Path) -> std::fs::File {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let file = options.open(dir.join(runtime::LOCK_FILE)).unwrap();
    #[cfg(not(windows))]
    file.try_lock().unwrap();
    file
}

fn write_record(dir: &Path, port: u16, start_id: &str) {
    write_record_of(dir, port, start_id, std::process::id());
}

fn write_record_of(dir: &Path, port: u16, start_id: &str, pid: u32) {
    let record = serde_json::json!({
        "version": 1,
        "pid": pid,
        "startId": start_id,
        "url": format!("http://127.0.0.1:{port}"),
        "serverId": "srv-a",
        "serverVersion": "2.0.8",
        "cookieName": "codenomad_session",
        "attachToken": "tok-a"
    });
    std::fs::write(dir.join(runtime::RUNTIME_FILE), record.to_string()).unwrap();
}

fn config_for(executable: PathBuf, dir: &Path) -> LaunchConfig {
    LaunchConfig::explicit(
        executable,
        dir.to_path_buf(),
        dir.join("config.yaml"),
        "stable",
        BTreeMap::new(),
    )
    .unwrap()
}

fn loopback() -> (std::net::TcpListener, u16) {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

#[test]
fn rejoin_starts_nothing_after_a_deliberate_stop() {
    let dir = temp_dir("rejoin-stopped");
    // Starting this one fails with NotFound.
    let config = config_for(dir.join("absent-server"), &dir);
    let failure = || {
        let result = rejoin(&config, &AtomicBool::new(false));
        result.map(|_| ()).unwrap_err().kind()
    };
    assert_eq!(failure(), io::ErrorKind::NotConnected);
    // A dead server leaves its record: a start is tried.
    write_record(&dir, 9, "start-dead");
    assert_eq!(failure(), io::ErrorKind::NotFound);
    // A stopping server answers nothing while it still has both, then removes the record
    // and releases the lock.
    let (listener, port) = loopback();
    write_record(&dir, port, "start-stopping");
    let lock = hold_lock(&dir);
    let record = dir.join(runtime::RUNTIME_FILE);
    let server = std::thread::spawn(move || {
        // Past the first attempt: the window is waiting.
        for _ in 0..4 {
            drop(listener.accept().unwrap());
        }
        std::fs::remove_file(record).unwrap();
        drop(lock);
    });
    assert_eq!(failure(), io::ErrorKind::NotConnected);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn retry_never_joins_the_silent_server_it_asked_to_stop() {
    use std::io::{Read, Write};

    let dir = temp_dir("retry-silent");
    let (listener, port) = loopback();
    write_record(&dir, port, "start-silent");
    let lock = hold_lock(&dir);
    let stop = dir.join(runtime::STOP_FILE);
    let asked = stop.clone();
    // Silent until asked to stop, then it answers again.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            if asked.exists() {
                let _ = stream.read(&mut [0; 1024]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"authenticated\":true}");
            }
        }
    });
    let record = dir.join(runtime::RUNTIME_FILE);
    let begun = Instant::now();
    let server = std::thread::spawn(move || {
        while !stop.exists() {
            std::thread::sleep(POLL_INTERVAL);
        }
        let silence = begun.elapsed();
        std::thread::sleep(Duration::from_millis(500));
        std::fs::remove_file(record).unwrap();
        drop(lock);
        silence
    });
    // Starting this one fails with NotFound: a new server was tried.
    let config = config_for(dir.join("absent-server"), &dir);
    let failure = replace_or_start(&config, &AtomicBool::new(false))
        .map(|_| ())
        .unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::NotFound);
    assert!(server.join().unwrap() >= SILENCE);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_window_closing_during_the_attach_starts_nothing() {
    let dir = temp_dir("rejoin-closing");
    let (listener, port) = loopback();
    write_record(&dir, port, "start-dead");
    let stopping = std::sync::Arc::new(AtomicBool::new(false));
    let window = stopping.clone();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        window.store(true, Ordering::SeqCst);
        drop(stream);
    });
    // Starting this one fails with NotFound.
    let config = config_for(dir.join("absent-server"), &dir);
    let failure = rejoin(&config, &stopping).map(|_| ()).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in server that only writes its process id to `pid`.
#[cfg(unix)]
fn idle_server(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("server.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho $$ > pid.tmp\nmv pid.tmp pid\nexec sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
fn pid_of(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(unix)]
fn signal(signal: &str, pid: u32) -> bool {
    Command::new("kill")
        .args([signal, &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[cfg(unix)]
#[test]
fn a_server_still_unpublished_when_its_window_closes_is_ended() {
    let dir = temp_dir("rejoin-slow");
    let (listener, port) = loopback();
    write_record(&dir, port, "start-dead");
    let stopping = std::sync::Arc::new(AtomicBool::new(false));
    let (window, data_dir) = (stopping.clone(), dir.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if pid_of(&data_dir).is_some() {
                window.store(true, Ordering::SeqCst);
            }
            drop(stream);
        }
    });

    let config = config_for(idle_server(&dir), &dir);
    let failure = rejoin(&config, &stopping).map(|_| ()).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    assert!(!signal("-0", pid_of(&dir).unwrap()), "the server runs on");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Silent until the started stand-in runs; `publish` then gets its process id, and the listener
/// answers one attach.
#[cfg(unix)]
fn serve_once_started(
    listener: std::net::TcpListener,
    dir: &Path,
    publish: impl Fn(u32) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    use std::io::{Read, Write};

    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        let mut published = false;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 1024];
            let length = stream.read(&mut request).unwrap();
            if !published {
                if let Some(pid) = pid_of(&dir) {
                    published = true;
                    publish(pid);
                }
            } else if request[..length].starts_with(b"POST /api/auth/token") {
                stream.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=new; HttpOnly\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            } else if request[..length].starts_with(b"GET /api/meta") {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"serverId\":\"srv-a\"}",
                    )
                    .unwrap();
                break;
            }
        }
    })
}

#[cfg(unix)]
#[test]
fn rejoin_waits_for_the_server_it_started_though_the_window_stops() {
    let dir = temp_dir("rejoin-stopping");
    let script = idle_server(&dir);
    let (listener, port) = loopback();
    write_record(&dir, port, "start-dead");
    let stopping = std::sync::Arc::new(AtomicBool::new(false));
    let (window, data_dir) = (stopping.clone(), dir.clone());
    // The window stops, and the server publishes.
    let server = serve_once_started(listener, &dir, move |pid| {
        window.store(true, Ordering::SeqCst);
        write_record_of(&data_dir, port, "start-new", pid);
    });

    let host = rejoin(&config_for(script, &dir), &stopping).unwrap();
    assert_eq!(host.start_id, "start-new");
    server.join().unwrap();
    // Published: never ended.
    let pid = pid_of(&dir).unwrap();
    assert!(signal("-0", pid));
    signal("-KILL", pid);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_server_another_one_beat_is_ended() {
    let dir = temp_dir("rejoin-beaten");
    let script = idle_server(&dir);
    let (listener, port) = loopback();
    write_record(&dir, port, "start-dead");
    let data_dir = dir.clone();
    // Another window's server publishes first.
    let server = serve_once_started(listener, &dir, move |_| {
        write_record_of(&data_dir, port, "start-other", std::process::id());
    });

    let host = rejoin(&config_for(script, &dir), &AtomicBool::new(false)).unwrap();
    assert_eq!(host.start_id, "start-other");
    server.join().unwrap();
    let pid = pid_of(&dir).unwrap();
    // Reaped on another thread.
    let ended = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        !signal("-0", pid)
    });
    assert!(ended, "the beaten server runs on");
    let _ = std::fs::remove_dir_all(&dir);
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
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};

    let dir = temp_dir("version-restart");
    let lock_file = hold_lock(&dir);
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
