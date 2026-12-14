use crate::backend::{Backend, read_json_limited};
use std::time::Duration;

const FAILED: &str = "settings.opencode.setup.actionFailed";

pub async fn local_opencode_offer(
    backend: &Backend,
) -> crate::history::Result<super::OpenCodeStatus> {
    if !opencode_local(backend).await? {
        return Err("OpenCode maintenance requires the local host".into());
    }
    super::opencode_status(backend, false).await
}

pub async fn opencode_offer(backend: &Backend) -> crate::history::Result<super::OpenCodeStatus> {
    if backend.client.relayed() {
        backend.attest_server().await?;
    } else if backend.client.is_paired_device() {
        let meta = super::info::metadata(backend).await?;
        if backend.client.server_identity().is_none()
            || backend.client.attestation_revoked()
            || meta["apiContract"] != 1
            || !meta["capabilities"]
                .as_array()
                .is_some_and(|caps| caps.iter().any(|cap| cap == "opencode-admin"))
        {
            return Err("OpenCode maintenance unavailable on this server".into());
        }
    } else {
        return local_opencode_offer(backend).await;
    }
    super::opencode_status(backend, false).await
}

pub async fn opencode_local(backend: &Backend) -> crate::history::Result<bool> {
    Ok(super::info::metadata(backend).await?["localRequest"] == true)
}

fn install_error_key(code: Option<&str>) -> &'static str {
    match code {
        Some("installation_busy") => "settings.opencode.setup.installation_busy",
        Some("installation_in_use") => "settings.opencode.setup.installation_in_use",
        Some("legacy_replacement_required") => {
            "settings.opencode.setup.legacy_replacement_required"
        }
        Some("legacy_removed_install_failed") => {
            "settings.opencode.setup.legacy_removed_install_failed"
        }
        Some("legacy_partially_removed") => "settings.opencode.setup.legacy_partially_removed",
        _ => FAILED,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    Message(&'static str),
    Relay(super::servers::RemoteAdmissionError),
}

pub async fn install_opencode_checked(
    backend: &Backend,
    replace_legacy: Option<&super::LegacyReplacement>,
) -> Result<(), InstallError> {
    let body = match replace_legacy {
        Some(legacy) => serde_json::json!({
            "replaceLegacy": {
                "path": legacy.path,
                "version": legacy.version,
            }
        }),
        None => serde_json::json!({}),
    };
    let response = backend
        .client
        .post(format!("{}api/opencode/update", backend.base))
        .timeout(Duration::from_secs(300))
        .json(&body)
        .send()
        .await
        .map_err(|_| InstallError::Message(FAILED))?;
    let status = response.status();
    let value = read_json_limited(response, 4096).await.ok();
    if !status.is_success()
        && backend.client.relayed()
        && let Some(err) = super::servers::relay_response_failure(status, value.as_ref(), false)
    {
        return Err(InstallError::Relay(err));
    }
    let value = value.ok_or(InstallError::Message(FAILED))?;
    if status.is_success()
        && value["success"] == true
        && value["version"]
            .as_str()
            .is_some_and(|version| !version.is_empty() && version.len() <= 256)
    {
        return Ok(());
    }
    Err(InstallError::Message(install_error_key(
        value["error"].as_str(),
    )))
}

pub async fn install_opencode(
    backend: &Backend,
    replace_legacy: Option<&super::LegacyReplacement>,
) -> Result<(), &'static str> {
    install_opencode_checked(backend, replace_legacy)
        .await
        .map_err(|err| match err {
            InstallError::Message(key) => key,
            InstallError::Relay(_) => FAILED,
        })
}

