//! Server-side OS system sleep prevention while an agent session or Mission is actively working
//! in autonomous `--desktop-daemon` mode, so the computer stays awake even with all windows closed
//! and returns to normal sleep as soon as work finishes.

use std::{collections::HashSet, sync::Mutex};

use serde_json::Value;

const MAX_TRACKED_WORK: usize = 1024;

#[derive(Default)]
struct WorkTracker {
    sessions: HashSet<String>,
}

impl WorkTracker {
    fn is_active(&self) -> bool {
        !self.sessions.is_empty()
    }

    fn observe_event(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "session.execution.started"
            | "session.step.started"
            | "session.compaction.started"
            | "session.retry.scheduled" => {
                if let Some(id) = data["sessionID"].as_str().filter(|s| !s.is_empty())
                    && self.sessions.len() < MAX_TRACKED_WORK
                {
                    self.sessions.insert(id.to_owned());
                }
            }
            "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
            | "session.compaction.ended"
            | "session.compaction.failed" => {
                if let Some(id) = data["sessionID"].as_str() {
                    self.sessions.remove(id);
                }
            }
            "session.deleted" => {
                if let Some(id) = data["sessionID"].as_str().or_else(|| data["info"]["id"].as_str()) {
                    self.sessions.remove(id);
                }
            }
            _ => {}
        }
        self.is_active()
    }

    fn clear(&mut self) {
        self.sessions.clear();
    }
}

#[derive(Default)]
struct WakeState {
    tracker: WorkTracker,
    guard: Option<OsWakeGuard>,
}

/// Holds an OS system-sleep assertion (display may still sleep) whenever `--desktop-daemon`
/// observes active agent sessions (including Mission turns), releasing it immediately when idle.
#[derive(Default)]
pub struct ActivityWakeLock {
    inner: Mutex<WakeState>,
}

impl ActivityWakeLock {
    pub fn observe_event(&self, kind: &str, data: &Value) {
        let enabled = !cfg!(test) && crate::config::desktop_daemon() && !crate::bench::isolated_opencode();
        let (acquire, dropped_guard) = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let active = state.tracker.observe_event(kind, data);
            if !enabled || !active { (false, state.guard.take()) } else { (state.guard.is_none(), None) }
        };
        drop(dropped_guard);
        if acquire && let Some(guard) = OsWakeGuard::acquire() {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let still_active = !cfg!(test)
                && crate::config::desktop_daemon()
                && !crate::bench::isolated_opencode()
                && state.tracker.is_active();
            if still_active && state.guard.is_none() {
                state.guard = Some(guard);
            } else {
                drop(state);
                drop(guard);
            }
        }
    }

    pub fn clear_all(&self) {
        let dropped_guard = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.tracker.clear();
            state.guard.take()
        };
        drop(dropped_guard);
    }
}

#[cfg(windows)]
struct OsWakeGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
// SAFETY: Windows PowerRequest kernel handles are process-scoped and safe to clear/close on any thread.
unsafe impl Send for OsWakeGuard {}

#[cfg(windows)]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            System::{
                Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest},
                Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
            },
        };
        let mut reason: Vec<u16> =
            "CodeNomad active agent or Mission".encode_utf16().chain(std::iter::once(0)).collect();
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
struct OsWakeGuard {
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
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
}

#[cfg(target_os = "macos")]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
struct OsWakeGuard {
    stdin: Option<std::process::ChildStdin>,
    child: std::process::Child,
}

#[cfg(all(unix, not(target_os = "macos")))]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
        use std::{
            path::Path,
            process::{Command, Stdio},
        };
        const INHIBIT: &str = "/usr/bin/systemd-inhibit";
        if !Path::new(INHIBIT).is_file() {
            return None;
        }
        let mut child = Command::new(INHIBIT)
            .args(["--what=idle", "--who=CodeNomad", "--why=Active CodeNomad agent or Mission", "--mode=block", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take();
        Some(Self { stdin, child })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tracker_holds_while_sessions_are_working_and_releases_when_idle() {
        let mut tracker = WorkTracker::default();
        assert!(!tracker.is_active());

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_1"})));
        assert!(tracker.observe_event("session.retry.scheduled", &json!({"sessionID": "ses_2", "attempt": 1})));
        assert!(tracker.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"})));
        assert!(tracker.is_active(), "ses_2 still retrying");
        assert!(!tracker.observe_event("session.execution.failed", &json!({"sessionID": "ses_2"})));

        assert!(tracker.observe_event("session.compaction.started", &json!({"sessionID": "ses_3"})));
        assert!(!tracker.observe_event("session.compaction.ended", &json!({"sessionID": "ses_3"})));

        assert!(tracker.observe_event("session.step.started", &json!({"sessionID": "ses_4"})));
        assert!(!tracker.observe_event("session.execution.interrupted", &json!({"sessionID": "ses_4"})));

        assert!(tracker.observe_event("session.compaction.started", &json!({"sessionID": "ses_5"})));
        assert!(!tracker.observe_event("session.compaction.failed", &json!({"sessionID": "ses_5"})));

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_6"})));
        assert!(!tracker.observe_event("session.deleted", &json!({"sessionID": "ses_6"})));

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_7"})));
        tracker.clear();
        assert!(!tracker.is_active());
    }
}
