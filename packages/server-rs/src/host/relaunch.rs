//! Restart lifecycle of a `serve` server: it relaunches itself unless our Windows launcher does it.
//!
//! Captures the original executable path, arguments, working directory and environment at startup,
//! carries bound HTTP/HTTPS ports across restarts, waits for the predecessor to exit on Windows
//! (guarded against PID reuse), and coordinates restart vs. shutdown intent.
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};

use super::{Bind, TlsSettings};

pub(crate) const RELAUNCH_WAIT_PID_ENV: &str = "CNRS_RELAUNCH_WAIT_PID";
pub(crate) const SUPERVISED_LAUNCHER_ENV: &str = "CNRS_SUPERVISED_LAUNCHER";
/// Beside `runtime.json` in the data folder, from a restarting server to the next one.
const PORTS_FILE: &str = "restart-ports.json";
/// Past this age the restart never happened, so the file must not influence a later start.
const PORTS_MAX_AGE: Duration = Duration::from_secs(5 * 60);

#[cfg(windows)]
const PREDECESSOR_WAIT_TIMEOUT: Duration = Duration::from_secs(60);

const INTENT_NONE: u8 = 0;
const INTENT_RESTART: u8 = 1;
const INTENT_SHUTDOWN: u8 = 2;

static STARTUP: OnceLock<StartupSnapshot> = OnceLock::new();
static SUPERVISED_LAUNCHER: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartMode {
    /// Under the Windows login launcher (`--supervise`), which starts it again on exit code 75.
    SupervisorExit,
    /// Every other server relaunches itself after `run()`: nothing else is known to start it again.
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortCarryover {
    pub requested: u16,
    pub bound: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BoundPorts {
    pub http: PortCarryover,
    pub https: Option<PortCarryover>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct RememberedPorts {
    pub http: Option<PortCarryover>,
    pub https: Option<PortCarryover>,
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
        k.eq_ignore_ascii_case(RELAUNCH_WAIT_PID_ENV) || k.eq_ignore_ascii_case(SUPERVISED_LAUNCHER_ENV)
    })
}

fn is_serve_command(args: &[String]) -> bool {
    if args.first().is_some_and(|a| matches!(a.as_str(), "opencode" | "upgrade" | "pair")) {
        return false;
    }
    if !super::cli::serves(args) {
        return false;
    }
    for arg in args.iter().take_while(|a| a.as_str() != "--") {
        if matches!(arg.as_str(), "-v" | "--version" | "-h" | "--help" | "--upgrade" | "--remove-login-entry")
            || arg.starts_with("--upgrade=")
        {
            return false;
        }
    }
    true
}

#[cfg(any(windows, test))]
fn parse_wait_token(raw: Option<&OsStr>) -> Option<(u32, u64)> {
    let text = raw?.to_str()?.trim();
    let (pid, created) = text.split_once(':')?;
    let pid = pid.parse::<u32>().ok().filter(|&p| p != 0)?;
    let created = created.parse::<u64>().ok().filter(|&t| t != 0)?;
    Some((pid, created))
}

/// Captures startup executable, arguments, directory, environment and supervision marker,
/// removes `CNRS_RELAUNCH_WAIT_PID` / `CNRS_SUPERVISED_LAUNCHER` from the process environment
/// before any thread starts, ignores them outside `serve`, and on Windows waits for the
/// predecessor process to finish exiting before locks or sockets are opened.
pub fn begin_startup(args: &[String]) -> StartupWait {
    let serve = is_serve_command(args);
    let supervised = serve && env::var_os(SUPERVISED_LAUNCHER_ENV).as_deref() == Some(OsStr::new("1"));
    #[cfg(windows)]
    let wait_token = if serve { parse_wait_token(env::var_os(RELAUNCH_WAIT_PID_ENV).as_deref()) } else { None };
    #[cfg(windows)]
    if (supervised || wait_token.is_some())
        && !crate::bench::isolated_opencode()
        && let Some(path) = current_path()
    {
        // SAFETY: as for `remove_var` below, no other thread runs yet.
        unsafe { env::set_var("PATH", path) };
    }
    let _ = STARTUP.get_or_init(StartupSnapshot::capture);
    let _ = SUPERVISED_LAUNCHER.set(supervised);
    let internal_keys: Vec<OsString> = env::vars_os().map(|(k, _)| k).filter(|k| is_internal_relaunch_env(k)).collect();
    for key in internal_keys {
        // SAFETY: Called in synchronous `main()` before `diagnostics::install()` or Tokio spawns any threads.
        unsafe { env::remove_var(&key) };
    }
    #[cfg(windows)]
    if let Some((pid, created)) = wait_token {
        return wait_for_predecessor(pid, created, PREDECESSOR_WAIT_TIMEOUT);
    }
    StartupWait::None
}

/// The machine and user `PATH` as they are now, for a restarted server: it inherits the `PATH` of
/// its first start, which lacks what was installed since.
#[cfg(windows)]
fn current_path() -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
        },
        core::{PCWSTR, w},
    };
    fn read(root: HKEY, key: PCWSTR) -> OsString {
        // The longest value an environment variable can have.
        let mut data = vec![0u16; 32768];
        let mut size = (data.len() * 2) as u32;
        // SAFETY: both names are static UTF-16 literals and `size` is the writable byte count.
        // `REG_EXPAND_SZ` values come back expanded.
        let result = unsafe {
            RegGetValueW(
                root,
                key,
                w!("Path"),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let end = data.iter().position(|&unit| unit == 0).unwrap_or(0);
        if result == ERROR_SUCCESS { OsString::from_wide(&data[..end]) } else { OsString::new() }
    }
    merged_path(&[
        read(HKEY_LOCAL_MACHINE, w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")),
        read(HKEY_CURRENT_USER, w!("Environment")),
        env::var_os("PATH").unwrap_or_default(),
    ])
}

/// Every folder of `paths` once, in order. None past what Windows accepts in a variable.
#[cfg(windows)]
fn merged_path(paths: &[OsString]) -> Option<OsString> {
    use std::os::windows::ffi::OsStrExt;
    let mut seen = std::collections::HashSet::new();
    let folders = paths.iter().flat_map(|path| env::split_paths(path)).filter(|folder| {
        let name = folder.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
        !name.is_empty() && seen.insert(name)
    });
    env::join_paths(folders).ok().filter(|path| path.encode_wide().count() < 32_767)
}

pub(crate) fn startup_exe() -> Option<&'static Path> {
    STARTUP.get_or_init(StartupSnapshot::capture).exe.as_deref()
}

pub(crate) fn supervised_launcher() -> bool {
    *SUPERVISED_LAUNCHER.get().unwrap_or(&false)
}

/// Leaves the requested and bound ports for the next server, just before `server.lock` is released.
pub fn save_ports(data: &Path, ports: BoundPorts) {
    let written = serde_json::to_vec(&ports)
        .map_err(io::Error::from)
        .and_then(|bytes| crate::fs_util::private_io::write_private(&data.join(PORTS_FILE), &bytes));
    if let Err(err) = written {
        super::log_file::error("app", &format!("Failed to keep the ports across the restart: {err}"));
    }
}

/// Reads and deletes what `save_ports` left. An old or unreadable file is ignored.
pub fn take_remembered_ports(data: &Path) -> RememberedPorts {
    let path = data.join(PORTS_FILE);
    let recent = fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < PORTS_MAX_AGE));
    let bytes = fs::read(&path);
    let _ = fs::remove_file(&path);
    bytes.ok().filter(|_| recent).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Removes `<data>/runtime.json` and releases `<data>/server.lock` as late as possible before
