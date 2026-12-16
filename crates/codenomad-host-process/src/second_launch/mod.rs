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
use std::sync::{Arc, Mutex, atomic::AtomicBool};

#[cfg(any(test, all(unix, not(target_os = "android"))))]
mod activation;

#[cfg(all(unix, not(target_os = "android")))]
#[path = "../second_launch_unix.rs"]
mod unix_launch;

#[cfg(windows)]
mod win;

#[cfg(all(test, any(windows, all(unix, not(target_os = "android")))))]
mod tests;

/// Authenticated loopback endpoint handed over a user-private local channel to a second window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachTarget {
    pub url: String,
    pub cookie_name: String,
    pub session_id: String,
}

impl AttachTarget {
    pub fn is_valid(&self) -> bool {
        let valid_url = self.url.len() <= 128
            && self.url.starts_with("http://127.0.0.1:")
            && self
                .url
                .bytes()
                .all(|b| !b.is_ascii_control() && !b.is_ascii_whitespace());
        if !valid_url {
            return false;
        }
        let valid_token = |token: &str| {
            !token.is_empty()
                && token.len() <= 128
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        (self.cookie_name.is_empty() && self.session_id.is_empty())
            || (valid_token(&self.cookie_name) && valid_token(&self.session_id))
    }
}

/// Live local-server state published by the primary desktop window for same-profile launches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AttachState {
    #[default]
    Inactive,
    Booting,
    Ready(AttachTarget),
}

/// Pre-launch coordination result for a new desktop process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecondLaunch {
    Proceed,
    FocusedExisting,
    Attach(AttachTarget),
}

/// Result of querying the profile owner for an already-running local server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachProbe {
    Ready(AttachTarget),
    Wait,
    None,
}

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

#[cfg(any(windows, all(unix, not(target_os = "android"))))]
fn format_attach_line(state: &AttachState) -> String {
    match state {
        AttachState::Ready(target) if target.is_valid() => {
            format!(
                "ATTACH {}\t{}\t{}\n",
                target.url, target.cookie_name, target.session_id
            )
        }
        AttachState::Booting => "WAIT\n".to_owned(),
        AttachState::Inactive | AttachState::Ready(_) => "OPEN\n".to_owned(),
    }
}

#[cfg(any(windows, all(unix, not(target_os = "android"))))]
fn parse_attach_response(text: &str) -> AttachProbe {
    if text.starts_with("WAIT\n") {
        return AttachProbe::Wait;
    }
    let Some(rest) = text.strip_prefix("ATTACH ") else {
        return AttachProbe::None;
    };
    let Some(line) = rest.lines().next() else {
        return AttachProbe::None;
    };
    let mut parts = line.split('\t');
    let (Some(url), Some(cookie_name), Some(session_id), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return AttachProbe::None;
    };
    let target = AttachTarget {
        url: url.to_owned(),
        cookie_name: cookie_name.to_owned(),
        session_id: session_id.to_owned(),
    };
    if target.is_valid() {
        AttachProbe::Ready(target)
    } else {
        AttachProbe::None
    }
}

pub struct LaunchCoordinator {
    #[cfg(windows)]
    _inner: win::Coordinator,
    #[cfg(all(unix, not(target_os = "android")))]
    _inner: unix_launch::Coordinator,
}

impl LaunchCoordinator {
    pub fn try_enter(scope_id: &str, allow_focus: bool) -> SecondLaunch {
        #[cfg(windows)]
        {
            win::try_enter(scope_id, allow_focus)
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::try_enter(scope_id, allow_focus)
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = (scope_id, allow_focus);
            SecondLaunch::Proceed
        }
    }

    pub fn query_attach(scope_id: &str) -> AttachProbe {
        #[cfg(windows)]
        {
            win::query_attach(scope_id)
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::query_attach(scope_id)
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = scope_id;
            AttachProbe::None
        }
    }

    pub fn request_renew(scope_id: &str) -> AttachProbe {
        #[cfg(windows)]
        {
            win::request_renew(scope_id)
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::request_renew(scope_id)
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = scope_id;
            AttachProbe::None
        }
    }

    pub fn try_focus_existing(scope_id: &str) -> bool {
        matches!(
            Self::try_enter(scope_id, true),
            SecondLaunch::FocusedExisting
        )
    }

    pub fn start(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        on_focus: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        Self::start_with_attach(
            scope_id,
            focus_existing,
            Arc::new(Mutex::new(AttachState::Inactive)),
            on_focus,
        )
    }

    pub fn start_with_attach(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        attach_state: Arc<Mutex<AttachState>>,
        on_focus: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        Self::start_with_attach_and_renew(scope_id, focus_existing, attach_state, on_focus, || None)
    }

    pub fn start_with_attach_and_renew(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        attach_state: Arc<Mutex<AttachState>>,
        on_focus: impl Fn() + Send + 'static,
        on_renew: impl Fn() -> Option<AttachState> + Send + 'static,
    ) -> Option<Self> {
        Self::start_activating(
            scope_id,
            focus_existing,
            attach_state,
            move |_| on_focus(),
            on_renew,
        )
    }

    pub fn start_activating(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        attach_state: Arc<Mutex<AttachState>>,
        on_focus: impl Fn(Option<String>) + Send + 'static,
        on_renew: impl Fn() -> Option<AttachState> + Send + 'static,
    ) -> Option<Self> {
        #[cfg(windows)]
        {
            win::Coordinator::start(
                scope_id,
                focus_existing,
                attach_state,
                move || on_focus(None),
                on_renew,
            )
            .map(|_inner| Self { _inner })
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            unix_launch::Coordinator::start(
                scope_id,
                focus_existing,
                attach_state,
                on_focus,
                on_renew,
            )
            .map(|_inner| Self { _inner })
        }
        #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
        {
            let _ = (scope_id, focus_existing, attach_state, on_focus, on_renew);
            None
        }
    }
}
