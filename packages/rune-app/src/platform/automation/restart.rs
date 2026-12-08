//! Scoped desktop relaunch and reconnect handoff for `developer.restartScope` and
//! `developer.reconnect`, matching `packages/server-rs/src/automation/developer/restart.rs`.
use super::{AutomationBridge, HostIdentity, MAIN_WINDOW_ID};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const RELAUNCH_MARKER: &str = "--codenomad-automation-relaunch";
pub(crate) const RELAUNCH_ENV: &str = "CODENOMAD_AUTOMATION_RELAUNCH";
pub(super) const RESTART_DELAY: Duration = Duration::from_millis(100);
// The client may wait 95 s for a lost ACK before spending 95 s reconnecting.
pub(super) const RECONNECT_RECEIPT_TTL: Duration = Duration::from_secs(2 * 95);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeveloperRestart {
    pub(crate) run_id: String,
    pub(crate) native_identity: String,
    pub(crate) window_id: String,
    pub(crate) window_instance: Option<String>,
    pub(crate) restart_id: String,
}

impl DeveloperRestart {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let run_id = obj.get("runId")?.as_str()?.to_owned();
        let native_identity = obj.get("nativeIdentity")?.as_str()?.to_owned();
        let window_id = obj.get("windowId")?.as_str()?.to_owned();
        let restart_id = obj.get("restartId")?.as_str()?.to_owned();
        let window_instance = match obj.get("windowInstance") {
            None => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return None,
        };
        let expected_fields = if window_instance.is_some() { 5 } else { 4 };
        if obj.len() != expected_fields {
            return None;
        }
        let parsed = Self {
            run_id,
            native_identity,
            window_id,
            window_instance,
            restart_id,
        };
        parsed.valid().then_some(parsed)
    }

    pub(crate) fn valid(&self) -> bool {
        let bounded = |text: &str| (1..=128).contains(&text.len());
        valid_uuid_v4(&self.restart_id)
            && bounded(&self.run_id)
            && bounded(&self.native_identity)
            && bounded(&self.window_id)
            && self.window_instance.as_deref().is_none_or(bounded)
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("runId".into(), json!(self.run_id));
        obj.insert("nativeIdentity".into(), json!(self.native_identity));
        obj.insert("windowId".into(), json!(self.window_id));
        if let Some(ref instance) = self.window_instance {
            obj.insert("windowInstance".into(), json!(instance));
        }
        obj.insert("restartId".into(), json!(self.restart_id));
        Value::Object(obj)
    }
}

/// Validates a canonical lowercase RFC 4122 UUID v4 string (`xxxxxxxx-xxxx-4xxx-[89ab]xxx-xxxxxxxxxxxx`).
pub(crate) fn valid_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, &byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if byte != b'-' {
                    return false;
                }
            }
            14 => {
                if byte != b'4' {
                    return false;
                }
            }
            19 => {
                if !matches!(byte, b'8' | b'9' | b'a' | b'b') {
                    return false;
                }
            }
            _ => {
                if !matches!(byte, b'0'..=b'9' | b'a'..=b'f') {
                    return false;
                }
            }
        }
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RelaunchPlan {
    pub(crate) executable: PathBuf,
    pub(crate) restart: DeveloperRestart,
}

impl RelaunchPlan {
    pub(crate) fn spawn(&self) -> Result<(), String> {
        let payload = self.restart.to_json().to_string();
        let mut command = Command::new(&self.executable);
        #[cfg(not(mobile))]
        if let Ok(profile) = crate::platform::data_profiles::active() {
            use crate::platform::data_profiles::AUTOMATION_PROFILE;
            command.env("CLI_CONFIG", &profile.config_file);
            match profile.automation_key() {
                Some(key) => {
                    command.env(AUTOMATION_PROFILE, key);
                }
                None => {
                    command.env_remove(AUTOMATION_PROFILE);
                }
            }
        }
        command
            .arg(RELAUNCH_MARKER)
            .env(RELAUNCH_ENV, payload)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("Failed to relaunch CodeNomad Rune: {err}"))
    }
}

