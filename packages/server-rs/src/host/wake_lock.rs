//! Server-side OS system sleep prevention while an agent session or Mission is actively working
//! in autonomous `--desktop-daemon` mode, so the computer stays awake even with all windows closed
//! and returns to normal sleep as soon as work finishes.

use std::{collections::HashSet, sync::Mutex};

use serde_json::Value;

const MAX_TRACKED_WORK: usize = 1024;

#[derive(Default)]
struct WorkTracker {
    sessions: HashSet<String>,
    missions: HashSet<String>,
}

impl WorkTracker {
    fn is_active(&self) -> bool {
        !self.sessions.is_empty() || !self.missions.is_empty()
    }

    fn observe_event(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "session.status" => {
                let Some(id) = data["sessionID"].as_str().filter(|s| !s.is_empty()) else {
                    return self.is_active();
                };
                match data["status"]["type"].as_str() {
                    Some("busy" | "retry") => {
                        if self.sessions.len() < MAX_TRACKED_WORK {
                            self.sessions.insert(id.to_owned());
                        }
                    }
                    Some("idle") => {
                        self.sessions.remove(id);
                    }
                    _ => {}
                }
            }
            "session.idle" => {
                if let Some(id) = data["sessionID"].as_str() {
                    self.sessions.remove(id);
                }
            }
            "session.deleted" => {
                if let Some(id) = data["sessionID"].as_str().or_else(|| data["info"]["id"].as_str()) {
                    self.sessions.remove(id);
                }
            }
            "mission.updated" | "mission.status" | "mission.run.updated" => {
                let id = data["missionId"]
                    .as_str()
                    .or_else(|| data["missionID"].as_str())
                    .or_else(|| data["id"].as_str())
                    .or_else(|| data["mission"]["id"].as_str());
                let status = data["status"].as_str().or_else(|| data["mission"]["status"].as_str());
                if let (Some(id), Some(status)) = (id.filter(|s| !s.is_empty()), status) {
                    match status {
                        "running" | "active" => {
                            if self.missions.len() < MAX_TRACKED_WORK {
                                self.missions.insert(id.to_owned());
                            }
                        }
                        "idle" | "completed" | "failed" | "stopped" | "paused" | "draft" => {
                            self.missions.remove(id);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.is_active()
    }

    fn clear(&mut self) {
        self.sessions.clear();
        self.missions.clear();
    }
}

#[derive(Default)]
struct WakeState {
    tracker: WorkTracker,
    guard: Option<OsWakeGuard>,
}

/// Holds an OS system-sleep assertion (display may still sleep) whenever `--desktop-daemon`
/// observes active agent sessions or running Missions, releasing it immediately when idle.
#[derive(Default)]
pub struct ActivityWakeLock {
    inner: Mutex<WakeState>,
}

impl ActivityWakeLock {
    pub fn observe_event(&self, kind: &str, data: &Value) {
        let enabled = !cfg!(test) && crate::config::desktop_daemon() && !crate::bench::isolated_opencode();
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let active = state.tracker.observe_event(kind, data);
        if !enabled {
            state.guard = None;
            return;
        }
        if active {
            if state.guard.is_none() {
                state.guard = OsWakeGuard::acquire();
            }
        } else {
            state.guard = None;
        }
    }

    pub fn clear_all(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.tracker.clear();
        state.guard = None;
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
    fn tracker_holds_while_sessions_or_missions_are_busy_and_releases_when_idle() {
        let mut tracker = WorkTracker::default();
        assert!(!tracker.is_active());

        assert!(tracker.observe_event("session.status", &json!({"sessionID": "ses_1", "status": {"type": "busy"}})));
        assert!(tracker.observe_event("session.status", &json!({"sessionID": "ses_2", "status": {"type": "retry"}})));
        assert!(tracker.observe_event("session.status", &json!({"sessionID": "ses_1", "status": {"type": "idle"}})));
        assert!(tracker.is_active(), "ses_2 still retrying");
        assert!(!tracker.observe_event("session.idle", &json!({"sessionID": "ses_2"})));

        assert!(tracker.observe_event("session.status", &json!({"sessionID": "ses_3", "status": {"type": "busy"}})));
        assert!(!tracker.observe_event("session.deleted", &json!({"sessionID": "ses_3"})));

        assert!(tracker.observe_event("mission.updated", &json!({"missionId": "msn_1", "status": "running"})));
        assert!(tracker.is_active());
        assert!(!tracker.observe_event("mission.updated", &json!({"missionId": "msn_1", "status": "completed"})));

        assert!(tracker.observe_event("session.status", &json!({"sessionID": "ses_4", "status": {"type": "busy"}})));
        tracker.clear();
        assert!(!tracker.is_active());
    }
}
