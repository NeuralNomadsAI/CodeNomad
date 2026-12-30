use super::{RemoteAdmissionError, RemoteServerProfile, ServerError, id_ok, with_local_origin};
use crate::{
    backend::{Backend, read_json_limited},
    pairing,
};
use serde_json::{Value, json};

fn valid_relay_proof(headers: &reqwest::header::HeaderMap) -> Option<reqwest::header::HeaderValue> {
    let mut values = headers.get_all("x-codenomad-backend-authority").iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let bytes = value.as_bytes();
    (bytes.len() == 43
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then(|| value.clone())
}

/// Admit a saved remote backend through the local host's `/api/backends/{id}/api/meta` bootstrap
/// route without probing unless explicitly requested. Validates contract version 1, server
/// identity and relay authority proof before constructing a relayed `Backend`.
pub async fn admit_profile(
    host: &Backend,
    profile: &RemoteServerProfile,
) -> std::result::Result<Backend, RemoteAdmissionError> {
    if !id_ok(&profile.id) {
        return Err(RemoteAdmissionError::Refused);
    }
    let mut request = with_local_origin(
        host.client
            .get(format!("{}api/backends/{}/api/meta", host.base, profile.id)),
        host,
    )
    .header("x-codenomad-backend-authority", "bootstrap")
    .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    {
        request = request.timeout(std::time::Duration::from_secs(46));
    }
    #[cfg(target_arch = "wasm32")]
    {
        request = request.fetch_cache_no_store();
    }
    let response = request
        .send()
        .await
        .map_err(|_| RemoteAdmissionError::Unreachable)?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::UPGRADE_REQUIRED {
        return Err(RemoteAdmissionError::Refused);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(RemoteAdmissionError::Unauthorized);
    }
    if !status.is_success() {
        if status == reqwest::StatusCode::BAD_GATEWAY
            && profile_failure(response).await == ServerError::PinMismatch
        {
            return Err(RemoteAdmissionError::PinMismatch);
        }
        return Err(RemoteAdmissionError::Unreachable);
    }
    let proof = valid_relay_proof(response.headers()).ok_or(RemoteAdmissionError::Refused)?;
    let meta = crate::backend::read_json_limited(response, 65536)
        .await
        .map_err(|_| RemoteAdmissionError::Refused)?;
    let server_id = meta["serverId"]
        .as_str()
        .filter(|id| {
            meta["apiContract"].as_u64() == Some(1)
                && !id.trim().is_empty()
                && crate::within_utf16_units(id, 512)
                && !id.chars().any(char::is_control)
        })
        .map(str::to_owned)
        .ok_or(RemoteAdmissionError::Refused)?;
    let capabilities: Vec<String> = meta["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let base = format!("{}api/backends/{}/", host.base, profile.id);
    let client = host
        .client
        .for_relay(base.clone(), proof, profile.tls_pin.clone());
    client.require_attestation();
    let (generation, seq, drop_epoch) = client.begin_meta_probe();
    if !client.observe_server_meta_at(
        &server_id,
        capabilities,
        meta["system"]["platform"].as_str(),
        generation,
        seq,
        true,
    ) {
        return Err(RemoteAdmissionError::Refused);
    }
    client.mark_drop_epoch_attested(drop_epoch);
    Ok(Backend {
        client,
        base,
        workspace: String::new(),
        session: String::new(),
        session_directory: None,
        client_id: crate::http::client_id().map_err(|_| RemoteAdmissionError::Unreachable)?,
        fresh_mode: false,
    })
}

pub async fn open_profile(
    host: &Backend,
    profile: &RemoteServerProfile,
    login: Option<(&str, &str)>,
    pairing: Option<&str>,
    expected_server: Option<&str>,
) -> std::result::Result<Backend, ServerError> {
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(46);
    if !id_ok(&profile.id) {
        return Err(ServerError::Invalid);
    }
    let mut body = json!({ "expected": expected_destination(profile) });
    if let Some((username, password)) = login {
        body["username"] = json!(username);
        body["password"] = json!(password);
    }
    if let Some(pairing) = pairing {
        body["pairingLink"] = json!(pairing);
    }
    if let Some(server) = expected_server {
        body["expectedServerId"] = json!(server);
    }
    let response = with_local_origin(
        host.client.post(format!(
            "{}api/remote-servers/{}/connect",
            host.base, profile.id
        )),
        host,
    )
    .timeout(TIMEOUT)
    .json(&body)
    .send()
    .await
    .map_err(|_| ServerError::Unreachable)?;
    if !response.status().is_success() {
        return Err(profile_failure(response).await);
    }
    let base = format!("{}api/backends/{}/", host.base, profile.id);
    let proof = response
        .headers()
        .get("x-codenomad-backend-authority")
        .filter(|value| {
            value.as_bytes().len() == 43
                && value
                    .as_bytes()
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .cloned()
        .ok_or(ServerError::Unreachable)?;
    let tls_pin = match pairing {
        Some(entry) => pairing::parse_pairing_link(entry).and_then(|link| link.tls_pin),
        None => profile.tls_pin.clone(),
    };
    Ok(Backend {
        client: host.client.for_relay(base.clone(), proof, tls_pin),
        base,
        workspace: String::new(),
        session: String::new(),
        session_directory: None,
        client_id: crate::http::client_id().map_err(|_| ServerError::Unreachable)?,
        fresh_mode: false,
    })
}

fn expected_destination(profile: &RemoteServerProfile) -> Value {
    let mut expected = json!({
        "baseUrl": profile.base_url,
        "skipTlsVerify": profile.skip_tls_verify,
        "ssh": profile.ssh,
    });
    if let Some(pin) = &profile.tls_pin {
        expected["tlsPin"] = json!(pin);
    }
    expected
}

/// Save or retarget through a pairing exchange. The link supplies the candidate TLS policy.
pub async fn save_paired_profile(
    host: &Backend,
    original: Option<&RemoteServerProfile>,
    draft: &RemoteServerProfile,
    link: &str,
) -> std::result::Result<(), ServerError> {
    save_paired_profile_inner(host, original, draft, link, false).await
}

/// Save a new paired profile whose initial display name was derived from the URL, allowing the
/// local host to prefer the remote server's reported OS hostname from `/api/meta`.
pub async fn save_paired_profile_auto_named(
    host: &Backend,
    original: Option<&RemoteServerProfile>,
    draft: &RemoteServerProfile,
    link: &str,
) -> std::result::Result<(), ServerError> {
    save_paired_profile_inner(host, original, draft, link, true).await
}

async fn save_paired_profile_inner(
    host: &Backend,
    original: Option<&RemoteServerProfile>,
    draft: &RemoteServerProfile,
    link: &str,
    auto_name: bool,
) -> std::result::Result<(), ServerError> {
    if !id_ok(&draft.id) || original.is_some_and(|profile| profile.id != draft.id) {
        return Err(ServerError::Invalid);
    }
    let name = original
        .is_none_or(|profile| profile.name != draft.name)
        .then_some(draft.name.as_str());
    let mut staged = json!({"name": name, "baseUrl": draft.base_url, "ssh": draft.ssh});
    if auto_name {
        staged["autoName"] = json!(true);
    }
    let body = json!({
        "expected": original.map(expected_destination),
        "pairingLink": link,
        "stagedProfile": staged,
    });
    let response = with_local_origin(
        host.client.post(format!(
            "{}api/remote-servers/{}/connect",
            host.base, draft.id
        )),
        host,
    )
    .timeout(std::time::Duration::from_secs(46))
    .json(&body)
    .send()
    .await
    .map_err(|_| ServerError::Unreachable)?;
    if !response.status().is_success() {
        return Err(profile_failure(response).await);
    }
    Ok(())
}

async fn profile_failure(response: reqwest::Response) -> ServerError {
    let code = crate::backend::read_json_limited(response, 4096).await.ok();
    ServerError::from_code(code.as_ref().and_then(|body| body["error"].as_str()))
}

/// Classify a post-admission HTTP status and optional JSON error body from a host-relayed
/// remote request.
///
/// Real host relays (`backend-relay.ts` / `browse-manager.ts` / `server-rs`) return HTTP `502`
/// with a relay error code (`"unreachable"`, `"tls_error"`, `"ssh_unavailable"`, `"ssh_host_key"`,
/// `"ssh_auth"`) when a relay proof is revoked or the remote host cannot be reached, whereas
/// OpenCode endpoints (`opencode-update.ts`) also emit HTTP `502` with OpenCode-specific error
/// codes such as `"service_activation_failed"` or `"upgrade_failed"` while the remote backend
/// itself remains healthy.
pub fn relay_response_failure(
    status: reqwest::StatusCode,
    body: Option<&Value>,
    treat_any_502_as_unreachable: bool,
) -> Option<RemoteAdmissionError> {
    match status {
        reqwest::StatusCode::UNAUTHORIZED => Some(RemoteAdmissionError::Unauthorized),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::UPGRADE_REQUIRED => {
            Some(RemoteAdmissionError::Refused)
        }
        reqwest::StatusCode::FORBIDDEN => Some(RemoteAdmissionError::Unreachable),
        reqwest::StatusCode::BAD_GATEWAY => {
            if body.is_some_and(|body| body["error"] == "tls_pin_mismatch") {
                return Some(RemoteAdmissionError::PinMismatch);
            }
            let is_relay_error = body
                .and_then(|value| value.get("error"))
                .and_then(Value::as_str)
                .is_some_and(|code| {
                    matches!(
                        code,
                        "unreachable"
                            | "tls_error"
                            | "ssh_unavailable"
                            | "ssh_host_key"
                            | "ssh_auth"
                    )
                });
            (is_relay_error || treat_any_502_as_unreachable)
                .then_some(RemoteAdmissionError::Unreachable)
        }
        _ => None,
    }
}

/// Classify a post-admission HTTP status without a parsed JSON body.
pub fn relay_status_failure(status: reqwest::StatusCode) -> Option<RemoteAdmissionError> {
    relay_response_failure(status, None, false)
}

/// Validate an HTTP response, classifying non-2xx relayed responses (including `502` relay
/// proof/transport error bodies) as `RemoteAdmissionError` before falling back to
/// `Response::error_for_status`.
pub async fn check_relayed_response(
    backend: &Backend,
    response: reqwest::Response,
    treat_any_502_as_unreachable: bool,
) -> crate::history::Result<reqwest::Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if backend.client.relayed() {
        if status == reqwest::StatusCode::BAD_GATEWAY {
            let body = read_json_limited(response, 4096).await.ok();
            if let Some(err) =
                relay_response_failure(status, body.as_ref(), treat_any_502_as_unreachable)
            {
                return Err(Box::new(err));
            }
            return Err(format!("HTTP {status}").into());
        }
        if let Some(err) = relay_response_failure(status, None, treat_any_502_as_unreachable) {
            return Err(Box::new(err));
        }
    }
    Ok(response.error_for_status()?)
}

/// Extract a post-admission relay failure from a client error returned by a relayed backend.
pub fn relay_error(error: &crate::history::Error) -> Option<RemoteAdmissionError> {
    if let Some(admission) = error.downcast_ref::<RemoteAdmissionError>() {
        return Some(*admission);
    }
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .and_then(relay_status_failure)
}
