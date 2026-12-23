//! Platform OS system-sleep assertions and Linux GNOME session arrival watcher.

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
const KEEP_AWAKE_REASON: &str = "CodeNomad keeping system awake";

pub(super) trait WakeGuard: Send + 'static {
    fn is_alive(&mut self) -> bool {
        true
    }

    fn can_upgrade(&self) -> bool {
        false
    }

    fn backend_name(&self) -> &'static str {
        "os"
    }
}

#[cfg(windows)]
pub(super) struct OsWakeGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
// SAFETY: Windows PowerRequest kernel handles are process-scoped and safe to clear/close on any thread.
unsafe impl Send for OsWakeGuard {}

#[cfg(windows)]
impl OsWakeGuard {
    pub(super) fn acquire() -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            System::{
                Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest},
                Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
            },
        };
        let mut reason: Vec<u16> = KEEP_AWAKE_REASON.encode_utf16().chain(std::iter::once(0)).collect();
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
        };
        // SAFETY: `reason` stays alive across `PowerCreateRequest`, and any returned handle is
        // checked for null / INVALID_HANDLE_VALUE before use and released in `Drop`.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let ok = unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) };
        if ok == 0 {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Self { handle })
    }

    pub(super) fn acquire_primary() -> Option<Self> {
        Self::acquire()
    }
}

#[cfg(windows)]
impl WakeGuard for OsWakeGuard {
    fn backend_name(&self) -> &'static str {
        "windows-power-request"
    }
}

#[cfg(windows)]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Power::{PowerClearRequest, PowerRequestSystemRequired},
        };
        // SAFETY: `self.handle` was created and activated in `OsWakeGuard::acquire`.
        unsafe {
            let _ = PowerClearRequest(self.handle, PowerRequestSystemRequired);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) struct OsWakeGuard {
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl OsWakeGuard {
    pub(super) fn acquire() -> Option<Self> {
        use std::process::{Command, Stdio};
        let pid = std::process::id().to_string();
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self { child })
    }

    pub(super) fn acquire_primary() -> Option<Self> {
        Self::acquire()
    }
}

#[cfg(target_os = "macos")]
impl WakeGuard for OsWakeGuard {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn backend_name(&self) -> &'static str {
        "macos-caffeinate"
    }
}

