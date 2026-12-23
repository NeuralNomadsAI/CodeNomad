//! Copies of the application running from an install, which the setup and the uninstaller close
//! before they replace or remove its files (Windows locks a running program's files).

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    WM_CLOSE,
};
use windows::core::{BOOL, PWSTR};

/// A process whose program lives under the install. Windows does not give its id to another
/// process while a handle to it is open, so what is asked of the id reaches this process only.
struct Running {
    pid: u32,
    /// The id its parent had; 0 when unknown.
    parent: u32,
    /// Opened to read the program; held until the process is done with.
    query: HANDLE,
    /// Opened once the program matched, to wait for the process and end it. None when Windows
    /// refuses (a process of another account).
    control: Option<HANDLE>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: handles this value opened, each closed once.
        unsafe {
            if let Some(control) = self.control {
                _ = CloseHandle(control);
            }
            _ = CloseHandle(self.query);
        }
    }
}

impl Running {
    fn exited(&self, wait: Duration) -> bool {
        let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: waits on a handle this value owns.
        self.control
            .is_some_and(|control| unsafe { WaitForSingleObject(control, ms) } == WAIT_OBJECT_0)
    }
}

/// Every other process whose executable path matches `predicate`, each held open.
fn matching(predicate: impl Fn(&str) -> bool) -> Vec<Running> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let mut found = Vec::new();
    // SAFETY: walks a snapshot this function owns and closes; each entry is read into `entry`,
    // whose size field is set as the API asks.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let pid = entry.th32ProcessID;
            if pid != me
                && let Some(mut running) = open(pid, &predicate)
            {
                running.parent = entry.th32ParentProcessID;
                found.push(running);
            }
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        _ = CloseHandle(snap);
    }
    found
}

/// Every other process whose program lives under `root`, each held open.
fn under(root: &Path) -> Vec<Running> {
    // As the disk names it, like the program paths Windows reports: a short name or a junction
    // in `root` would match no running copy.
    let prefix = format!(
        "{}\\",
        crate::root::real_plain(root)
            .trim_end_matches('\\')
            .to_lowercase()
    );
    matching(|program| program.starts_with(&prefix))
}

/// Opens `pid` to read its program and, only when `predicate` matches, again to wait for it and
/// end it: no other process is ever opened with the right to end it.
fn open(pid: u32, predicate: &impl Fn(&str) -> bool) -> Option<Running> {
    // SAFETY: opens handles that `Running` closes.
    let query = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut running = Running {
        pid,
        parent: 0,
        query,
        control: None,
    };
    if !image(query).is_some_and(|program| {
        predicate(&crate::root::real_plain(Path::new(&program)).to_lowercase())
    }) {
        return None;
    }
    // SAFETY: the same process, which `query` keeps from being replaced under this id.
    running.control =
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) }.ok();
    Some(running)
}
fn image(process: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer outlives the call, which reads through a handle the caller holds.
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Lets a window program print to the terminal it was started from. Windows gives such a program
/// no console; started from a shortcut there is none to attach to and nothing happens, and output
/// redirected to a file or a pipe keeps going there.
pub fn attach_parent_console() {
    // SAFETY: no pointer is passed; a failure (no parent console) is the common case and ignored.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// The id of every other process whose program lives under `root`.
pub fn running_under(root: &Path) -> Vec<u32> {
    under(root).iter().map(|running| running.pid).collect()
}

/// Asks every copy running from `root` to close, as its close button would (so it saves its
/// windows), requests graceful shutdown for any matching desktop daemon via its verified loopback
/// `runtime.json`, and ends those still running after `grace`. True once none runs.
pub fn close_running(root: &Path, grace: Duration) -> bool {
    close_matching(|| under(root), grace, true)
}

/// Asks every process running the exact executable `exe` to close, leaving sibling processes in
/// the same folder (such as `opencode-bun`) untouched.
pub fn close_executable(exe: &Path, grace: Duration) -> bool {
    let target = crate::root::real_plain(exe).to_lowercase();
    close_matching(|| matching(|program| program == target), grace, false)
}

fn close_matching(find: impl Fn() -> Vec<Running>, grace: Duration, graceful_daemon: bool) -> bool {
    let running = find();
    if running.is_empty() {
        return true;
    }
    let pids: Vec<u32> = running.iter().map(|r| r.pid).collect();
    for hwnd in windows_of(&pids) {
        // SAFETY: posts a message to a window; a window that went meanwhile just fails the call.
        _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    if graceful_daemon {
        crate::daemon::request_graceful_shutdown(&pids);
    }
    let deadline = Instant::now() + grace;
    for process in &running {
        if !process.exited(deadline.saturating_duration_since(Instant::now()))
            && let Some(control) = process.control
        {
            if graceful_daemon
                && image(process.query).is_some_and(|program| {
                    Path::new(&program)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(crate::daemon::SERVER_EXE))
                })
            {
                end_supervisor(process);
            }
            // SAFETY: ends the process held open since its program was checked.
            _ = unsafe { TerminateProcess(control, 1) };
            process.exited(Duration::from_secs(2));
        }
    }
    drop(running);
    find().is_empty()
}

/// Ends the login launcher that is `server`'s parent, if one is, before the server is ended: it
/// would start the server again.
fn end_supervisor(server: &Running) {
    let Some(launcher) = open(server.parent, &crate::daemon::is_server_launcher) else {
        return;
    };
    // Windows reuses the id of a parent that exited: a parent is no younger than its child.
    if created(launcher.query)
        .zip(created(server.query))
        .is_some_and(|(parent, child)| parent <= child)
        && let Some(control) = launcher.control
    {
        // SAFETY: ends the process held open since its program was checked.
        _ = unsafe { TerminateProcess(control, 1) };
        launcher.exited(Duration::from_secs(2));
    }
}

/// When `process` started, in the units of a `FILETIME`.
fn created(process: HANDLE) -> Option<u64> {
    let [mut start, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: four locals written through a handle the caller holds.
    unsafe { GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user) }.ok()?;
    Some(u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime))
}

/// The visible top-level windows of `pids` that no other window owns.
fn windows_of(pids: &[u32]) -> Vec<HWND> {
    struct Walk<'a> {
        pids: &'a [u32],
        found: Vec<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, walk: LPARAM) -> BOOL {
        // SAFETY: `walk` points at the `Walk` `windows_of` passed, alive for the enumeration.
        unsafe {
            let walk = &mut *(walk.0 as *mut Walk);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            if walk.pids.contains(&pid) && IsWindowVisible(hwnd).as_bool() && !owned {
                walk.found.push(hwnd);
            }
            BOOL(1)
        }
    }
    let mut walk = Walk {
        pids,
        found: Vec::new(),
    };
    // SAFETY: the callback only touches `walk`, which outlives the enumeration.
    _ = unsafe { EnumWindows(Some(each), LPARAM(&mut walk as *mut Walk as isize)) };
    walk.found
}
