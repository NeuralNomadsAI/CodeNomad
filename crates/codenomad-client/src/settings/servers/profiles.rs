use super::{RemoteServerProfile, ServerError, id_ok, with_local_origin};
use crate::{
    backend::{Backend, read_json},
    pairing::TlsPin,
    settings::Owner,
};
use serde_json::{Value, json};

pub fn parse_profiles(state: &Value) -> Vec<RemoteServerProfile> {
    state
        .get("remoteServers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let profile: RemoteServerProfile = serde_json::from_value(item.clone()).ok()?;
            (!profile.id.trim().is_empty() && !profile.base_url.trim().is_empty())
                .then_some(profile)
        })
        .collect()
}

pub fn new_server_id() -> Option<String> {
    let raw = crate::http::client_id().ok()?;
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    (!clean.is_empty()).then(|| format!("srv-{clean}"))
}

pub async fn probe_with_pin(
    backend: &Backend,
    base_url: &str,
    skip_tls_verify: bool,
    tls_pin: Option<&TlsPin>,
) -> std::result::Result<String, ServerError> {
    let url = format!("{}api/remote-servers/probe", backend.base);
    let mut body = json!({ "baseUrl": base_url, "skipTlsVerify": skip_tls_verify });
    if let Some(pin) = tls_pin {
        body["tlsPin"] = json!(pin);
    }
    let response = with_local_origin(backend.client.post(url), backend)
        .json(&body)
        .send()
        .await
        .map_err(|_| ServerError::Unreachable)?;
    let status = response.status();
    let body = read_json(response).await.ok();
    if !status.is_success() {
        let code = body
            .as_ref()
            .and_then(|v| v["errorCode"].as_str().or_else(|| v["error"].as_str()));
        return Err(ServerError::from_code(code));
    }
    let Some(body) = body else {
        return Err(ServerError::Unreachable);
    };
    if body["ok"].as_bool() != Some(true) {
        return Err(ServerError::from_code(
            body["errorCode"]
                .as_str()
                .or_else(|| body["error"].as_str()),
        ));
    }
    Ok(body["normalizedUrl"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(base_url)
        .to_owned())
}

/// Add a new profile without replacing an existing identity.
pub fn append_profile(
    profiles: &mut Vec<RemoteServerProfile>,
    profile: RemoteServerProfile,
) -> std::result::Result<(), ServerError> {
    if profiles.iter().any(|saved| saved.id == profile.id) {
        return Err(ServerError::Conflict);
    }
    profiles.push(profile);
    Ok(())
}

/// Read the latest `Owner::State` document, apply `mutate` to `remoteServers`, and persist it.
/// A revision returned by the host makes the write conditional on that exact list.
pub async fn mutate_profiles<F>(
    backend: &Backend,
    mutate: F,
) -> std::result::Result<Value, ServerError>
where
    F: FnOnce(&mut Vec<RemoteServerProfile>) -> std::result::Result<(), ServerError>,
{
    const REVISION: &str = "x-codenomad-server-profiles-revision";
    let owner = Owner::State;
    let response = owner
        .read_response(backend)
        .await
        .map_err(|_| ServerError::Save)?;
    let revision = response.headers().get(REVISION).cloned();
    let current = owner
        .validate(read_json(response).await.map_err(|_| ServerError::Save)?)
        .map_err(|_| ServerError::Save)?;
    let mut profiles = parse_profiles(&current);
    mutate(&mut profiles)?;
    let mut request = backend
        .client
        .patch(owner.url(backend))
        .json(&json!({ "remoteServers": profiles }));
    if let Some(revision) = revision {
        request = request.header(REVISION, revision);
    }
    let response = request.send().await.map_err(|_| ServerError::Save)?;
    if response.status() == reqwest::StatusCode::CONFLICT {
        return Err(ServerError::Conflict);
    }
    let response = response.error_for_status().map_err(|_| ServerError::Save)?;
    owner
        .validate(read_json(response).await.map_err(|_| ServerError::Save)?)
        .map_err(|_| ServerError::Save)
}

pub async fn forget(backend: &Backend, id: &str) -> std::result::Result<(), ServerError> {
    if !id_ok(id) {
        return Err(ServerError::Invalid);
    }
    let url = format!("{}api/remote-servers/{id}/forget", backend.base);
    let response = with_local_origin(backend.client.post(url), backend)
        .json(&json!({}))
        .send()
        .await
        .map_err(|_| ServerError::Unreachable)?;
    if response.status().is_success() {
        return Ok(());
    }
    let status = response.status();
    let body = read_json(response).await.ok();
    let code = body
        .as_ref()
        .and_then(|v| v["error"].as_str().or_else(|| v["errorCode"].as_str()));
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(ServerError::from_code(code.or(Some("auth"))));
    }
    Err(ServerError::from_code(code.or(Some("save"))))
}

pub async fn list_ssh_hosts(backend: &Backend) -> Vec<String> {
    let url = format!("{}api/remote-servers/ssh-hosts", backend.base);
    let Ok(response) = with_local_origin(backend.client.get(url), backend)
        .send()
        .await
    else {
        return Vec::new();
    };
    if !response.status().is_success() {
        return Vec::new();
    }
    let Ok(value) = read_json(response).await else {
        return Vec::new();
    };
    value["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}
