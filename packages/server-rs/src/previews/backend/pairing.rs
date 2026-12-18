use std::time::Duration;

use axum::{http::StatusCode as Status, response::Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    EXPECTED_SERVER,
    credentials::{Destination, Secret, Ssh, destination, saved_origin},
    endpoints::{endpoint_error, ssh_failure},
    upstream::{settle_reused_connection, transport_failure, url_host},
};
use crate::Shared;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct StagedProfile {
    pub(super) base_url: String,
    pub(super) ssh: Option<Ssh>,
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) auto_name: bool,
}

/// A failed `server-pair` exchange: only the registry's refusal of the code (401) reads as an
/// invalid or expired link; other upstream failures (proxy, Host, outage) report the server.
fn pairing_failure(status: Status, code: Option<&str>) -> &'static str {
    match (status, code) {
        (Status::UNAUTHORIZED, _) => "pairing_expired",
        (Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED | Status::SERVICE_UNAVAILABLE, _) => "pairing_unavailable",
        (Status::TOO_MANY_REQUESTS, _) => "pairing_rate_limited",
        (Status::CONFLICT, Some("approval_full")) => "approval_full",
        (Status::CONFLICT, Some("invitation_full")) => "invitation_full",
        _ => "invalid_server",
    }
}

fn log_pairing_failure(origin: &reqwest::Url, status: Status, code: &str) {
    crate::host::log_file::info(
        "remote-servers",
        &format!("Server pairing failed: host={} status={} code={code}", url_host(origin), status.as_u16()),
    );
}

fn local_pairing_host_name() -> String {
    let Some(raw) = crate::shared::os_name::hostname() else {
        return "CodeNomad".to_owned();
    };
    let mut out = String::new();
    let mut units = 0usize;
    for ch in raw.chars() {
        let len = ch.len_utf16();
        if units + len > 60 {
            break;
        }
        out.push(ch);
        units += len;
    }
    let out = out.trim().to_owned();
    if out.is_empty() { "CodeNomad".to_owned() } else { out }
}

pub(super) async fn redeem_pairing(
    client: &reqwest::Client,
    origin: &reqwest::Url,
    code: &str,
    expected: Option<&str>,
) -> Result<Secret, Response> {
    let invalid = || endpoint_error(Status::BAD_GATEWAY, "invalid_server");
    let host_name = local_pairing_host_name();
    let request = client
        .post(origin.join("/api/remote-control/server-pair").map_err(|_| invalid())?)
        .header("x-codenomad-server-pairing", "1")
        .json(&json!({"code":code,"hostName":host_name}))
        .timeout(Duration::from_secs(8));
    let request = if let Some(server) = expected { request.header(EXPECTED_SERVER, server) } else { request };
    let response = request.send().await.map_err(|error| ssh_failure(transport_failure(error)))?;
    let status = response.status();
    if !status.is_success() {
        let body =
            if status == Status::CONFLICT { crate::opencode::read_json(response, 4096).await.ok() } else { None };
        let mapped = pairing_failure(status, body.as_ref().and_then(|body| body["code"].as_str()));
        log_pairing_failure(origin, status, mapped);
        return Err(endpoint_error(Status::CONFLICT, mapped));
    }
    let receipt = match crate::opencode::read_json(response, 16 * 1024).await {
        Ok(receipt) => receipt,
        Err(_) => {
            log_pairing_failure(origin, status, "invalid_server");
            return Err(invalid());
        }
    };
    settle_reused_connection().await;
    let Some(cookie) = receipt["credential"].as_str().filter(|s| super::sound_proof(s)) else {
        log_pairing_failure(origin, status, "invalid_server");
        return Err(invalid());
    };
    Ok(Secret::Device { cookie: format!("{}={cookie}", crate::auth_types::DEVICE_COOKIE) })
}

pub(super) fn profile_matches(app: &crate::App, id: &str, original: Option<&Destination>) -> bool {
    match original {
        Some(dest) => saved_origin(app, id).as_ref() == Some(dest),
        None => listed_profile(app, id) == Some(false),
    }
}

pub(super) fn listed_profile(app: &crate::App, id: &str) -> Option<bool> {
    let ui = app.settings.private_state_owner("ui").ok()?;
    Some(match ui.get("remoteServers") {
        Some(profiles) => profiles.as_array()?.iter().any(|row| row["id"] == id),
        None => false,
    })
}