/// Hook allowing tests to observe and verify scoped relaunch without spawning a real process.
pub(crate) trait RelaunchScheduler: Send + Sync {
    fn schedule(
        &self,
        plan: RelaunchPlan,
        delay: Duration,
        quit: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String>;
}

struct ProcessRelaunchScheduler {
    bridge: Arc<AutomationBridge>,
}

impl RelaunchScheduler for ProcessRelaunchScheduler {
    fn schedule(
        &self,
        plan: RelaunchPlan,
        delay: Duration,
        quit: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        let expected = plan.restart.clone();
        self.bridge.store_pending_relaunch(plan);
        let bridge = Arc::clone(&self.bridge);
        std::thread::Builder::new()
            .name("codenomad-automation-restart".into())
            .spawn(move || {
                std::thread::sleep(delay);
                // Re-verify the exact window is still live before quitting; if it changed or
                // closed during the delay, discard the pending relaunch cleanly.
                let still_matches = bridge.active_window().is_some_and(|active| {
                    active.window_id == expected.window_id
                        && expected
                            .window_instance
                            .as_deref()
                            .is_none_or(|inst| inst == active.window_instance)
                });
                if still_matches {
                    quit();
                } else {
                    let _ = bridge.take_pending_relaunch();
                    bridge.release_restart();
                }
            })
            .map(|_| ())
            .map_err(|err| {
                let _ = self.bridge.take_pending_relaunch();
                self.bridge.release_restart();
                format!("Failed to schedule CodeNomad restart: {err}")
            })
    }
}

pub(super) fn default_scheduler(bridge: Arc<AutomationBridge>) -> Arc<dyn RelaunchScheduler> {
    Arc::new(ProcessRelaunchScheduler { bridge })
}

/// Parse startup handoff passed by a preceding `developer.restartScope`.
/// Requires the process argument list to be exactly `[RELAUNCH_MARKER]`.
pub(crate) fn parse_startup_handoff(
    args: &[String],
    raw_env: Option<&str>,
) -> Option<DeveloperRestart> {
    let raw = raw_env?;
    if args != [RELAUNCH_MARKER] {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    DeveloperRestart::parse(&parsed)
}

/// Handle `developer.restartScope`: validate target receipt, enforce request expiry/cancellation,
/// reserve a single restart, schedule clean quit + scoped relaunch after `RESTART_DELAY`, and
/// return the receipt ACK.
pub(super) fn handle_restart_scope(
    bridge: &AutomationBridge,
    identity: &HostIdentity,
    params: &Value,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Value, String> {
    if cancelled() || Instant::now() >= expires {
        return Err("Native request expired before execution".to_owned());
    }

    let expected = DeveloperRestart::parse(params)
        .ok_or_else(|| "Invalid developer restart target".to_owned())?;

    let active = bridge.active_window().ok_or_else(|| {
        "The selected window is unavailable; choose a window in inspect({targets:true})".to_owned()
    })?;

    if expected.native_identity != identity.native_identity
        || expected.run_id != identity.run_id
        || expected.window_id != active.window_id
        || expected
            .window_instance
            .as_deref()
            .is_some_and(|inst| inst != active.window_instance)
    {
        return Err(
            "The selected window is unavailable; choose a window in inspect({targets:true})"
                .to_owned(),
        );
    }

    let executable = bridge
        .relaunch_executable()
        .ok_or_else(|| "The inspected CodeNomad executable is unavailable".to_owned())?;

    if cancelled() || Instant::now() >= expires {
        return Err("Native request expired before execution".to_owned());
    }

    if !bridge.reserve_restart() {
        return Err("A CodeNomad restart is already in progress".to_owned());
    }

    let plan = RelaunchPlan {
        executable,
        restart: expected.clone(),
    };
    let dispatcher = bridge.dispatcher();
    let quit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(ref dispatcher) = dispatcher {
            crate::platform::close_reason::arm(
                crate::platform::close_reason::CloseCause::AutomationRestart,
            );
            dispatcher.quit();
        }
    });
    let scheduler = bridge.relaunch_scheduler();
    if let Err(err) = scheduler.schedule(plan, RESTART_DELAY, quit) {
        bridge.release_restart();
        return Err(err);
    }

    Ok(expected.to_json())
}

/// Handle `developer.reconnect`: confirm the successor process matches the previous restart
/// receipt within `RECONNECT_RECEIPT_TTL` and return its current window status.
pub(super) fn handle_reconnect(
    bridge: &AutomationBridge,
    identity: &HostIdentity,
    params: &Value,
    now: Instant,
) -> Result<Value, String> {
    let expected = DeveloperRestart::parse(params)
        .ok_or_else(|| "Invalid developer restart target".to_owned())?;
    let no_match = || "No matching CodeNomad relaunch".to_owned();

    let started_at = bridge
        .matching_previous_restart(&expected)
        .ok_or_else(no_match)?;
    if now.saturating_duration_since(started_at) >= RECONNECT_RECEIPT_TTL {
        return Err(no_match());
    }

    let active = bridge.active_window();
    let state = match active.as_ref() {
        Some(win) if win.window_id == expected.window_id => "ready",
        _ if expected.window_id != MAIN_WINDOW_ID || bridge.is_closed() => "missing",
        _ => "starting",
    };

    let mut status = json!({
        "state": state,
        "runId": identity.run_id,
        "nativeIdentity": identity.native_identity,
        "windowId": expected.window_id,
        "restartId": expected.restart_id,
    });
    if let Some(win) = active
        .as_ref()
        .filter(|w| w.window_id == expected.window_id)
    {
        status["windowInstance"] = json!(win.window_instance);
    }

    Ok(json!({
        "status": status,
        "logs": bridge.diagnostics_logs(),
    }))
}
