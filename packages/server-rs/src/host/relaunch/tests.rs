use super::*;
use std::net::IpAddr;

fn sample_tls(port: u16, fallback: bool) -> TlsSettings {
    TlsSettings {
        bind: Bind { ip: IpAddr::from([127, 0, 0, 1]), port, fallback },
        name: "localhost".into(),
        dir: PathBuf::from("tls"),
        files: Default::default(),
        sans: String::new(),
    }
}

#[test]
fn only_the_windows_launcher_is_trusted_to_start_the_server_again() {
    let root = crate::shared::test_dir("relaunch-modes");
    let exe = root.join("codenomad-rs");
    let missing_exe = root.join("missing-codenomad-rs");
    std::fs::write(&exe, b"bin").unwrap();

    assert_eq!(restart_mode_for(false, false, false, Some(&exe)), Err("not_standalone"));
    assert_eq!(restart_mode_for(true, true, false, Some(&exe)), Err("desktop_managed"));
    assert_eq!(restart_mode_for(true, false, false, None), Err("exe_unavailable"));
    assert_eq!(restart_mode_for(true, false, false, Some(&missing_exe)), Err("exe_unavailable"));
    assert_eq!(restart_mode_for(true, false, true, Some(&missing_exe)), Err("exe_unavailable"));
    // A shell, a container or a foreign service manager may never start it again.
    assert_eq!(restart_mode_for(true, false, false, Some(&exe)), Ok(RestartMode::SelfRelaunch));
    assert_eq!(restart_mode_for(true, false, true, Some(&exe)), Ok(RestartMode::SupervisorExit));
    // Once drained, a missing executable keeps the mode: the restart fails loudly, never exits 0.
    assert_eq!(exit_mode_for(true, false, false, Some(&missing_exe)), Ok(RestartMode::SelfRelaunch));
    assert_eq!(exit_mode_for(true, false, true, Some(&missing_exe)), Ok(RestartMode::SupervisorExit));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn is_serve_command_matches_only_serve_invocations() {
    let args = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert!(is_serve_command(&args(&[])));
    assert!(is_serve_command(&args(&["serve"])));
    assert!(is_serve_command(&args(&["serve", "--desktop-daemon", "--host-from-config"])));
    assert!(is_serve_command(&args(&["--https", "true"])));
    assert!(is_serve_command(&args(&["serve", "--", "--help"])));

    assert!(!is_serve_command(&args(&["opencode", "install"])));
    assert!(!is_serve_command(&args(&["upgrade", "stable"])));
    assert!(!is_serve_command(&args(&["pair", "--status"])));
    assert!(!is_serve_command(&args(&["/tmp/workspace", "9898"])));
    assert!(!is_serve_command(&args(&["--help"])));
    assert!(!is_serve_command(&args(&["-h"])));
    assert!(!is_serve_command(&args(&["--version"])));
    assert!(!is_serve_command(&args(&["-v"])));
    assert!(!is_serve_command(&args(&["serve", "--upgrade"])));
    assert!(!is_serve_command(&args(&["serve", "--upgrade=preview"])));
    assert!(!is_serve_command(&args(&["--remove-login-entry", "/tmp/folder"])));
}

#[test]
fn shutdown_intent_lets_second_restart_succeed_and_shutdown_always_win() {
    let intent = ShutdownIntent::new();
    assert!(!intent.restart_requested());
    assert!(!intent.shutdown_requested());
    assert_eq!(intent.request_restart(), RestartRequest::Started);
    assert!(intent.restart_requested());
    assert_eq!(intent.request_restart(), RestartRequest::AlreadyRestarting);
    assert!(intent.restart_requested());

    // Shutdown after restart overrides restart.
    intent.request_shutdown();
    assert!(!intent.restart_requested());
    assert!(intent.shutdown_requested());
    assert_eq!(intent.request_restart(), RestartRequest::BlockedByShutdown);
    assert!(!intent.restart_requested());

    // Shutdown first blocks a later restart.
    let shutdown_first = ShutdownIntent::new();
    shutdown_first.request_shutdown();
    assert_eq!(shutdown_first.request_restart(), RestartRequest::BlockedByShutdown);
    assert!(!shutdown_first.restart_requested());
    assert!(shutdown_first.shutdown_requested());
}

#[test]
fn apply_remembered_ports_preserves_ephemeral_and_fallback_ports_with_fallback_intact() {
    // Ephemeral (--http-port 0 --https-port 0): carries over both ports and enables fallback.
    let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 0, fallback: false };
    let mut https = Some(sample_tls(0, false));
    let applied = apply_remembered_ports(
        &mut http,
        &mut https,
        RememberedPorts {
            http: Some(PortCarryover { requested: 0, bound: 51234 }),
            https: Some(PortCarryover { requested: 0, bound: 51235 }),
        },
    );
    assert!(applied);
    assert_eq!((http.port, http.fallback), (51234, true));
    let tls = https.as_ref().unwrap();
    assert_eq!((tls.bind.port, tls.bind.fallback), (51235, true));

    // Busy default fallback: carries over actual bound port while keeping fallback enabled.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = occupied.local_addr().unwrap().port();
    let restarted = || {
        let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 9899, fallback: true };
        let mut https = Some(sample_tls(busy, true));
        apply_remembered_ports(
            &mut http,
            &mut https,
            RememberedPorts {
                http: Some(PortCarryover { requested: 9899, bound: 41001 }),
                https: Some(PortCarryover { requested: busy, bound: 41002 }),
            },
        );
        (http, https.unwrap().bind)
    };
    let (http, https) = restarted();
    assert_eq!((http.port, http.fallback), (41001, true));
    assert_eq!((https.port, https.fallback), (41002, true));
    // Freed since: the port asked for is taken again.
    drop(occupied);
    let (_, https) = restarted();
    assert_eq!((https.port, https.fallback), (busy, true));

    // Explicit non-zero ports keep fallback disabled.
    let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 19899, fallback: false };
    let mut https = Some(sample_tls(19898, false));
    let applied = apply_remembered_ports(
        &mut http,
        &mut https,
        RememberedPorts {
            http: Some(PortCarryover { requested: 19899, bound: 19899 }),
            https: Some(PortCarryover { requested: 19898, bound: 19898 }),
        },
    );
    assert!(!applied);
    assert_eq!((http.port, http.fallback), (19899, false));
    let tls = https.as_ref().unwrap();
    assert_eq!((tls.bind.port, tls.bind.fallback), (19898, false));
}