/// exiting or replacing the process image.
pub fn release_desktop_handles(
    runtime_record: Option<super::daemon::RuntimeRecord>,
    server_lock: Option<super::daemon::ServerLock>,
) {
    if let Some(mut record) = runtime_record {
        let _ = record.remove();
    }
    drop(server_lock);
}

/// Applies remembered HTTP and HTTPS ports from a previous run only when the newly resolved
/// requested port matches the previous start's request, preserving fallback behavior whenever a
/// port was ephemeral or already allowed fallback. An HTTPS port that was busy is taken again once
/// free, which is what restarting after saving it is for. Re-applies `yield_http_port` so a remembered
/// HTTP port cannot shadow a newly chosen HTTPS port. Returns true when a remembered HTTPS port
/// was applied.
pub fn apply_remembered_ports(http: &mut Bind, https: &mut Option<TlsSettings>, remembered: RememberedPorts) -> bool {
    if let Some(prev) = remembered.http
        && http.port == prev.requested
        && prev.bound != 0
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
        && prev.bound != 0
    {
        if tls.bind.port == 0 {
            tls.bind.port = prev.bound;
            tls.bind.fallback = true;
            https_applied = true;
        } else if tls.bind.fallback && (prev.bound == prev.requested || !free(&tls.bind)) {
            tls.bind.port = prev.bound;
            https_applied = true;
        }
    }
    super::listen_config::yield_http_port(http, https.as_ref());
    https_applied
}

fn free(bind: &Bind) -> bool {
    std::net::TcpListener::bind((bind.ip, bind.port)).is_ok()
}

/// Whether a restart may be accepted now: its mode, plus an executable still on disk.
pub(crate) fn restart_mode_for(
    serve: bool,
    native_parent: bool,
    supervised_launcher: bool,
    exe: Option<&Path>,
) -> Result<RestartMode, &'static str> {
    let mode = exit_mode_for(serve, native_parent, supervised_launcher, exe)?;
    if !exe.is_some_and(Path::is_file) {
        return Err("exe_unavailable");
    }
    Ok(mode)
}

