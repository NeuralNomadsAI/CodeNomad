//! Protocol metadata types, target validation, and serialized request handling for
//! `developer.status`, `developer.execute`, `developer.restartScope`, and `developer.reconnect`.
use super::{AutomationBridge, actions, lock_recover, restart, windows};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Identity assigned by one owned `ChildHost` session (`rune:<hash>` + per-run UUID).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostIdentity {
    pub(crate) native_identity: String,
    pub(crate) run_id: String,
}

/// Active window incarnation metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveWindow {
    pub(crate) window_id: String,
    pub(crate) window_instance: String,
    pub(crate) document_id: String,
    pub(crate) focused: bool,
}

/// Visible window/tab/session context returned by `action: "context"` and `action: "inspect"`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowContext {
    pub(crate) window_id: String,
    pub(crate) window_instance: String,
    pub(crate) tab_id: Option<String>,
    pub(crate) instance_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) session_open: bool,
}

impl WindowContext {
    pub(crate) fn minimal(window_id: &str, window_instance: &str) -> Self {
        Self {
            window_id: window_id.to_owned(),
            window_instance: window_instance.to_owned(),
            ..Self::default()
        }
    }

    pub(crate) fn to_json(&self, include_session_open: bool) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("windowId".into(), json!(self.window_id));
        obj.insert("windowInstance".into(), json!(self.window_instance));
        if let Some(ref tab_id) = self.tab_id {
            obj.insert("tabId".into(), json!(tab_id));
        }
        if let Some(ref instance_id) = self.instance_id {
            obj.insert("instanceId".into(), json!(instance_id));
        }
        if let Some(ref session_id) = self.session_id {
            obj.insert("sessionId".into(), json!(session_id));
        }
        if include_session_open {
            obj.insert("sessionOpen".into(), json!(self.session_open));
        }
        Value::Object(obj)
    }
}

impl AutomationBridge {
    pub(crate) fn handle_protocol_request(
        &self,
        method: &str,
        params: &Value,
        identity: &HostIdentity,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value, String> {
        match method {
            "developer.restartScope" => {
                restart::handle_restart_scope(self, identity, params, expires, cancelled)
            }
            "developer.reconnect" => {
                restart::handle_reconnect(self, identity, params, Instant::now())
            }
            _ => Ok(self.handle_request(method, params, identity, expires, cancelled)),
        }
    }

    pub(crate) fn handle_request(
        &self,
        method: &str,
        params: &Value,
        identity: &HostIdentity,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Value {
        match method {
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            "preview.targets" | "preview.hold" => {
                super::preview::handle(self, method, params, identity, expires, cancelled)
            }
            "developer.status" => self.handle_status(identity, params),
            "developer.execute" => {
                let Some(_operation) = self.acquire_operation(expires, cancelled) else {
                    return actions::action_error("Native request expired before execution");
                };
                actions::execute(self, identity, params, expires, cancelled)
            }
            _ => actions::action_error("Native capability is not implemented by this Rune host"),
        }
    }

    /// Serialize `developer.execute` operations on this window (matching Tauri's per-window
    /// `operation` mutex and TypeScript's `exclusive()` queue) while honoring request deadlines
    /// and cancellation. Outermost lock: never acquired from UI callbacks or status/target reads.
    fn acquire_operation(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<OperationGuard<'_>> {
        let mut busy = lock_recover(&self.operation_busy);
        while *busy {
            if cancelled() || Instant::now() >= expires {
                return None;
            }
            let remaining = expires.saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(25));
            let (next, _) = self
                .operation_done
                .wait_timeout(busy, slice)
                .unwrap_or_else(|poison| poison.into_inner());
            busy = next;
        }
        if cancelled() || Instant::now() >= expires {
            return None;
        }
        *busy = true;
        Some(OperationGuard { bridge: self })
    }

    pub(super) fn handle_status(&self, identity: &HostIdentity, params: &Value) -> Value {
        let active = self.active_window();
        let matched = active
            .as_ref()
            .filter(|window| matches_selector(identity, window, params));

        json!({
            "status": windows::window_status(identity, matched),
            "logs": self.diagnostics_logs(),
        })
    }

    pub(in crate::platform) fn verify_target(
        &self,
        identity: &HostIdentity,
        params: &Value,
    ) -> Result<(), Value> {
        let Some(window) = self.active_window() else {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        };
        if !matches_selector(identity, &window, params) {
            return Err(actions::target_error(
                "The selected window is unavailable; choose a window in inspect({targets:true})",
            ));
        }
        Ok(())
    }

    pub(in crate::platform) fn verify_document(&self, expected: &str) -> Result<(), Value> {
        let Some(window) = self.active_window() else {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        };
        if window.document_id != expected {
            return Err(actions::document_error(
                "The selected window document changed; inspect again",
            ));
        }
        Ok(())
    }
}

struct OperationGuard<'a> {
    bridge: &'a AutomationBridge,
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        let mut busy = lock_recover(&self.bridge.operation_busy);
        *busy = false;
        self.bridge.operation_done.notify_all();
    }
}

fn matches_selector(identity: &HostIdentity, window: &ActiveWindow, params: &Value) -> bool {
    [
        ("runId", identity.run_id.as_str()),
        ("windowId", window.window_id.as_str()),
        ("windowInstance", window.window_instance.as_str()),
    ]
    .into_iter()
    .all(|(key, expected)| {
        params
            .get(key)
            .is_none_or(|value| value.as_str() == Some(expected))
    })
}