pub(super) fn commit_pairing_profile(
    app: &Shared,
    id: &str,
    original: Option<&Destination>,
    candidate: &Destination,
    staged: Option<&StagedProfile>,
    remote_hostname: Option<&str>,
    current: impl Fn() -> bool,
) -> bool {
    use crate::settings::{Failure, Kind, publish_with_order};
    let Ok(ui) = app.settings.private_state_owner("ui") else { return false };
    if destination(&ui, id).as_ref() != original {
        return false;
    }
    let before = ui.get("remoteServers").cloned().unwrap_or(Value::Null);
    let mut after = if before.is_null() { json!([]) } else { before.clone() };
    let Some(rows) = after.as_array_mut() else { return false };
    let row = if let Some(index) = rows.iter().position(|row| row["id"] == id) {
        if original.is_none() {
            return false;
        }
        &mut rows[index]
    } else {
        if original.is_some() {
            return false;
        }
        rows.push(json!({"id":id,"createdAt":crate::now()}));
        rows.last_mut().unwrap()
    };
    if let Some(staged) = staged {
        let resolved_name = if original.is_none() && staged.auto_name {
            remote_hostname.or(staged.name.as_deref())
        } else {
            staged.name.as_deref()
        };
        if let Some(name) = resolved_name {
            row["name"] = json!(name);
        }
        row["baseUrl"] = json!(candidate.origin.origin().ascii_serialization());
        row["skipTlsVerify"] = json!(false);
        if let Some(ssh) = &candidate.ssh {
            row["ssh"] = json!({"host":ssh});
        } else if let Some(row) = row.as_object_mut() {
            row.remove("ssh");
        }
        row["updatedAt"] = json!(crate::now());
        row["lastConnectedAt"] = json!(crate::now());
    }
    if let Some(pin) = &candidate.tls_pin {
        row["tlsPin"] = json!(pin);
    } else if let Some(row) = row.as_object_mut() {
        row.remove("tlsPin");
    }
    app.settings
        .patch_checked_committed(
            Kind::State,
            "ui",
            &json!({"remoteServers":after}),
            &[],
            |doc, _| {
                let current_servers = doc.get("ui").and_then(|ui| ui.get("remoteServers")).unwrap_or(&Value::Null);
                if current() && current_servers == &before { Ok(()) } else { Err(Failure::ServerProfilesConflict) }
            },
            |saved, order| publish_with_order(app, Kind::State, "ui", saved.clone(), order),
        )
        .is_ok()
}

#[cfg(test)]
#[test]
fn pairing_failures_keep_invalid_link_for_a_refused_code_only() {
    assert_eq!(pairing_failure(Status::UNAUTHORIZED, None), "pairing_expired");
    assert_eq!(pairing_failure(Status::SERVICE_UNAVAILABLE, None), "pairing_unavailable");
    assert_eq!(pairing_failure(Status::TOO_MANY_REQUESTS, None), "pairing_rate_limited");
    for code in ["approval_full", "invitation_full"] {
        assert_eq!(pairing_failure(Status::CONFLICT, Some(code)), code);
    }
    for status in
        [Status::FORBIDDEN, Status::MISDIRECTED_REQUEST, Status::BAD_GATEWAY, Status::BAD_REQUEST, Status::CONFLICT]
    {
        assert_eq!(pairing_failure(status, None), "invalid_server", "{status}");
    }
}

#[cfg(test)]
mod redeem_logging_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn mock_pair_server(status: &'static str, body: &'static str) -> reqwest::Url {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        reqwest::Url::parse(&format!(
            "http://user:pw-secret@127.0.0.1:{}/ignored?token=q-secret#frag-secret",
            addr.port()
        ))
        .unwrap()
    }

    #[tokio::test]
    async fn redeem_pairing_logs_status_and_decode_failures_without_secrets() {
        let _capture = crate::host::log_file::start_test_capture();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let pair_secret = "pairing-secret-code-1234567890ab";

        for (http_status, body, expected_status, expected_code) in [
            ("401 Unauthorized", r#"{"error":"expired"}"#, 401u16, "pairing_expired"),
            ("409 Conflict", r#"{"code":"approval_full"}"#, 409u16, "approval_full"),
            ("503 Service Unavailable", r#"{"error":"offline"}"#, 503u16, "pairing_unavailable"),
            ("200 OK", "not-valid-json-cred-secret", 200u16, "invalid_server"),
            ("200 OK", r#"{"credential":"short"}"#, 200u16, "invalid_server"),
        ] {
            let origin = mock_pair_server(http_status, body).await;
            let host = url_host(&origin);
            let err = redeem_pairing(&client, &origin, pair_secret, None).await.err().expect("expected error");
            let err_bytes = axum::body::to_bytes(err.into_body(), 4096).await.unwrap();
            let err_json: Value = serde_json::from_slice(&err_bytes).unwrap();
            assert_eq!(err_json["error"].as_str(), Some(expected_code));

            let logs = crate::host::log_file::take_test_capture();
            assert_eq!(logs.len(), 1, "expected one log for {http_status}: {logs:?}");
            let (level, component, message) = &logs[0];
            assert_eq!(*level, crate::host::log_file::Level::Info);
            assert_eq!(component, "remote-servers");
            assert!(message.contains(&format!("host={host}")), "missing host in {message}");
            assert!(message.contains(&format!("status={expected_status}")), "missing status in {message}");
            assert!(message.contains(&format!("code={expected_code}")), "missing code in {message}");
            for forbidden in [pair_secret, "pw-secret", "q-secret", "frag-secret", "cred-secret", "short"] {
                assert!(!message.contains(forbidden), "log leaked {forbidden:?}: {message}");
            }
        }
    }
}