#[cfg(target_os = "macos")]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) fn desktop_may_start_gnome_session(xdg_current_desktop: Option<&str>) -> bool {
    let Some(raw) = xdg_current_desktop.map(str::trim).filter(|s| !s.is_empty()) else {
        // Missing in systemd user services started at login before graphical-session env import.
        return true;
    };
    raw.split(':').any(|part| {
        let lower = part.trim().to_ascii_lowercase();
        matches!(lower.as_str(), "gnome" | "ubuntu" | "unity" | "cinnamon" | "budgie" | "pantheon")
            || lower.contains("gnome")
    })
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
#[derive(Default)]
pub(super) struct DbusNameMonitor {
    announced_ready: bool,
    state: DbusParseState,
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
#[derive(Default, PartialEq, Eq)]
enum DbusParseState {
    #[default]
    Idle,
    ExpectName,
    ExpectOldOwner,
    ExpectNewOwner,
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
impl DbusNameMonitor {
    /// Feeds one line of `dbus-monitor --session` output. Returns `true` when the subscription
    /// first activates (`NameAcquired`, closing the startup race) or when `org.gnome.SessionManager`
    /// acquires a non-empty owner.
    pub(super) fn feed_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.starts_with("signal ") {
            if !self.announced_ready && trimmed.contains("member=NameAcquired") {
                self.announced_ready = true;
                self.state = DbusParseState::Idle;
                return true;
            }
            self.state = if trimmed.contains("member=NameOwnerChanged") {
                DbusParseState::ExpectName
            } else {
                DbusParseState::Idle
            };
            return false;
        }
        if !trimmed.starts_with("string \"") {
            return false;
        }
        match self.state {
            DbusParseState::Idle => false,
            DbusParseState::ExpectName => {
                self.state = if trimmed == "string \"org.gnome.SessionManager\"" {
                    DbusParseState::ExpectOldOwner
                } else {
                    DbusParseState::Idle
                };
                false
            }
            DbusParseState::ExpectOldOwner => {
                self.state = DbusParseState::ExpectNewOwner;
                false
            }
            DbusParseState::ExpectNewOwner => {
                self.state = DbusParseState::Idle;
                trimmed != "string \"\""
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use std::{
        env,
        io::{BufRead, BufReader, Read},
        path::Path,
        process::{Child, ChildStdin, Command, Stdio},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use super::{DbusNameMonitor, KEEP_AWAKE_REASON, WakeGuard, desktop_may_start_gnome_session};

    const GNOME_INHIBIT: &str = "/usr/bin/gnome-session-inhibit";
    const SYSTEMD_INHIBIT: &str = "/usr/bin/systemd-inhibit";
    const DBUS_MONITOR: &str = "/usr/bin/dbus-monitor";
    const READY_HOLD_SH: &str = "printf x; exec cat";
    const GNOME_NAME_RULE: &str = "type=signal,sender=org.freedesktop.DBus,interface=org.freedesktop.DBus,member=NameOwnerChanged,arg0=org.gnome.SessionManager";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LinuxBackend {
        GnomeSession,
        SystemdSleep,
        SystemdIdle,
    }

    pub(in crate::host::wake_lock) struct OsWakeGuard {
        backend: LinuxBackend,
        stdin: Option<ChildStdin>,
        child: Child,
    }

    fn has_session_bus() -> bool {
        if env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| Path::new(&dir).join("bus").exists())
    }

    fn gnome_inhibit_installed() -> bool {
        Path::new(GNOME_INHIBIT).is_file()
    }

    /// Spawns a wrapper (`gnome-session-inhibit` or `systemd-inhibit`) executing `/bin/sh -c "printf x; exec cat"`.
    /// The wrapper acquires its inhibitor before spawning the shell, so receiving `'x'` on stdout
    /// confirms acquisition synchronously; dropping `stdin` (or `SIGKILL` of this process) delivers
    /// EOF to `cat` and releases the inhibitor immediately.
    fn spawn_with_ready_pipe(program: &str, args: &[&str], backend: LinuxBackend) -> Option<OsWakeGuard> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take()?;
        let mut byte = [0u8; 1];
        if stdout.read_exact(&mut byte).is_ok() && byte[0] == b'x' {
            drop(stdout);
            return Some(OsWakeGuard { backend, stdin, child });
        }
        drop(stdin);
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        None
    }

    fn acquire_gnome_session() -> Option<OsWakeGuard> {
        if !gnome_inhibit_installed() || !has_session_bus() {
            return None;
        }
        spawn_with_ready_pipe(
            GNOME_INHIBIT,
            &[
                "--app-id",
                "CodeNomad",
                "--inhibit",
                "suspend",
                "--reason",
                KEEP_AWAKE_REASON,
                "/bin/sh",
                "-c",
                READY_HOLD_SH,
            ],
            LinuxBackend::GnomeSession,
        )
    }

    fn acquire_systemd(what: &str, backend: LinuxBackend) -> Option<OsWakeGuard> {
        if !Path::new(SYSTEMD_INHIBIT).is_file() {
            return None;
        }
        let what_arg = format!("--what={what}");
        let why_arg = format!("--why={KEEP_AWAKE_REASON}");
        spawn_with_ready_pipe(
            SYSTEMD_INHIBIT,
            &[&what_arg, "--who=CodeNomad", &why_arg, "--mode=block", "/bin/sh", "-c", READY_HOLD_SH],
            backend,
        )
    }

    impl OsWakeGuard {
        pub(in crate::host::wake_lock) fn acquire_primary() -> Option<Self> {
            acquire_gnome_session()
        }

        pub(in crate::host::wake_lock) fn acquire() -> Option<Self> {
            acquire_gnome_session()
                .or_else(|| acquire_systemd("sleep", LinuxBackend::SystemdSleep))
                .or_else(|| acquire_systemd("idle", LinuxBackend::SystemdIdle))
        }
    }

    impl WakeGuard for OsWakeGuard {
        fn is_alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        fn can_upgrade(&self) -> bool {
            self.backend != LinuxBackend::GnomeSession && gnome_inhibit_installed()
        }

        fn backend_name(&self) -> &'static str {
            match self.backend {
                LinuxBackend::GnomeSession => "gnome-session",
                LinuxBackend::SystemdSleep => "systemd-sleep",
                LinuxBackend::SystemdIdle => "systemd-idle",
            }
        }
    }