#[test]
fn config_https_port_and_listening_mode_changes_win_over_remembered_ports_and_yield_http() {
    let dir = crate::shared::test_dir("relaunch-config-ports");
    let cfg = dir.join("config.yaml");
    let resolve_with = |yaml: &str, remembered: RememberedPorts| {
        std::fs::write(&cfg, yaml).unwrap();
        let loc = crate::settings::document::Location::resolve(cfg.to_str().unwrap());
        let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 9899, fallback: true };
        let mut https = Some(sample_tls(9898, true));
        super::super::listen_config::open_settings(loc, &mut https, &mut http, true).unwrap();
        let https_applied = apply_remembered_ports(&mut http, &mut https, remembered);
        (http, https.unwrap(), https_applied)
    };

    // 1. Unchanged config keeps a fallen-back bound HTTPS port (55000) and HTTP port (41001)
    //    while the saved port is still busy.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = occupied.local_addr().unwrap().port();
    let (http, https, applied) = resolve_with(
        &format!("server:\n  listeningMode: local\n  httpsPort: {busy}\n"),
        RememberedPorts {
            http: Some(PortCarryover { requested: 9899, bound: 41001 }),
            https: Some(PortCarryover { requested: busy, bound: 55000 }),
        },
    );
    assert!(applied);
    assert_eq!((http.port, http.fallback), (41001, true));
    assert_eq!((https.bind.ip, https.bind.port, https.bind.fallback), (IpAddr::from([127, 0, 0, 1]), 55000, true));

    // 2. Changing server.httpsPort from a fixed configured port (10443 -> 10444) and
    //    switching listeningMode (local -> all) applies both new settings.
    let (http, https, applied) = resolve_with(
        "server:\n  listeningMode: all\n  httpsPort: 10444\n",
        RememberedPorts {
            http: Some(PortCarryover { requested: 9899, bound: 9899 }),
            https: Some(PortCarryover { requested: 10443, bound: 10443 }),
        },
    );
    assert!(!applied);
    assert_eq!((http.port, http.fallback), (9899, true));
    assert_eq!((https.bind.ip, https.bind.port, https.bind.fallback), (IpAddr::from([0, 0, 0, 0]), 10444, true));

    // 3. Changing server.httpsPort from a fallen-back port (10443 -> 55000) back to default
    //    (omitted => 9898) uses the default 9898 instead of staying on 55000.
    let (_, https, applied) = resolve_with(
        "server:\n  listeningMode: local\n",
        RememberedPorts {
            http: Some(PortCarryover { requested: 9899, bound: 9899 }),
            https: Some(PortCarryover { requested: 10443, bound: 55000 }),
        },
    );
    assert!(!applied);
    assert_eq!((https.bind.ip, https.bind.port, https.bind.fallback), (IpAddr::from([127, 0, 0, 1]), 9898, true));

    // 4. Changing server.httpsPort to the port HTTP previously bound (41001) yields HTTP so
    //    the remembered HTTP port does not shadow the newly chosen HTTPS port (both local and all).
    for mode in ["local", "all"] {
        let (http, https, applied) = resolve_with(
            &format!("server:\n  listeningMode: {mode}\n  httpsPort: 41001\n"),
            RememberedPorts {
                http: Some(PortCarryover { requested: 9899, bound: 41001 }),
                https: Some(PortCarryover { requested: 10443, bound: 10443 }),
            },
        );
        assert!(!applied);
        assert_eq!(https.bind.port, 41001);
        assert_eq!(http.port, 0, "HTTP must yield when HTTPS adopts its remembered port ({mode})");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn taken_remembered_port_falls_back_to_another_free_port() {
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let busy_port = occupied.local_addr().unwrap().port();
    let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 0, fallback: false };
    let mut https = None;
    apply_remembered_ports(
        &mut http,
        &mut https,
        RememberedPorts { http: Some(PortCarryover { requested: 0, bound: busy_port }), https: None },
    );
    assert_eq!((http.port, http.fallback), (busy_port, true));

    let fallback_listener = http.listen().await.unwrap();
    let rebound_port = fallback_listener.local_addr().unwrap().port();
    assert_ne!(rebound_port, busy_port);
    assert_ne!(rebound_port, 0);
}

