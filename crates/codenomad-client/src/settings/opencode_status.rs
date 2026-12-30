use crate::{
    backend::{Backend, read_json},
    history::Result,
};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyReplacement {
    pub path: String,
    pub version: String,
}

pub fn parse_legacy_replacement(value: &Value) -> Option<LegacyReplacement> {
    let object = value.as_object()?;
    let path = object
        .get("path")?
        .as_str()
        .filter(|path| {
            !path.is_empty()
                && crate::within_utf16_units(path, 4096)
                && !path.contains(char::is_control)
        })?
        .to_owned();
    let version = object
        .get("version")?
        .as_str()
        .filter(|version| {
            !version.is_empty() && version.len() <= 256 && !version.contains(char::is_control)
        })?
        .to_owned();
    Some(LegacyReplacement { path, version })
}

pub struct OpenCodeStatus {
    pub current: Option<String>,
    pub running: Option<String>,
    pub minimum: Option<String>,
    pub recommended: Option<String>,
    pub latest: Option<String>,
    pub update_available: bool,
    pub check_failed: bool,
    pub state: &'static str,
    pub restart: Option<&'static str>,
    pub can_upgrade: bool,
    pub legacy_replacement: Option<LegacyReplacement>,
    pub needs_shared_installation: bool,
    pub foreign_installation: bool,
    pub has_installation_source: bool,
    pub binary_path: Option<String>,
}

pub async fn opencode_status(backend: &Backend, recheck: bool) -> Result<OpenCodeStatus> {
    let mut request = backend
        .client
        .get(format!("{}api/opencode/update", backend.base));
    // The host can spend 60 s on the release lookup before probing the daemon.
    #[cfg(not(target_arch = "wasm32"))]
    {
        request = request.timeout(Duration::from_secs(120));
    }
    if recheck {
        request = request.query(&[("recheck", "1")]);
    }
    let response =
        crate::settings::servers::check_relayed_response(backend, request.send().await?, false)
            .await?;
    open_code_status(read_json(response).await?)
}

fn open_code_status(data: Value) -> Result<OpenCodeStatus> {
    let text = |name: &str| {
        data[name]
            .as_str()
            .filter(|value| {
                !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
            })
            .map(str::to_owned)
    };
    let service = data["serviceState"].as_str();
    let state = match (data["state"].as_str(), service) {
        (_, Some("ready" | "restart_available")) => "connected",
        (_, Some("error")) => "serviceError",
        (_, Some("restart_required" | "incompatible")) => "update_required",
        (Some("ready"), _) => "disconnected",
        (Some("missing"), _) => "missing",
        (Some("update_required"), _) => "update_required",
        (Some("error"), _) => "error",
        _ => return Err("Invalid OpenCode status".into()),
    };
    let legacy_present = !data["legacyReplacement"].is_null();
    let legacy_replacement = parse_legacy_replacement(&data["legacyReplacement"]);
    Ok(OpenCodeStatus {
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
        binary_path: data["binaryPath"]
            .as_str()
            .filter(|p| !p.is_empty() && p.len() <= 32768 && !p.contains(char::is_control))
            .map(str::to_owned),
    })
}

#[cfg(test)]
#[test]
fn setup_status_distinguishes_daemon_from_executable_and_redacts_invalid_fields() {
    let data = serde_json::json!({
        "state":"ready", "serviceState":"stopped", "currentVersion":"2.3.0",
        "daemonVersion":"line\nbreak", "minimumVersion":"2.2.3"
    });
    let status = open_code_status(data).unwrap();
    assert_eq!(status.state, "disconnected");
    assert_eq!(status.current.as_deref(), Some("2.3.0"));
    assert!(status.running.is_none());
    assert!(open_code_status(serde_json::json!({"state":"unrecognized"})).is_err());
}

#[cfg(test)]
#[test]
fn setup_status_keeps_restart_decisions_separate_from_update_lookup() {
    for (service, state, label) in [
        (
            "restart_available",
            "connected",
            "settings.opencode.setup.restartAvailable",
        ),
        (
            "restart_required",
            "update_required",
            "settings.opencode.setup.restartRequired",
        ),
    ] {
        let status = open_code_status(serde_json::json!({
            "state":"ready", "serviceState":service, "currentVersion":"2.3.0",
            "daemonVersion":"2.2.5", "checkError":"update_check_failed"
        }))
        .unwrap();
        assert_eq!(status.state, state);
        assert_eq!(status.restart, Some(label));
        assert_eq!(status.running.as_deref(), Some("2.2.5"));
        assert!(status.check_failed);
        assert!(!status.update_available);
    }
}