const MAX_VALIDATION_BYTES: usize = 16 * 1024;
const MAX_LOGIN_START_BYTES: usize = 4 * 1024;
const MAX_LOGS_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_LOGS_TEXT_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinaryValidation {
    pub valid: bool,
    pub version: Option<String>,
    pub error: Option<String>,
    pub v2_required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginStartState {
    On,
    Off,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginStartError {
    UnsupportedBinary,
    Failed,
    Relay(super::servers::RemoteAdmissionError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenCodeLogs {
    pub path: String,
    pub text: String,
    pub truncated: bool,
}

fn clean_text(value: &serde_json::Value, max: usize) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= max && !text.contains(char::is_control))
        .map(str::to_owned)
}

fn sanitize_diagnostic(value: &serde_json::Value, max: usize) -> Option<String> {
    let raw = value.as_str()?;
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            '\r' | '\n' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        };
        let Some(ch) = mapped else {
            continue;
        };
        if ch.is_whitespace() {
            if !prev_space && out.len() < max {
                out.push(' ');
                prev_space = true;
            }
        } else {
            if out.len() + ch.len_utf8() > max {
                break;
            }
            out.push(ch);
            prev_space = false;
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn parse_binary_validation(value: serde_json::Value) -> crate::history::Result<BinaryValidation> {
    let valid = value["valid"]
        .as_bool()
        .ok_or("Invalid binary validation response")?;
    let v2_required = value["errorCode"].as_str() == Some("opencode_v2_required");
    if valid && v2_required {
        return Err("Contradictory binary validation response".into());
    }
    Ok(BinaryValidation {
        valid,
        version: clean_text(&value["version"], 256),
        error: sanitize_diagnostic(&value["error"], 240),
        v2_required,
    })
}

pub async fn validate_opencode_binary(
    backend: &Backend,
    path: &str,
) -> crate::history::Result<BinaryValidation> {
    let request = backend
        .client
        .post(format!("{}api/storage/binaries/validate", backend.base))
        .json(&serde_json::json!({ "path": path }));
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(30));
    let response = request.send().await?;
    let status = response.status();
    let value = read_json_limited(response, MAX_VALIDATION_BYTES).await?;
    if !status.is_success() {
        return Err(sanitize_diagnostic(&value["error"], 240)
            .unwrap_or_else(|| "Binary validation failed".into())
            .into());
    }
    parse_binary_validation(value)
}

fn parse_login_start(value: serde_json::Value) -> crate::history::Result<LoginStartState> {
    match value["state"].as_str() {
        Some("on") => Ok(LoginStartState::On),
        Some("off") => Ok(LoginStartState::Off),
        Some("unavailable") => Ok(LoginStartState::Unavailable),
        _ => Err("Invalid login start state".into()),
    }
}

pub async fn opencode_login_start(backend: &Backend) -> crate::history::Result<LoginStartState> {
    let request = backend
        .client
        .get(format!("{}api/opencode/login-start", backend.base));
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(15));
    let response =
        super::servers::check_relayed_response(backend, request.send().await?, true).await?;
    parse_login_start(read_json_limited(response, MAX_LOGIN_START_BYTES).await?)
}

fn parse_login_start_mutation(
    value: serde_json::Value,
    enabled: bool,
) -> Result<LoginStartState, LoginStartError> {
    let expected = if enabled {
        LoginStartState::On
    } else {
        LoginStartState::Off
    };
    match parse_login_start(value) {
        Ok(state) if state == expected => Ok(state),
        _ => Err(LoginStartError::Failed),
    }
}

pub async fn set_opencode_login_start(
    backend: &Backend,
    enabled: bool,
) -> Result<LoginStartState, LoginStartError> {
    let request = backend
        .client
        .post(format!("{}api/opencode/login-start", backend.base))
        .json(&serde_json::json!({ "enabled": enabled }));
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(30));
    let response = request.send().await.map_err(|_| LoginStartError::Failed)?;
    let status = response.status();
    let value = read_json_limited(response, MAX_LOGIN_START_BYTES)
        .await
        .ok();
    if !status.is_success() && backend.client.relayed() {
        let human_required = status == reqwest::StatusCode::UNAUTHORIZED
            && value.as_ref().and_then(|v| v["error"].as_str())
                == Some("login-start-human-required");
        if !human_required
            && let Some(err) = super::servers::relay_response_failure(status, value.as_ref(), true)
        {
            return Err(LoginStartError::Relay(err));
        }
    }
    let value = value.ok_or(LoginStartError::Failed)?;
    if status.is_success() {
        return parse_login_start_mutation(value, enabled);
    }
    Err(match value["error"].as_str() {
        Some("login-start-unsupported-binary") => LoginStartError::UnsupportedBinary,
        _ => LoginStartError::Failed,
    })
}

