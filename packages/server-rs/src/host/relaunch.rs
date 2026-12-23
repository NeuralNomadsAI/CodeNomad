//! Self-relaunch lifecycle for desktop daemons and servers running from the desktop app's folder.
//!
//! Captures the original executable path, arguments, working directory and environment at startup,
//! carries bound HTTP/HTTPS ports across restarts, waits for the predecessor to exit on Windows
//! (guarded against PID reuse), and coordinates restart vs. shutdown intent.
use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[cfg(windows)]
use std::time::Duration;

use super::{Bind, TlsSettings};

pub(crate) const RELAUNCH_HTTP_PORT_ENV: &str = "CNRS_RELAUNCH_HTTP_PORT";
pub(crate) const RELAUNCH_HTTPS_PORT_ENV: &str = "CNRS_RELAUNCH_HTTPS_PORT";
pub(crate) const RELAUNCH_WAIT_PID_ENV: &str = "CNRS_RELAUNCH_WAIT_PID";

#[cfg(windows)]
const PREDECESSOR_WAIT_TIMEOUT: Duration = Duration::from_secs(60);

const INTENT_NONE: u8 = 0;
const INTENT_RESTART: u8 = 1;
const INTENT_SHUTDOWN: u8 = 2;

static STARTUP: OnceLock<StartupSnapshot> = OnceLock::new();
static REMEMBERED_PORTS: OnceLock<RememberedPorts> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartMode {
    /// Standalone `serve` server supervised externally (exits with code 75).
    SupervisorExit,
    /// Desktop daemon or binary colocated with desktop app (relaunches itself after `run()`).
    SelfRelaunch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartRequest {
    Started,
    AlreadyRestarting,
    BlockedByShutdown,
}

/// Process-local coordination between restart and shutdown requests: shutdown always wins.
#[derive(Clone, Default)]
pub struct ShutdownIntent(Arc<AtomicU8>);

impl ShutdownIntent {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_restart(&self) -> RestartRequest {
        match self.0.compare_exchange(INTENT_NONE, INTENT_RESTART, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => RestartRequest::Started,
            Err(INTENT_RESTART) => RestartRequest::AlreadyRestarting,
            Err(_) => RestartRequest::BlockedByShutdown,
        }
    }

    pub fn request_shutdown(&self) {
        self.0.store(INTENT_SHUTDOWN, Ordering::SeqCst);
    }

    pub fn restart_requested(&self) -> bool {
        self.0.load(Ordering::SeqCst) == INTENT_RESTART
    }

    pub fn shutdown_requested(&self) -> bool {
        self.0.load(Ordering::SeqCst) == INTENT_SHUTDOWN
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortCarryover {
    pub requested: u16,
    pub bound: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoundPorts {
    pub http: PortCarryover,
    pub https: Option<PortCarryover>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RememberedPorts {
    pub http: Option<PortCarryover>,
    pub https: Option<PortCarryover>,
}

impl RememberedPorts {
    fn from_env() -> Self {
        Self {
            http: parse_port_carryover(env::var_os(RELAUNCH_HTTP_PORT_ENV).as_deref()),
            https: parse_port_carryover(env::var_os(RELAUNCH_HTTPS_PORT_ENV).as_deref()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupWait {
    None,
    #[cfg(windows)]
    Waited,
    #[cfg(windows)]
    TimedOut {
        pid: u32,
    },
}

#[derive(Clone, Debug)]
struct StartupSnapshot {
    exe: Option<PathBuf>,
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
}

impl StartupSnapshot {
    fn capture() -> Self {
        Self {
            exe: env::current_exe().ok(),
            args: env::args_os().skip(1).collect(),
            cwd: env::current_dir().ok(),
            env: env::vars_os().filter(|(k, _)| !is_internal_relaunch_env(k)).collect(),
        }
    }
}

fn is_internal_relaunch_env(key: &OsStr) -> bool {
    key.to_str().is_some_and(|k| {
        k.eq_ignore_ascii_case(RELAUNCH_HTTP_PORT_ENV)
            || k.eq_ignore_ascii_case(RELAUNCH_HTTPS_PORT_ENV)
            || k.eq_ignore_ascii_case(RELAUNCH_WAIT_PID_ENV)
    })
}

fn parse_port_carryover(raw: Option<&OsStr>) -> Option<PortCarryover> {
    let text = raw?.to_str()?.trim();
    let (requested, bound) = text.split_once(':')?;
    let requested = requested.parse::<u16>().ok()?;
    let bound = bound.parse::<u16>().ok().filter(|&p| p != 0)?;
    Some(PortCarryover { requested, bound })
}

#[cfg(any(windows, test))]
fn parse_wait_token(raw: Option<&OsStr>) -> Option<(u32, u64)> {
    let text = raw?.to_str()?.trim();
    let (pid, created) = text.split_once(':')?;
    let pid = pid.parse::<u32>().ok().filter(|&p| p != 0)?;
    let created = created.parse::<u64>().ok().filter(|&t| t != 0)?;
    Some((pid, created))
}

/// Captures startup executable, arguments, directory, environment and remembered ports, and on
/// Windows waits for the predecessor process to finish exiting before locks or sockets are opened.
pub fn begin_startup() -> StartupWait {
    let _ = STARTUP.get_or_init(StartupSnapshot::capture);
    let _ = REMEMBERED_PORTS.get_or_init(RememberedPorts::from_env);
    #[cfg(windows)]
    {
        if let Some((pid, created)) = parse_wait_token(env::var_os(RELAUNCH_WAIT_PID_ENV).as_deref()) {
            return wait_for_predecessor(pid, created, PREDECESSOR_WAIT_TIMEOUT);
        }
    }
    StartupWait::None
}

pub(crate) fn startup_exe() -> Option<&'static Path> {
    STARTUP.get_or_init(StartupSnapshot::capture).exe.as_deref()
}

pub fn remembered_ports() -> RememberedPorts {
    *REMEMBERED_PORTS.get_or_init(RememberedPorts::from_env)
}

/// Applies remembered HTTP and HTTPS ports from a previous run only when the newly resolved
/// requested port matches the previous start's request, preserving fallback behavior whenever a
/// port was ephemeral or already allowed fallback. Re-applies `yield_http_port` so a remembered
/// HTTP port cannot shadow a newly chosen HTTPS port. Returns true when a remembered HTTPS port
/// was applied.
pub fn apply_remembered_ports(http: &mut Bind, https: &mut Option<TlsSettings>, remembered: RememberedPorts) -> bool {
    if let Some(prev) = remembered.http
        && http.port == prev.requested
    {
        if http.port == 0 {
            http.port = prev.bound;
            http.fallback = true;
        } else if http.fallback {
            http.port = prev.bound;
        }
    }
    let mut https_applied = false;
    if let (Some(tls), Some(prev)) = (https.as_mut(), remembered.https)
        && tls.bind.port == prev.requested
    {
        if tls.bind.port == 0 {
            tls.bind.port = prev.bound;
            tls.bind.fallback = true;
            https_applied = true;
        } else if tls.bind.fallback {
            tls.bind.port = prev.bound;
            https_applied = true;
        }
    }
    super::listen_config::yield_http_port(http, https.as_ref());
    https_applied
}

pub(crate) fn restart_mode_for(
    serve: bool,
    native_parent: bool,
    desktop_daemon: bool,
    exe_dir: Option<&Path>,
) -> Result<RestartMode, &'static str> {
    if !serve {
        return Err("not_standalone");
    }
    if native_parent {
        return Err("desktop_managed");
    }
    let exe_dir = exe_dir.ok_or("exe_unavailable")?;
    if desktop_daemon || super::upgrade::desktop_managed_dir(exe_dir) {
        Ok(RestartMode::SelfRelaunch)
    } else {
        Ok(RestartMode::SupervisorExit)
    }
}

pub(crate) fn restart_mode() -> Result<RestartMode, &'static str> {
    restart_mode_for(
        crate::config::serve(),
        super::native_parent::available(),
        crate::config::desktop_daemon(),
        startup_exe().and_then(Path::parent),
    )
}

fn build_relaunch_command(
    snapshot: &StartupSnapshot,
    ports: BoundPorts,
    wait_token: Option<&str>,
) -> io::Result<Command> {
    let Some(exe) = &snapshot.exe else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Server executable path unavailable"));
    };
    let mut command = Command::new(exe);
    command.args(&snapshot.args);
    command.env_clear();
    command.envs(
        snapshot.env.iter().filter(|(k, _)| !is_internal_relaunch_env(k)).map(|(k, v)| (k.as_os_str(), v.as_os_str())),
    );
    if ports.http.bound != 0 {
        command.env(RELAUNCH_HTTP_PORT_ENV, format!("{}:{}", ports.http.requested, ports.http.bound));
    }
    if let Some(https) = ports.https.filter(|p| p.bound != 0) {
        command.env(RELAUNCH_HTTPS_PORT_ENV, format!("{}:{}", https.requested, https.bound));
    }
    if let Some(token) = wait_token {
        command.env(RELAUNCH_WAIT_PID_ENV, token);
    }
    if let Some(cwd) = &snapshot.cwd {
        command.current_dir(cwd);
    }
    Ok(command)
}

/// Replaces or relaunches this server after `run()` has released listeners, lock, runtime record
/// and plugin leases. Never returns.
pub fn relaunch(ports: BoundPorts, complete: bool) -> ! {
    let snapshot = STARTUP.get_or_init(StartupSnapshot::capture);
    let status = if complete { "complete" } else { "incomplete" };
    let exe_display = snapshot.exe.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<unknown>".into());
    super::log_file::info(
        "app",
        &format!("Restart requested (shutdown {status}); relaunching server executable={exe_display}"),
    );

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        match build_relaunch_command(snapshot, ports, None) {
            Ok(mut command) => {
                let err = command.exec();
                super::log_file::error("app", &format!("Failed to relaunch server executable={exe_display}: {err}"));
                eprintln!("Failed to relaunch server ({exe_display}): {err}");
                std::process::exit(1);
            }
            Err(err) => {
                super::log_file::error("app", &format!("Failed to relaunch server executable={exe_display}: {err}"));
                eprintln!("Failed to relaunch server ({exe_display}): {err}");
                std::process::exit(1);
            }
        }
    }

    #[cfg(windows)]
    {
        use std::{os::windows::process::CommandExt, process::Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

        let wait_token = current_wait_token();
        match build_relaunch_command(snapshot, ports, wait_token.as_deref()).and_then(|mut command| {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
                .spawn()
        }) {
            Ok(child) => {
                let pid = child.id();
                super::log_file::info("app", &format!("Spawned replacement server pid={pid}"));
                drop(child);
                std::process::exit(0);
            }
            Err(err) => {
                super::log_file::error("app", &format!("Failed to relaunch server executable={exe_display}: {err}"));
                eprintln!("Failed to relaunch server ({exe_display}): {err}");
                std::process::exit(1);
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = ports;
        super::log_file::error("app", "Self-relaunch is unsupported on this platform");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn process_creation_time(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: `handle` is a valid process handle and all four `FILETIME` pointers are writable.
    let ok = unsafe { GetProcessTimes(handle, created, exited, kernel, user) };
    if ok == 0 {
        return None;
    }
    let filetime = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    (filetime != 0).then_some(filetime)
}

#[cfg(windows)]
fn current_wait_token() -> Option<String> {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: `GetCurrentProcess` returns the current process pseudo-handle with no preconditions.
    let created = process_creation_time(unsafe { GetCurrentProcess() })?;
    Some(format!("{}:{created}", std::process::id()))
}

#[cfg(windows)]
fn wait_for_predecessor(pid: u32, expected_creation: u64, timeout: Duration) -> StartupWait {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an owned non-null handle opened via `OpenProcess`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    if pid == 0 || pid == std::process::id() {
        return StartupWait::None;
    }
    // SAFETY: plain Win32 call with bounded rights; returned handle is checked for null and owned.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return StartupWait::None;
    }
    let handle = OwnedHandle(raw);
    let Some(actual_creation) = process_creation_time(handle.0) else {
        return StartupWait::None;
    };
    if actual_creation != expected_creation {
        // PID was reused by a different process; do not wait on it.
        return StartupWait::None;
    }
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `handle.0` has `PROCESS_SYNCHRONIZE` and stays valid until `OwnedHandle` drops.
    let result = unsafe { WaitForSingleObject(handle.0, ms) };
    if result == WAIT_TIMEOUT { StartupWait::TimedOut { pid } } else { StartupWait::Waited }
}

#[cfg(test)]
mod tests {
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
    fn restart_mode_distinguishes_standalone_self_relaunch_and_refused_modes() {
        let root = crate::shared::test_dir("relaunch-modes");
        let desktop_dir = root.join("desktop-app");
        let standalone_dir = root.join("standalone");
        std::fs::create_dir_all(&desktop_dir).unwrap();
        std::fs::create_dir_all(&standalone_dir).unwrap();
        std::fs::write(desktop_dir.join("CodeNomad"), b"bin").unwrap();

        assert_eq!(restart_mode_for(false, false, false, Some(&standalone_dir)), Err("not_standalone"));
        assert_eq!(restart_mode_for(true, true, false, Some(&standalone_dir)), Err("desktop_managed"));
        assert_eq!(restart_mode_for(true, true, true, Some(&desktop_dir)), Err("desktop_managed"));
        assert_eq!(restart_mode_for(true, false, true, None), Err("exe_unavailable"));
        assert_eq!(restart_mode_for(true, false, false, None), Err("exe_unavailable"));
        assert_eq!(restart_mode_for(true, false, true, Some(&standalone_dir)), Ok(RestartMode::SelfRelaunch));
        assert_eq!(restart_mode_for(true, false, false, Some(&desktop_dir)), Ok(RestartMode::SelfRelaunch));
        assert_eq!(restart_mode_for(true, false, false, Some(&standalone_dir)), Ok(RestartMode::SupervisorExit));

        let _ = std::fs::remove_dir_all(&root);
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
        let mut http = Bind { ip: IpAddr::from([127, 0, 0, 1]), port: 9899, fallback: true };
        let mut https = Some(sample_tls(9898, true));
        apply_remembered_ports(
            &mut http,
            &mut https,
            RememberedPorts {
                http: Some(PortCarryover { requested: 9899, bound: 41001 }),
                https: Some(PortCarryover { requested: 9898, bound: 41002 }),
            },
        );
        assert_eq!((http.port, http.fallback), (41001, true));
        let tls = https.as_ref().unwrap();
        assert_eq!((tls.bind.port, tls.bind.fallback), (41002, true));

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

        // 1. Unchanged config keeps a fallen-back bound HTTPS port (55000) and HTTP port (41001).
        let (http, https, applied) = resolve_with(
            "server:\n  listeningMode: local\n  httpsPort: 10443\n",
            RememberedPorts {
                http: Some(PortCarryover { requested: 9899, bound: 41001 }),
                https: Some(PortCarryover { requested: 10443, bound: 55000 }),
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
        let exe = PathBuf::from(if cfg!(windows) {
            r"C:\Program Files\CodeNomad Café\日本語\codenomad-rs.exe"
        } else {
            "/opt/CodeNomad Café/日本語/codenomad-rs"
        });
        let cwd = PathBuf::from(if cfg!(windows) {
            r"C:\Users\Pascal André\my project"
        } else {
            "/home/pascal andré/my project"
        });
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
                (OsString::from("cnrs_relaunch_http_port"), OsString::from("0:1111")),
                (OsString::from("CNRS_RELAUNCH_HTTPS_PORT"), OsString::from("9898:2222")),
                (OsString::from("CNRS_RELAUNCH_WAIT_PID"), OsString::from("99:88")),
            ],
        };

        let cmd = build_relaunch_command(
            &snapshot,
            BoundPorts {
                http: PortCarryover { requested: 0, bound: 51234 },
                https: Some(PortCarryover { requested: 10443, bound: 51235 }),
            },
            Some("4242:987654321"),
        )
        .unwrap();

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
        assert!(envs.contains(&(OsString::from(RELAUNCH_HTTP_PORT_ENV), Some(OsString::from("0:51234")))));
        assert!(envs.contains(&(OsString::from(RELAUNCH_HTTPS_PORT_ENV), Some(OsString::from("10443:51235")))));
        assert!(envs.contains(&(OsString::from(RELAUNCH_WAIT_PID_ENV), Some(OsString::from("4242:987654321")))));
        assert!(!envs.iter().any(|(k, v)| {
            k.to_str().is_some_and(|s| s.eq_ignore_ascii_case(RELAUNCH_HTTP_PORT_ENV))
                && v.as_deref() == Some(OsStr::new("0:1111"))
        }));
    }

    #[test]
    fn parse_port_carryover_and_wait_token_validate_inputs() {
        assert_eq!(
            parse_port_carryover(Some(OsStr::new("0:51234"))),
            Some(PortCarryover { requested: 0, bound: 51234 })
        );
        assert_eq!(
            parse_port_carryover(Some(OsStr::new("10443:55000"))),
            Some(PortCarryover { requested: 10443, bound: 55000 })
        );
        assert_eq!(parse_port_carryover(Some(OsStr::new("10443:0"))), None);
        assert_eq!(parse_port_carryover(Some(OsStr::new("51234"))), None);
        assert_eq!(parse_port_carryover(None), None);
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
}