    impl Drop for OsWakeGuard {
        fn drop(&mut self) {
            drop(self.stdin.take());
            let deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < deadline {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    pub(in crate::host::wake_lock) struct SessionWatcher {
        child: Arc<Mutex<Option<Child>>>,
        alive: Arc<AtomicBool>,
    }

    impl SessionWatcher {
        pub(in crate::host::wake_lock) fn start(on_ready: impl Fn() -> bool + Send + 'static) -> Option<Self> {
            if !gnome_inhibit_installed() || !Path::new(DBUS_MONITOR).is_file() || !has_session_bus() {
                return None;
            }
            let desktop = env::var("XDG_CURRENT_DESKTOP").ok();
            if !desktop_may_start_gnome_session(desktop.as_deref()) {
                return None;
            }
            let mut cmd = Command::new(DBUS_MONITOR);
            cmd.args(["--session", GNOME_NAME_RULE]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::process::CommandExt;
                // SAFETY: `getpid`, `getppid`, `prctl`, and `_exit` are async-signal-safe.
                let parent_pid = unsafe { libc::getpid() };
                unsafe {
                    cmd.pre_exec(move || {
                        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                        if libc::getppid() != parent_pid {
                            libc::_exit(0);
                        }
                        Ok(())
                    });
                }
            }
            let mut spawned = cmd.spawn().ok()?;
            let stdout = spawned.stdout.take()?;
            let child = Arc::new(Mutex::new(Some(spawned)));
            let alive = Arc::new(AtomicBool::new(true));
            let thread_child = Arc::clone(&child);
            let thread_alive = Arc::clone(&alive);
            let spawned_thread = std::thread::Builder::new().name("wake-lock-dbus".into()).spawn(move || {
                let mut monitor = DbusNameMonitor::default();
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    if monitor.feed_line(&line) && on_ready() {
                        break;
                    }
                    line.clear();
                }
                thread_alive.store(false, Ordering::SeqCst);
                stop_child(&thread_child);
            });
            if spawned_thread.is_err() {
                alive.store(false, Ordering::SeqCst);
                stop_child(&child);
                return None;
            }
            Some(Self { child, alive })
        }

        pub(in crate::host::wake_lock) fn is_alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }
    }

    impl Drop for SessionWatcher {
        fn drop(&mut self) {
            self.alive.store(false, Ordering::SeqCst);
            stop_child(&self.child);
        }
    }

    fn stop_child(slot: &Mutex<Option<Child>>) {
        if let Some(mut child) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) use linux::{OsWakeGuard, SessionWatcher};

#[cfg(not(all(unix, not(target_os = "macos"))))]
pub(super) struct SessionWatcher;

#[cfg(not(all(unix, not(target_os = "macos"))))]
impl SessionWatcher {
    pub(super) fn start(_on_ready: impl Fn() -> bool + Send + 'static) -> Option<Self> {
        None
    }

    pub(super) fn is_alive(&self) -> bool {
        false
    }
}
