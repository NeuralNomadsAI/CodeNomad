//! Profile-scoped Windows second-launch coordinator.
//!
//! Each live desktop window registers a background takeover worker on a per-session,
//! per-user, per-scope named mutex secured to the current user's SID. The current mutex
//! owner serves a user-only named pipe (`FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED`):
//! - Both sides mutually verify the peer's kernel-attested PID, user SID and Windows session ID
//!   (`GetNamedPipeServerProcessId` / `GetNamedPipeClientProcessId`), and clients connect with
//!   `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` so a server cannot impersonate them.
//! - When `focus_existing` is `false`, the owner replies `OPEN\n` and the new launch continues
//!   opening its own window with its own arguments and environment.
//! - When `focus_existing` is `true`, the owner replies `FOCUS <pid>\n`; the new launch verifies
//!   `<pid>` matches the pipe server PID, calls `AllowSetForegroundWindow(pid)`, writes `OK\n`,
//!   and exits only after the owner dispatches focus to a live window and replies `DONE\n`.
//! - When the owning window closes or crashes, any surviving window for the same scope acquires
//!   the mutex (`WAIT_OBJECT_0` / `WAIT_ABANDONED_0`) and takes over serving.
use std::sync::{Arc, atomic::AtomicBool};

#[cfg(any(test, all(unix, not(target_os = "android"))))]
mod activation;

#[cfg(all(unix, not(target_os = "android")))]
#[path = "../second_launch_unix.rs"]
mod unix_launch;

#[cfg(windows)]
mod win;

#[cfg(all(test, any(windows, all(unix, not(target_os = "android")))))]
mod tests;

#[cfg(any(windows, all(unix, not(target_os = "android"))))]
fn dispatch_focus(enabled: &AtomicBool, focus: impl FnOnce()) -> bool {
    use std::sync::atomic::Ordering;

    // Release clears the flag before removing the window. It can win either while
    // waiting for OK or while the callback is acquiring the window handle.
    if !enabled.load(Ordering::Acquire) {
        return false;
    }
    focus();
    enabled.load(Ordering::Acquire)
}

pub struct LaunchCoordinator {
    #[cfg(windows)]
    _inner: win::Coordinator,
    #[cfg(all(unix, not(target_os = "android")))]
    _inner: unix_launch::Coordinator,
}

impl LaunchCoordinator {
    /// Returns `true` only when a running window of this scope accepted focus.
    pub fn try_focus_existing(scope_id: &str) -> bool {
        #[cfg(windows)]
        {
            win::try_focus_existing(scope_id)
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::try_focus_existing(scope_id)
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = scope_id;
            false
        }
    }

    pub fn start(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        on_focus: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        Self::start_activating(scope_id, focus_existing, move |_| on_focus())
    }

    pub fn start_activating(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        on_focus: impl Fn(Option<String>) + Send + 'static,
    ) -> Option<Self> {
        #[cfg(windows)]
        {
            win::Coordinator::start(scope_id, focus_existing, move || on_focus(None))
                .map(|_inner| Self { _inner })
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::Coordinator::start(scope_id, focus_existing, on_focus)
                .map(|_inner| Self { _inner })
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = (scope_id, focus_existing, on_focus);
            None
        }
    }
}