#[test]
fn relaunch_command_preserves_spaces_unicode_and_replaces_internal_env_vars() {
    let root = crate::shared::test_dir("relaunch-unicode");
    let exe_dir = root.join("CodeNomad Café").join("日本語");
    let cwd = root.join("Pascal André").join("my project");
    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let exe = exe_dir.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    std::fs::write(&exe, b"bin").unwrap();

    let snapshot = StartupSnapshot {
        exe: Some(exe.clone()),
        args: vec![
            OsString::from("serve"),
            OsString::from("--desktop-daemon"),
            OsString::from("--config"),
            OsString::from("dir with spaces/café 日本語/config.yaml"),
        ],
        cwd: Some(cwd.clone()),
        env: vec![
            (OsString::from("CUSTOM_UNICODE"), OsString::from("val café 日本語")),
            (OsString::from("cnrs_relaunch_wait_pid"), OsString::from("99:88")),
            (OsString::from(SUPERVISED_LAUNCHER_ENV), OsString::from("1")),
        ],
    };

    let cmd = build_relaunch_command(&snapshot, Some("4242:987654321")).unwrap();

    assert_eq!(cmd.get_program(), exe.as_os_str());
    assert_eq!(cmd.get_current_dir(), Some(cwd.as_path()));
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(
        args,
        vec![
            OsStr::new("serve"),
            OsStr::new("--desktop-daemon"),
            OsStr::new("--config"),
            OsStr::new("dir with spaces/café 日本語/config.yaml"),
        ]
    );
    let envs: Vec<(OsString, Option<OsString>)> =
        cmd.get_envs().map(|(k, v)| (k.to_os_string(), v.map(OsStr::to_os_string))).collect();
    assert!(envs.contains(&(OsString::from("CUSTOM_UNICODE"), Some(OsString::from("val café 日本語")))));
    assert!(envs.contains(&(OsString::from(RELAUNCH_WAIT_PID_ENV), Some(OsString::from("4242:987654321")))));
    assert!(!envs.iter().any(|(_, v)| v.as_deref() == Some(OsStr::new("99:88"))));
    assert!(!envs.iter().any(|(k, _)| k.to_str().is_some_and(|s| s.eq_ignore_ascii_case(SUPERVISED_LAUNCHER_ENV))));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn relaunch_command_falls_back_when_working_directory_was_deleted() {
    let root = crate::shared::test_dir("relaunch-deleted-cwd");
    let exe_dir = root.join("bin");
    let deleted_cwd = root.join("gone-cwd");
    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::create_dir_all(&deleted_cwd).unwrap();
    let exe = exe_dir.join("codenomad-rs");
    std::fs::write(&exe, b"bin").unwrap();
    std::fs::remove_dir_all(&deleted_cwd).unwrap();

    let snapshot = StartupSnapshot {
        exe: Some(exe.clone()),
        args: vec![OsString::from("serve")],
        cwd: Some(deleted_cwd.clone()),
        env: Vec::new(),
    };
    let cmd = build_relaunch_command(&snapshot, None).unwrap();
    assert_eq!(cmd.get_current_dir(), Some(exe_dir.as_path()), "must fall back to exe parent when cwd is deleted");

    // If the exe parent also vanished, fall back to temp_dir rather than a nonexistent cwd.
    std::fs::remove_dir_all(&exe_dir).unwrap();
    let cmd_temp = build_relaunch_command(&snapshot, None).unwrap();
    let expected_temp = env::temp_dir();
    assert_eq!(cmd_temp.get_current_dir(), Some(expected_temp.as_path()));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn begin_startup_clears_internal_env_vars_and_ignores_them_outside_serve() {
    const MODE_ENV: &str = "CNRS_TEST_STARTUP_ENV_MODE";
    if let Ok(mode) = env::var(MODE_ENV) {
        let args: Vec<String> = match mode.as_str() {
            "serve" => vec!["serve".into(), "--desktop-daemon".into()],
            "opencode" => vec!["opencode".into(), "status".into()],
            other => panic!("unexpected mode {other}"),
        };
        let wait = begin_startup(&args);
        assert_eq!(wait, StartupWait::None);
        // Every internal relaunch and supervision variable must already be removed from process env.
        for key in [RELAUNCH_WAIT_PID_ENV, SUPERVISED_LAUNCHER_ENV] {
            assert!(env::var_os(key).is_none(), "{key} must be removed from process env on startup ({mode})");
        }
        assert_eq!(supervised_launcher(), mode == "serve");
        return;
    }

    let exe = env::current_exe().unwrap();
    for mode in ["serve", "opencode"] {
        let mut cmd = Command::new(&exe);
        cmd.args([
            "--test-threads=1",
            "--exact",
            "host::relaunch::tests::begin_startup_clears_internal_env_vars_and_ignores_them_outside_serve",
        ])
        .env(MODE_ENV, mode)
        // Non-existent wait token so serve mode does not block waiting on an unrelated PID.
        .env(RELAUNCH_WAIT_PID_ENV, "0:1")
        .env(SUPERVISED_LAUNCHER_ENV, "1");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "startup env subprocess ({mode}) failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn saved_ports_are_read_once_and_ignored_when_old_or_unreadable() {
    let data = crate::shared::test_dir("relaunch-ports-file");
    let file = data.join(PORTS_FILE);
    let ports = BoundPorts {
        http: PortCarryover { requested: 0, bound: 51234 },
        https: Some(PortCarryover { requested: 9898, bound: 51235 }),
    };

    save_ports(&data, ports);
    assert_eq!(take_remembered_ports(&data), RememberedPorts { http: Some(ports.http), https: ports.https });
    assert!(!file.exists());
    assert_eq!(take_remembered_ports(&data), RememberedPorts::default());

    // Left by a restart that never happened.
    save_ports(&data, ports);
    let old = std::time::SystemTime::now() - PORTS_MAX_AGE - Duration::from_secs(1);
    fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    assert_eq!(take_remembered_ports(&data), RememberedPorts::default());
    assert!(!file.exists());

    fs::write(&file, b"{\"http\":").unwrap();
    assert_eq!(take_remembered_ports(&data), RememberedPorts::default());
    assert!(!file.exists());

    // A failed relaunch leaves nothing for a later start.
    save_ports(&data, ports);
    forget_ports(&data);
    assert!(!file.exists());

    let _ = fs::remove_dir_all(&data);
}

#[cfg(windows)]
#[test]
fn a_restart_takes_the_current_path_and_keeps_what_the_process_added() {
    let merged = merged_path(&[
        r"C:\Windows\system32;C:\Program Files\Git\cmd".into(),
        r"C:\Users\me\bin\;".into(),
        r"c:\windows\System32\;D:\shims;C:\Users\me\bin".into(),
    ]);
    assert_eq!(merged.unwrap(), OsStr::new(r"C:\Windows\system32;C:\Program Files\Git\cmd;C:\Users\me\bin\;D:\shims"));
    // Too long for Windows: the process keeps its own.
    assert_eq!(merged_path(&["a".repeat(32_767).into()]), None);
    // Whatever the registry gives, nothing the process had is lost.
    let current = current_path().unwrap();
    let kept: Vec<_> = env::split_paths(&current).map(|dir| dir.to_string_lossy().to_lowercase()).collect();
    for dir in env::split_paths(&env::var_os("PATH").unwrap()).filter(|dir| !dir.as_os_str().is_empty()) {
        let name = dir.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
        assert!(kept.iter().any(|dir| dir.trim_end_matches(['\\', '/']) == name), "{name}");
    }
}

#[test]
fn a_remembered_port_of_zero_is_ignored() {
    let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 9899, fallback: true };
    let mut https = Some(sample_tls(9898, true));
    let applied = apply_remembered_ports(
        &mut http,
        &mut https,
        RememberedPorts {
            http: Some(PortCarryover { requested: 9899, bound: 0 }),
            https: Some(PortCarryover { requested: 9898, bound: 0 }),
        },
    );
    assert!(!applied);
    assert_eq!((http.port, https.unwrap().bind.port), (9899, 9898));
}

#[test]
fn wait_token_validates_inputs() {
    assert_eq!(parse_wait_token(Some(OsStr::new("1234:9876543210"))), Some((1234, 9876543210)));
    assert_eq!(parse_wait_token(Some(OsStr::new("0:9876543210"))), None);
    assert_eq!(parse_wait_token(Some(OsStr::new("1234:0"))), None);
    assert_eq!(parse_wait_token(Some(OsStr::new("bad"))), None);
    assert_eq!(parse_wait_token(None), None);
}

#[cfg(windows)]
#[test]
fn windows_predecessor_wait_waits_for_matching_process_and_skips_mismatched_creation_time() {
    use std::{
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::Stdio,
        time::Instant,
    };
    const SLEEP_ENV: &str = "CNRS_TEST_RELAUNCH_SLEEP_MS";
    if let Ok(ms) = env::var(SLEEP_ENV) {
        let ms = ms.parse::<u64>().unwrap_or(200);
        std::thread::sleep(Duration::from_millis(ms));
        std::process::exit(0);
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = env::current_exe().unwrap();
    let mut child = Command::new(&exe)
        .args([
            "--exact",
            "host::relaunch::tests::windows_predecessor_wait_waits_for_matching_process_and_skips_mismatched_creation_time",
        ])
        .env(SLEEP_ENV, "300")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let pid = child.id();
    let created = process_creation_time(child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE).unwrap();

    // Wrong creation time simulates PID reuse: must return immediately without waiting.
    let started_wrong = Instant::now();
    let skipped = wait_for_predecessor(pid, created.wrapping_add(1), Duration::from_secs(5));
    assert_eq!(skipped, StartupWait::None);
    assert!(started_wrong.elapsed() < Duration::from_millis(150));

    // Matching creation time waits until the child actually exits.
    let started_real = Instant::now();
    let waited = wait_for_predecessor(pid, created, Duration::from_secs(5));
    assert_eq!(waited, StartupWait::Waited);
    assert!(started_real.elapsed() >= Duration::from_millis(150));
    assert!(child.try_wait().unwrap().is_some());
}