fn parse_opencode_logs(value: serde_json::Value) -> crate::history::Result<OpenCodeLogs> {
    let path = clean_text(&value["path"], 32_768).ok_or("Invalid OpenCode log path")?;
    let text = value["text"]
        .as_str()
        .filter(|text| text.len() <= MAX_LOGS_TEXT_BYTES)
        .ok_or("Invalid OpenCode log text")?
        .to_owned();
    let truncated = value["truncated"]
        .as_bool()
        .ok_or("Invalid OpenCode log truncated flag")?;
    Ok(OpenCodeLogs {
        path,
        text,
        truncated,
    })
}

pub async fn opencode_logs(backend: &Backend) -> crate::history::Result<OpenCodeLogs> {
    let request = backend
        .client
        .get(format!("{}api/opencode/logs", backend.base));
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(20));
    let response = request.send().await?.error_for_status()?;
    parse_opencode_logs(read_json_limited(response, MAX_LOGS_RESPONSE_BYTES).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(not(target_arch = "wasm32"))]
    fn check_host_offer(paired: bool, notes: String, denied_meta: Option<serde_json::Value>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let base = format!("http://{}/", listener.local_addr().unwrap());
                let backend = if paired {
                    Backend::connect_with_device_cookie_for_loopback_test(
                        &base,
                        "https://host.example",
                        "fixture",
                    )
                    .unwrap()
                } else {
                    Backend::unauthenticated(&base).unwrap()
                };
                let meta = json!({
                    "apiContract": 1, "serverId": "fixture", "localRequest": !paired,
                    "capabilities": ["opencode-admin"], "update": {"notes": notes}
                });
                let denied = denied_meta.is_some();
                tokio::spawn(async move {
                    let mut probes = [meta.clone(), denied_meta.unwrap_or(meta)].into_iter();
                    while let Ok((mut stream, _)) = listener.accept().await {
                        let mut buf = [0; 4096];
                        let n = stream.read(&mut buf).await.unwrap();
                        let body = if buf[..n].starts_with(b"GET /api/meta ") {
                            probes.next().unwrap().to_string()
                        } else {
                            assert!(buf[..n].starts_with(b"GET /api/opencode/update "));
                            json!({"state":"missing","binaryPath":"opencode2","canUpgrade":true,
                                   "latestVersion":"2.5.1","updateAvailable":true}).to_string()
                        };
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(reply.as_bytes()).await;
                    }
                });
                backend.attest_server().await.unwrap();
                let offer = opencode_offer(&backend).await;
                if denied {
                    assert!(offer.is_err());
                } else {
                    assert!(offer.unwrap().can_upgrade);
                }
            });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_paired_native_host_can_recheck_its_install_offer() {
        check_host_offer(true, String::new(), None);
        for denied in [
            json!({"apiContract":1,"serverId":"fixture","capabilities":[]}),
            json!({"apiContract":1,"serverId":"other","capabilities":["opencode-admin"]}),
        ] {
            check_host_offer(true, String::new(), Some(denied));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_local_install_accepts_metadata_with_release_notes() {
        check_host_offer(false, "é".repeat(34_000), None);
    }

    #[test]
    fn parses_validation_login_start_and_logs_strictly() {
        let valid = parse_binary_validation(json!({
            "valid": true,
            "version": "2.4.0"
        }))
        .unwrap();
        assert!(valid.valid);
        assert_eq!(valid.version.as_deref(), Some("2.4.0"));
        assert!(!valid.v2_required);

        let v1 = parse_binary_validation(json!({
            "valid": false,
            "errorCode": "opencode_v2_required",
            "error": "Requires\nV2\tbinary"
        }))
        .unwrap();
        assert!(!v1.valid);
        assert!(v1.v2_required);
        assert_eq!(v1.error.as_deref(), Some("Requires V2 binary"));
        assert!(parse_binary_validation(json!({"version": "2.4.0"})).is_err());
        assert!(
            parse_binary_validation(json!({
                "valid": true,
                "errorCode": "opencode_v2_required"
            }))
            .is_err()
        );

        assert_eq!(
            parse_login_start(json!({"state": "on"})).unwrap(),
            LoginStartState::On
        );
        assert_eq!(
            parse_login_start(json!({"state": "off"})).unwrap(),
            LoginStartState::Off
        );
        assert_eq!(
            parse_login_start(json!({"state": "unavailable"})).unwrap(),
            LoginStartState::Unavailable
        );
        assert!(parse_login_start(json!({"state": "unknown"})).is_err());

        let logs = parse_opencode_logs(json!({
            "path": "/tmp/opencode.log",
            "text": "line 1\nline 2",
            "truncated": true
        }))
        .unwrap();
        assert_eq!(logs.path, "/tmp/opencode.log");
        assert_eq!(logs.text, "line 1\nline 2");
        assert!(logs.truncated);
        assert!(
            parse_opencode_logs(json!({"path": "bad\npath", "text": "", "truncated": false}))
                .is_err()
        );
    }

    #[test]
    fn login_start_mutation_rejects_contradictory_200_state() {
        assert_eq!(
            parse_login_start_mutation(json!({"state": "on"}), true),
            Ok(LoginStartState::On)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "off"}), false),
            Ok(LoginStartState::Off)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "off"}), true),
            Err(LoginStartError::Failed)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "on"}), false),
            Err(LoginStartError::Failed)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "unavailable"}), true),
            Err(LoginStartError::Failed)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "unavailable"}), false),
            Err(LoginStartError::Failed)
        );
        assert_eq!(
            parse_login_start_mutation(json!({"state": "bogus"}), true),
            Err(LoginStartError::Failed)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn set_opencode_login_start_http_rejects_mismatched_state_and_maps_422() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let responses = [
                    ("200 OK", r#"{"state":"off"}"#),
                    ("200 OK", r#"{"state":"unavailable"}"#),
                    ("200 OK", r#"{"state":"on"}"#),
                    (
                        "422 Unprocessable Entity",
                        r#"{"error":"login-start-unsupported-binary"}"#,
                    ),
                ];
                for (status, body) in responses {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).await.unwrap();
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });

            let backend = Backend::connect(&format!("http://{addr}"), "").await.unwrap();
            assert_eq!(
                set_opencode_login_start(&backend, true).await,
                Err(LoginStartError::Failed)
            );
            assert_eq!(
                set_opencode_login_start(&backend, false).await,
                Err(LoginStartError::Failed)
            );
            assert_eq!(
                set_opencode_login_start(&backend, true).await,
                Ok(LoginStartState::On)
            );
            assert_eq!(
                set_opencode_login_start(&backend, true).await,
                Err(LoginStartError::UnsupportedBinary)
            );
            server.await.unwrap();
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn install_opencode_maps_legacy_replacement_error_codes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let cases = [
                (
                    "409 Conflict",
                    r#"{"success":false,"error":"legacy_replacement_required"}"#,
                    "settings.opencode.setup.legacy_replacement_required",
                ),
                (
                    "502 Bad Gateway",
                    r#"{"success":false,"error":"legacy_removed_install_failed"}"#,
                    "settings.opencode.setup.legacy_removed_install_failed",
                ),
                (
                    "502 Bad Gateway",
                    r#"{"success":false,"error":"legacy_partially_removed"}"#,
                    "settings.opencode.setup.legacy_partially_removed",
                ),
                (
                    "409 Conflict",
                    r#"{"success":false,"error":"installation_busy"}"#,
                    "settings.opencode.setup.installation_busy",
                ),
                (
                    "409 Conflict",
                    r#"{"success":false,"error":"installation_in_use"}"#,
                    "settings.opencode.setup.installation_in_use",
                ),
                (
                    "502 Bad Gateway",
                    r#"{"success":false,"error":"upgrade_failed"}"#,
                    "settings.opencode.setup.actionFailed",
                ),
            ];
            let server = tokio::spawn(async move {
                for (status, body, _) in cases {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).await.unwrap();
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });

            let backend = Backend::connect(&format!("http://{addr}"), "").await.unwrap();
            for (_, _, expected_key) in cases {
                assert_eq!(install_opencode(&backend, None).await, Err(expected_key));
            }
            server.await.unwrap();
        });
    }
}
