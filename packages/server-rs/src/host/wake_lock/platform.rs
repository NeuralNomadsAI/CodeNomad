//! Platform OS system-sleep assertions. Always called on the dedicated `wake-lock` thread.

use std::time::Duration;

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
const KEEP_AWAKE_REASON: &str = "CodeNomad keeping system awake";

pub(super) trait WakeGuard: Send + 'static {
    fn is_alive(&mut self) -> bool {
        true
    }

    fn backend_name(&self) -> &'static str {
        "os"
    }
}

pub(super) struct Acquired<G> {
    pub(super) guard: G,
    /// True only on Linux when holding a `systemd-inhibit` fallback while `gnome-session-inhibit`
    /// is installed and worth retrying periodically.
    pub(super) retry_gnome: bool,
}

pub(super) trait WakeBackend: Send + 'static {
    type Guard: WakeGuard;

    fn acquire(&self, timeout: Duration, abort: &dyn Fn() -> bool) -> Option<Acquired<Self::Guard>>;

    fn try_gnome(&self, _timeout: Duration, _abort: &dyn Fn() -> bool) -> Option<Self::Guard> {
        None
    }
}

pub(super) struct OsBackend;

#[cfg(windows)]
pub(super) struct OsWakeGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
// SAFETY: Windows PowerRequest kernel handles are process-scoped and safe to clear/close on any thread.
unsafe impl Send for OsWakeGuard {}

#[cfg(windows)]
impl WakeBackend for OsBackend {
    type Guard = OsWakeGuard;

    fn acquire(&self, _timeout: Duration, _abort: &dyn Fn() -> bool) -> Option<Acquired<Self::Guard>> {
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
        // SAFETY: `reason` stays alive across `PowerCreateRequest`; handle is checked before use.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        if unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) } == 0 {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Acquired { guard: OsWakeGuard { handle }, retry_gnome: false })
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
        // SAFETY: `self.handle` was created and activated in `OsBackend::acquire`.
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
impl WakeBackend for OsBackend {
    type Guard = OsWakeGuard;

    fn acquire(&self, _timeout: Duration, _abort: &dyn Fn() -> bool) -> Option<Acquired<Self::Guard>> {
        use std::process::{Command, Stdio};
        let pid = std::process::id().to_string();
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Acquired { guard: OsWakeGuard { child }, retry_gnome: false })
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

#[cfg(all(test, unix, not(target_os = "macos")))]
pub(super) use linux::spawn_ready_for_test;

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use std::{
        env,
        io::{self, Read},
        os::fd::AsRawFd,
        path::Path,
        process::{Child, ChildStdin, Command, Stdio},
        time::{Duration, Instant},
    };

    use super::{Acquired, KEEP_AWAKE_REASON, OsBackend, WakeBackend, WakeGuard};

    const GNOME_INHIBIT: &str = "/usr/bin/gnome-session-inhibit";
    const SYSTEMD_INHIBIT: &str = "/usr/bin/systemd-inhibit";
    const READY_HOLD_SH: &str = "printf x; exec cat";

    #[derive(Clone, Copy)]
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
        env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty())
            || env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| Path::new(&dir).join("bus").exists())
    }

    fn gnome_inhibit_installed() -> bool {
        Path::new(GNOME_INHIBIT).is_file()
    }

    fn wait_ready_byte(stdout: &mut std::process::ChildStdout, timeout: Duration, abort: &dyn Fn() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let fd = stdout.as_raw_fd();
        loop {
            if abort() {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let wait_ms = remaining.as_millis().min(50).max(1) as libc::c_int;
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: `pfd` points to one valid `pollfd` for `fd`.
            let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
            if rc < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return false;
            }
            if rc == 0 {
                continue;
            }
            if (pfd.revents & libc::POLLIN) == 0 {
                return false;
            }
            let mut byte = [0u8; 1];
            match stdout.read(&mut byte) {
                Ok(1) => return byte[0] == b'x',
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                _ => return false,
            }
        }
    }

    /// Spawns a wrapper executing `/bin/sh -c "printf x; exec cat"` on the dedicated wake-lock
    /// thread. Receiving `'x'` within `timeout` confirms acquisition; `PR_SET_PDEATHSIG` plus
    /// closing `stdin` ensure immediate release on drop or `SIGKILL`.
    fn spawn_with_ready_pipe(
        program: &str,
        args: &[&str],
        backend: LinuxBackend,
        timeout: Duration,
        abort: &dyn Fn() -> bool,
    ) -> Option<OsWakeGuard> {
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `getpid`, `getppid`, `prctl`, and `_exit` are async-signal-safe; this runs
            // exclusively on the long-lived `wake-lock` thread.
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
        let mut child = cmd.spawn().ok()?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take()?;
        if wait_ready_byte(&mut stdout, timeout, abort) {
            drop(stdout);
            return Some(OsWakeGuard { backend, stdin, child });
        }
        drop(stdin);
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        None
    }

    #[cfg(test)]
    pub(in crate::host::wake_lock) fn spawn_ready_for_test(
        program: &str,
        args: &[&str],
        timeout: Duration,
        abort: &dyn Fn() -> bool,
    ) -> Option<OsWakeGuard> {
        spawn_with_ready_pipe(program, args, LinuxBackend::SystemdSleep, timeout, abort)
    }

    fn acquire_gnome_session(timeout: Duration, abort: &dyn Fn() -> bool) -> Option<OsWakeGuard> {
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
            timeout,
            abort,
        )
    }

    fn acquire_systemd(
        what: &str,
        backend: LinuxBackend,
        timeout: Duration,
        abort: &dyn Fn() -> bool,
    ) -> Option<OsWakeGuard> {
        if !Path::new(SYSTEMD_INHIBIT).is_file() {
            return None;
        }
        let what_arg = format!("--what={what}");
        let why_arg = format!("--why={KEEP_AWAKE_REASON}");
        spawn_with_ready_pipe(
            SYSTEMD_INHIBIT,
            &[&what_arg, "--who=CodeNomad", &why_arg, "--mode=block", "/bin/sh", "-c", READY_HOLD_SH],
            backend,
            timeout,
            abort,
        )
    }

    impl WakeBackend for OsBackend {
        type Guard = OsWakeGuard;

        fn acquire(&self, timeout: Duration, abort: &dyn Fn() -> bool) -> Option<Acquired<Self::Guard>> {
            if let Some(guard) = acquire_gnome_session(timeout, abort) {
                return Some(Acquired { guard, retry_gnome: false });
            }
            if abort() {
                return None;
            }
            let retry_gnome = gnome_inhibit_installed();
            acquire_systemd("sleep", LinuxBackend::SystemdSleep, timeout, abort)
                .or_else(|| (!abort()).then(|| acquire_systemd("idle", LinuxBackend::SystemdIdle, timeout, abort))?)
                .map(|guard| Acquired { guard, retry_gnome })
        }

        fn try_gnome(&self, timeout: Duration, abort: &dyn Fn() -> bool) -> Option<Self::Guard> {
            acquire_gnome_session(timeout, abort)
        }
    }

    impl WakeGuard for OsWakeGuard {
        fn is_alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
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
}
