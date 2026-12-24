//! OpenCode service status metadata and lifecycle actions (`GET /api/opencode/update`,
//! `POST /api/opencode/service` for Connect, Restart, and Reload configuration).
use crate::backend::Backend;
use codenomad_client::{
    backend::read_json,
    history::Result,
    settings::{
        LegacyReplacement, OpenCodeStatus, parse_legacy_replacement,
        servers::check_relayed_response,
    },
};
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SetupExtras {
    pub(super) raw_state: String,
    pub(super) service_state: Option<String>,
    pub(super) can_restart: bool,
    pub(super) can_reload: bool,
    pub(super) incompatibility_reason: Option<String>,
    pub(super) install_block: Option<(&'static str, String)>,
}

impl SetupExtras {
    pub(super) fn is_connected(&self) -> bool {
        matches!(
            self.service_state.as_deref(),
            Some("ready" | "restart_available")
        )
    }

    pub(super) fn can_connect(&self) -> bool {
        self.raw_state == "ready"
            && !self.is_connected()
            && !matches!(
                self.service_state.as_deref(),
                Some("restart_required" | "incompatible")
            )
    }

    pub(super) fn prominent_restart(&self) -> bool {
        self.can_restart
            && matches!(
                self.service_state.as_deref(),
                Some("restart_required" | "restart_available")
            )
    }

    pub(super) fn needs_manual(&self, status: &OpenCodeStatus) -> bool {
        !status.can_upgrade
            && (status.update_available
                || self.raw_state == "missing"
                || self.raw_state == "update_required"
                || self.service_state.as_deref() == Some("incompatible"))
    }

    pub(super) fn incompatibility_alert_key(&self) -> Option<&'static str> {
        match self.incompatibility_reason.as_deref() {
            Some("canonical_api") => Some("settings.opencode.setup.canonical_api"),
            Some("session_environment") => Some("settings.opencode.setup.session_environment"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ServiceAction {
    Connect,
    Restart,
    Reload,
}

impl ServiceAction {
    pub(super) fn progress_key(self) -> &'static str {
        match self {
            Self::Connect => "settings.opencode.setup.progress.start",
            Self::Restart => "settings.opencode.setup.progress.restart",
            Self::Reload => "settings.opencode.setup.progress.reload",
        }
    }

    fn payload(self) -> Value {
        match self {
            Self::Connect => json!({ "restart": false }),
            Self::Restart => json!({ "restart": true }),
            Self::Reload => json!({ "reload": true }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ConfirmKind {
    LegacyReplacement(LegacyReplacement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feedback {
    Checked,
    Reloaded,
}

impl Feedback {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Checked => "settings.opencode.setup.checked",
            Self::Reloaded => "settings.opencode.setup.reloaded",
        }
    }
}

pub(super) struct ParsedStatus {
    pub(super) status: OpenCodeStatus,
    pub(super) extras: SetupExtras,
}

pub(super) fn parse_status(data: Value) -> Result<ParsedStatus> {
    let path = |value: &Value| {
        value
            .as_str()
            .filter(|p| !p.is_empty() && p.len() <= 32768 && !p.contains(char::is_control))
            .map(str::to_owned)
    };
    let text = |name: &str| {
        data[name]
            .as_str()
            .filter(|value| {
                !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
            })
            .map(str::to_owned)
    };
    let raw_state = data["state"].as_str().ok_or("Invalid OpenCode status")?;
    let service = data["serviceState"].as_str();
    let state = match (raw_state, service) {
        (_, Some("ready" | "restart_available")) => "connected",
        (_, Some("error")) => "serviceError",
        (_, Some("restart_required" | "incompatible")) => "update_required",
        ("ready", _) => "disconnected",
        ("missing", _) => "missing",
        ("update_required", _) => "update_required",
        ("error", _) => "error",
        _ => return Err("Invalid OpenCode status".into()),
    };
    let legacy_present = !data["legacyReplacement"].is_null();
    let legacy_replacement = parse_legacy_replacement(&data["legacyReplacement"]);
    let status = OpenCodeStatus {
        state,
        restart: match service {
            Some("restart_available") => Some("settings.opencode.setup.restartAvailable"),
            Some("restart_required") => Some("settings.opencode.setup.restartRequired"),
            _ => None,
        },
        current: text("currentVersion"),
        running: text("daemonVersion"),
        minimum: text("minimumVersion"),
        recommended: text("recommendedVersion"),
        latest: text("latestVersion"),
        update_available: data["updateAvailable"] == true,
        check_failed: data["checkError"] == "update_check_failed",
        can_upgrade: data["canUpgrade"] == true
            && (!legacy_present || legacy_replacement.is_some()),
        legacy_replacement,
        needs_shared_installation: data["needsSharedInstallation"] == true,
        foreign_installation: data["foreignInstallation"].is_object()
            && data["installationSource"] != "managed",
        has_installation_source: data["installationSource"]
            .as_str()
            .is_some_and(|source| !source.is_empty()),
        binary_path: path(&data["binaryPath"]),
    };
    let blocked = &data["foreignInstallation"]["blocked"];
    let install_block = match blocked["reason"].as_str() {
        Some("occupied") => Some("settings.opencode.setup.foreign.blocked.occupied"),
        Some("unwritable") => Some("settings.opencode.setup.foreign.blocked.unwritable"),
        _ => None,
    }
    .zip(path(&blocked["path"]));
    let extras = SetupExtras {
        raw_state: raw_state.to_owned(),
        service_state: text("serviceState"),
        can_restart: data["canRestart"] == true,
        can_reload: data["canReload"] == true,
        incompatibility_reason: text("incompatibilityReason"),
        install_block,
    };
    Ok(ParsedStatus { status, extras })
}

/// What a folder refused for an outdated OpenCode still waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    /// OpenCode is still to be installed or updated.
    Update,
    /// This installed release is recent enough: only the running service is behind.
    Restart(String),
    /// The installed release is recent enough and nothing runs: a restart is between its stop and
    /// its start, or the service was stopped.
    Stopped,
    /// Folders open again.
    Ready,
}

impl Service {
    fn of(parsed: &ParsedStatus) -> Self {
        let extras = &parsed.extras;
        match extras.service_state.as_deref() {
            Some("ready" | "restart_available") => Self::Ready,
            Some("stopped") if extras.raw_state == "ready" => Self::Stopped,
            _ if extras.raw_state == "ready" && extras.prominent_restart() => {
                Self::Restart(parsed.status.current.clone().unwrap_or_default())
            }
            _ => Self::Update,
        }
    }
}

/// The shared service as the server sees it, without asking the registry.
pub(crate) async fn read_service(backend: &Backend) -> Option<Service> {
    let status = read_status(backend, Some("local")).await.ok()?;
    Some(Service::of(&status))
}

/// The Restart of Settings, asked for from the refusal itself.
pub(crate) async fn restart_service(backend: &Backend) -> Option<Service> {
    let status = run_service_action(backend, ServiceAction::Restart).await;
    Some(Service::of(&status.ok()?))
}

pub(super) async fn fetch_status(backend: &Backend, recheck: bool) -> Result<ParsedStatus> {
    read_status(backend, recheck.then_some("recheck")).await
}

async fn read_status(backend: &Backend, flag: Option<&str>) -> Result<ParsedStatus> {
    let mut request = backend
        .client
        .get(format!("{}api/opencode/update", backend.base));
    #[cfg(not(target_arch = "wasm32"))]
    {
        request = request.timeout(Duration::from_secs(120));
    }
    #[cfg(target_arch = "wasm32")]
    {
        request = request.fetch_cache_no_store();
    }
    if let Some(flag) = flag {
        request = request.query(&[(flag, "1")]);
    }
    let response = check_relayed_response(backend, request.send().await?, false).await?;
    parse_status(read_json(response).await?)
}

pub(super) async fn run_service_action(
    backend: &Backend,
    action: ServiceAction,
) -> Result<ParsedStatus> {
    let request = backend
        .client
        .post(format!("{}api/opencode/service", backend.base))
        .json(&action.payload());
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(120));
    let response = check_relayed_response(backend, request.send().await?, false).await?;
    parse_status(read_json(response).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_update_leaves_only_the_restart() {
        let of = |state: &str, service: &str| {
            Service::of(
                &parse_status(json!({"state": state, "serviceState": service,
                    "currentVersion": "2.6.7", "canRestart": true}))
                .unwrap(),
            )
        };
        assert_eq!(
            of("ready", "restart_required"),
            Service::Restart("2.6.7".into())
        );
        assert_eq!(of("update_required", "restart_required"), Service::Update);
        assert_eq!(of("update_required", "stopped"), Service::Update);
        assert_eq!(of("ready", "stopped"), Service::Stopped);
        assert_eq!(of("ready", "ready"), Service::Ready);
    }

    #[test]
    fn a_failed_release_lookup_keeps_the_offered_update() {
        let status = |extra: Value| {
            let mut data = json!({"state": "update_required", "currentVersion": "2.4.2",
                "binaryPath": "/bin/opencode"});
            data.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            parse_status(data).unwrap()
        };
        let mut panel = super::super::Status::default();
        panel.set_parsed_status(
            Some(status(
                json!({"latestVersion": "2.6.7", "canUpgrade": true}),
            )),
            false,
        );
        panel.set_parsed_status(
            Some(status(json!({"checkError": "update_check_failed"}))),
            true,
        );
        let shown = panel.value.unwrap();
        assert!(shown.check_failed && shown.can_upgrade);
        assert_eq!(shown.latest.as_deref(), Some("2.6.7"));
    }

    #[test]
    fn parses_connect_restart_reload_and_incompatibility_flags() {
        let disconnected = parse_status(json!({
            "state": "ready",
            "serviceState": "stopped",
            "currentVersion": "2.4.2",
            "minimumVersion": "2.2.3",
            "recommendedVersion": "2.4.2",
            "canRestart": false,
            "canReload": false
        }))
        .unwrap();
        assert_eq!(disconnected.status.state, "disconnected");
        assert!(disconnected.extras.can_connect());
        assert!(!disconnected.extras.is_connected());
        assert!(!disconnected.extras.prominent_restart());

        let connected = parse_status(json!({
            "state": "ready",
            "serviceState": "restart_available",
            "currentVersion": "2.4.2",
            "daemonVersion": "2.4.0",
            "minimumVersion": "2.2.3",
            "recommendedVersion": "2.4.2",
            "canRestart": true,
            "canReload": true
        }))
        .unwrap();
        assert_eq!(connected.status.state, "connected");
        assert!(connected.extras.is_connected());
        assert!(!connected.extras.can_connect());
        assert!(connected.extras.prominent_restart());
        assert!(connected.extras.can_restart);
        assert!(connected.extras.can_reload);

        let incompatible = parse_status(json!({
            "state": "ready",
            "serviceState": "incompatible",
            "currentVersion": "2.4.2",
            "daemonVersion": "2.1.0",
            "minimumVersion": "2.2.3",
            "incompatibilityReason": "canonical_api",
            "canRestart": true
        }))
        .unwrap();
        assert!(!incompatible.extras.can_connect());
        assert_eq!(
            incompatible.extras.incompatibility_alert_key(),
            Some("settings.opencode.setup.canonical_api")
        );
        assert!(incompatible.extras.needs_manual(&incompatible.status));
    }

    #[test]
    fn preserves_legacy_replacement_and_rejects_malformed_legacy_payload() {
        let legacy = parse_status(json!({
            "state": "update_required",
            "currentVersion": "1.15.1",
            "latestVersion": "2.4.2",
            "updateAvailable": true,
            "canUpgrade": true,
            "binaryPath": "/usr/local/bin/opencode",
            "legacyReplacement": {
                "path": "/usr/local/bin/opencode",
                "version": "1.15.1"
            }
        }))
        .unwrap();
        assert!(legacy.status.can_upgrade);
        assert_eq!(
            legacy.status.legacy_replacement,
            Some(LegacyReplacement {
                path: "/usr/local/bin/opencode".into(),
                version: "1.15.1".into(),
            })
        );

        let malformed = parse_status(json!({
            "state": "update_required",
            "currentVersion": "1.15.1",
            "latestVersion": "2.4.2",
            "updateAvailable": true,
            "canUpgrade": true,
            "binaryPath": "/usr/local/bin/opencode",
            "legacyReplacement": {
                "path": "",
                "version": "1.15.1"
            }
        }))
        .unwrap();
        assert!(!malformed.status.can_upgrade);
        assert!(malformed.status.legacy_replacement.is_none());
    }
}