fn exit_mode_for(
    serve: bool,
    native_parent: bool,
    supervised_launcher: bool,
    exe: Option<&Path>,
) -> Result<RestartMode, &'static str> {
    if !serve {
        return Err("not_standalone");
    }
    if native_parent {
        return Err("desktop_managed");
    }
    exe.ok_or("exe_unavailable")?;
    Ok(if supervised_launcher { RestartMode::SupervisorExit } else { RestartMode::SelfRelaunch })
}

pub(crate) fn restart_mode() -> Result<RestartMode, &'static str> {
    restart_mode_for(crate::config::serve(), super::native_parent::available(), supervised_launcher(), startup_exe())
}

/// The mode of an accepted restart once the server has drained. A missing executable no longer
/// cancels it: exit 75 or a failed relaunch still ends with a failure code, a clean exit would not.
pub(crate) fn drained_restart_mode() -> Option<RestartMode> {
    exit_mode_for(crate::config::serve(), super::native_parent::available(), supervised_launcher(), startup_exe()).ok()
}

fn resolve_relaunch_cwd(captured: Option<&Path>, exe: &Path) -> Option<PathBuf> {
    if let Some(dir) = captured.filter(|p| p.is_dir()) {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = exe.parent().filter(|p| p.is_dir()) {
        return Some(dir.to_path_buf());
    }
    let temp = env::temp_dir();
    temp.is_dir().then_some(temp)
}

fn build_relaunch_command(snapshot: &StartupSnapshot, wait_token: Option<&str>) -> io::Result<Command> {
    let Some(exe) = &snapshot.exe else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Server executable path unavailable"));
    };
    let mut command = Command::new(exe);
    command.args(&snapshot.args);
    command.env_clear();
    command.envs(
        snapshot.env.iter().filter(|(k, _)| !is_internal_relaunch_env(k)).map(|(k, v)| (k.as_os_str(), v.as_os_str())),
    );
    if let Some(token) = wait_token {
        command.env(RELAUNCH_WAIT_PID_ENV, token);
    }
    if let Some(cwd) = resolve_relaunch_cwd(snapshot.cwd.as_deref(), exe) {
        command.current_dir(cwd);
    }
    Ok(command)
}

/// Drops what `save_ports` left when no next server will read it.
fn forget_ports(data: &Path) {
    let _ = fs::remove_file(data.join(PORTS_FILE));
}

/// Replaces or relaunches this server after `run()` has released listeners and plugin leases,
/// releasing `runtime.json` and `server.lock` immediately before replacement starts. Never returns.
pub fn relaunch(
    data: &Path,
    complete: bool,
    runtime_record: Option<super::daemon::RuntimeRecord>,
    server_lock: Option<super::daemon::ServerLock>,
) -> ! {
    let snapshot = STARTUP.get_or_init(StartupSnapshot::capture);
    let status = if complete { "complete" } else { "incomplete" };
    let exe_display = snapshot.exe.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<unknown>".into());
    super::log_file::info(
        "app",
        &format!("Restart requested (shutdown {status}); relaunching server executable={exe_display}"),
    );
    let err = replace_server(snapshot, runtime_record, server_lock);
    forget_ports(data);
    super::log_file::error("app", &format!("Failed to relaunch server executable={exe_display}: {err}"));
    eprintln!("Failed to relaunch server ({exe_display}): {err}");
    std::process::exit(1);
}

/// `exec` keeps the PID, so a shell, service manager or container sees the same process.
/// Returns only on failure.
#[cfg(unix)]
fn replace_server(
    snapshot: &StartupSnapshot,
    runtime_record: Option<super::daemon::RuntimeRecord>,
    server_lock: Option<super::daemon::ServerLock>,
) -> io::Error {
    use std::os::unix::process::CommandExt;
    let command = build_relaunch_command(snapshot, None);
    release_desktop_handles(runtime_record, server_lock);
    match command {
        Ok(mut command) => command.exec(),
        Err(err) => err,
    }
}

/// Spawns a detached successor that waits for this process, then exits. Returns only on failure.
#[cfg(windows)]
fn replace_server(
    snapshot: &StartupSnapshot,
    runtime_record: Option<super::daemon::RuntimeRecord>,
    server_lock: Option<super::daemon::ServerLock>,
) -> io::Error {
    use std::{os::windows::process::CommandExt, process::Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let command = build_relaunch_command(snapshot, current_wait_token().as_deref());
    release_desktop_handles(runtime_record, server_lock);
    let spawned = command.and_then(|mut command| {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .spawn()
    });
    match spawned {
        Ok(child) => {
            super::log_file::info("app", &format!("Spawned replacement server pid={}", child.id()));
            std::process::exit(0);
        }
        Err(err) => err,
    }
}

#[cfg(not(any(unix, windows)))]
fn replace_server(
    _snapshot: &StartupSnapshot,
    runtime_record: Option<super::daemon::RuntimeRecord>,
    server_lock: Option<super::daemon::ServerLock>,
) -> io::Error {
    release_desktop_handles(runtime_record, server_lock);
    io::ErrorKind::Unsupported.into()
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
mod tests;
