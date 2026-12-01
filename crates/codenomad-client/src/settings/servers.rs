//! Saved remote CodeNomad server profiles (`Owner::State.remoteServers`) and relay operations.
use crate::{
    backend::{Backend, read_json},
    settings::{Owner, PatchOutcome},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfig {
    pub host: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServerProfile {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub skip_tls_verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshConfig>,
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeNomadLink {
    Pairing { base_url: String, entry_url: String },
    Address { base_url: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerError {
    Required,
    Credentials,
    Invalid,
    SecretEntryForbidden,
    TlsError,
    Auth,
    PairingExpired,
    PairingRateLimited,
    PairingUnavailable,
    InUse,
    Save,
    Unreachable,
    SshUnavailable,
    SshHostKey,
    SshAuth,
    Identity,
}

impl ServerError {
    pub fn error_key(self) -> &'static str {
        match self {
            Self::Required => "settings.servers.dialog.errorRequired",
            Self::Credentials => "folderSelection.browseMenu.errorCredentials",
            Self::Invalid => "folderSelection.browseMenu.errorInvalid",
            Self::SecretEntryForbidden => "remoteBrowse.secretEntryForbidden",
            Self::TlsError => "remoteBrowse.tlsError",
            Self::Auth => "authRecovery.credentials",
            Self::PairingExpired => "remoteBrowse.pairingExpired",
            Self::PairingRateLimited => "remoteBrowse.pairingRateLimited",
            Self::PairingUnavailable => "remoteBrowse.pairingUnavailable",
            Self::InUse => "remoteRestore.inUse",
            Self::Save => "settings.preferenceSaveFailed",
            Self::Unreachable => "remoteBrowse.unreachable",
            Self::SshUnavailable => "rune.servers.sshUnavailable",
            Self::SshHostKey => "rune.servers.sshHostKey",
            Self::SshAuth => "rune.servers.sshAuth",
            Self::Identity => "rune.servers.identityChanged",
        }
    }

    fn from_code(code: Option<&str>) -> Self {
        match code {
            Some("save") => Self::Save,
            Some("secret_entry_forbidden") => Self::SecretEntryForbidden,
            Some("required") => Self::Required,
            Some("credentials") => Self::Credentials,
            Some("invalid") => Self::Invalid,
            Some("tls_error") => Self::TlsError,
            Some("auth" | "needs_credentials") => Self::Auth,
            Some("pairing_expired") => Self::PairingExpired,
            Some("pairing_rate_limited") => Self::PairingRateLimited,
            Some("pairing_unavailable") => Self::PairingUnavailable,
            Some("in_use") => Self::InUse,
            Some("invalid_server") => Self::Unreachable,
            Some("ssh_unavailable") => Self::SshUnavailable,
            Some("ssh_host_key") => Self::SshHostKey,
            Some("ssh_auth") => Self::SshAuth,
            Some("unknown_server") => Self::Identity,
            _ => Self::Unreachable,
        }
    }
}

pub fn same_destination(a: &RemoteServerProfile, b: &RemoteServerProfile) -> bool {
    a.id == b.id
        && a.base_url == b.base_url
        && a.skip_tls_verify == b.skip_tls_verify
        && a.ssh == b.ssh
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
    let expected = json!({
        "baseUrl": profile.base_url,
        "skipTlsVerify": profile.skip_tls_verify,
        "ssh": profile.ssh,
    });
    let mut body = json!({ "expected": expected });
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
    Ok(Backend {
        client: host.client.for_relay(base.clone(), proof),
        base,
        workspace: String::new(),
        session: String::new(),
        session_directory: None,
        client_id: crate::http::client_id().map_err(|_| ServerError::Unreachable)?,
        fresh_mode: false,
    })
}

async fn profile_failure(response: reqwest::Response) -> ServerError {
    let code = crate::backend::read_json_limited(response, 4096).await.ok();
    ServerError::from_code(code.as_ref().and_then(|body| body["error"].as_str()))
}

pub fn carries_credentials(value: &str) -> bool {
    let trimmed = value.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    let valid_scheme = scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn pairing_code(url: &Url) -> Option<String> {
    if let Some(frag) = url.fragment() {
        for pair in frag.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "code"
                && !v.is_empty()
            {
                return Some(v.to_owned());
            }
        }
        if !frag.is_empty() && !frag.contains('=') && !frag.contains('&') {
            return Some(frag.to_owned());
        }
    }
    url.query_pairs()
        .find_map(|(k, v)| (k == "code" && !v.is_empty()).then(|| v.into_owned()))
}

pub fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(not(target_arch = "wasm32"))]
fn loopback_origin(base: &str) -> Option<String> {
    let url = Url::parse(base).ok()?;
    let host = url.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(|c| c == '[' || c == ']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    is_loopback.then(|| url.origin().ascii_serialization())
}

fn with_local_origin(
    builder: reqwest::RequestBuilder,
    backend: &Backend,
) -> reqwest::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(origin) = loopback_origin(&backend.base) {
        return builder.header(reqwest::header::ORIGIN, origin);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = backend;
    builder
}

pub fn classify_link(input: &str) -> Option<CodeNomadLink> {
    let text = input.trim();
    if carries_credentials(text) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    let base_url = url.origin().ascii_serialization();
    if url.path() == "/remote-pair"
        && let Some(code) = pairing_code(&url)
    {
        let entry_url = format!("{base_url}/remote-pair#{code}");
        return Some(CodeNomadLink::Pairing {
            base_url,
            entry_url,
        });
    }
    if url.fragment().is_some() || url.path() == "/remote-pair" {
        return None;
    }
    Some(CodeNomadLink::Address { base_url })
}

pub fn valid_ssh_host(host: &str) -> bool {
    let bytes = host.as_bytes();
    if bytes.is_empty() || bytes.len() > 255 {
        return false;
    }
    let first_ok = |b: u8| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'.' | b'@' | b':' | b'/' | b'[' | b']' | b'%' | b'+'
            )
    };
    let rest_ok = |b: u8| first_ok(b) || b == b'-';
    first_ok(bytes[0]) && bytes[1..].iter().copied().all(rest_ok)
}

pub fn link_default_name(base_url: &str) -> String {
    let Ok(url) = Url::parse(base_url) else {
        return base_url.to_owned();
    };
    let Some(host) = url.host_str() else {
        return base_url.to_owned();
    };
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn hostname_of(base_url: &str) -> Option<String> {
    Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

pub fn display_name(profile: &RemoteServerProfile, all: &[RemoteServerProfile]) -> String {
    let name = profile.name.trim();
    if let Ok(url) = Url::parse(&profile.base_url)
        && let Some(host) = url.host_str()
    {
        let host_port = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let origin = url.origin().ascii_serialization();
        let trimmed = name.trim_end_matches('/');
        let raw_match = name.is_empty()
            || trimmed == host_port
            || trimmed == origin
            || trimmed == url.as_str().trim_end_matches('/')
            || trimmed == profile.base_url.trim().trim_end_matches('/');
        if raw_match {
            let shared = all.iter().any(|other| {
                other.id != profile.id
                    && other.base_url != profile.base_url
                    && hostname_of(&other.base_url).as_deref() == Some(host)
            });
            return if shared { host_port } else { host.to_owned() };
        }
    }
    if !name.is_empty() {
        name.to_owned()
    } else {
        profile.base_url.clone()
    }
}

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

pub async fn probe(
    backend: &Backend,
    base_url: &str,
    skip_tls_verify: bool,
) -> std::result::Result<String, ServerError> {
    let url = format!("{}api/remote-servers/probe", backend.base);
    let response = with_local_origin(backend.client.post(url), backend)
        .json(&json!({ "baseUrl": base_url, "skipTlsVerify": skip_tls_verify }))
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

pub async fn save_profiles(
    backend: &Backend,
    profiles: &[RemoteServerProfile],
) -> std::result::Result<Value, ServerError> {
    let patch = json!({ "remoteServers": profiles });
    match Owner::State.patch(backend, &patch, false).await {
        PatchOutcome::Applied(value) => Ok(value),
        PatchOutcome::Rejected | PatchOutcome::Uncertain => Err(ServerError::Save),
    }
}

/// Read the latest `Owner::State` document, apply `mutate` to `remoteServers`, and persist it.
/// Reading immediately before patching preserves concurrent edits made from other windows.
pub async fn mutate_profiles<F>(
    backend: &Backend,
    mutate: F,
) -> std::result::Result<Value, ServerError>
where
    F: FnOnce(&mut Vec<RemoteServerProfile>) -> std::result::Result<(), ServerError>,
{
    let current = Owner::State
        .read(backend)
        .await
        .map_err(|_| ServerError::Save)?;
    let mut profiles = parse_profiles(&current);
    mutate(&mut profiles)?;
    save_profiles(backend, &profiles).await
}

pub async fn connect(
    backend: &Backend,
    id: &str,
    pairing_link: Option<&str>,
) -> std::result::Result<(), ServerError> {
    if !id_ok(id) {
        return Err(ServerError::Invalid);
    }
    let url = format!("{}api/remote-servers/{id}/connect", backend.base);
    let payload = match pairing_link {
        Some(link) => json!({ "pairingLink": link }),
        None => json!({}),
    };
    let response = with_local_origin(backend.client.post(url), backend)
        .json(&payload)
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
    if status == reqwest::StatusCode::UNAUTHORIZED && code.is_none() {
        return Err(ServerError::Auth);
    }
    Err(ServerError::from_code(code))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_classification_and_credentials_match_solid() {
        assert!(carries_credentials("https://user:pass@example.com"));
        assert!(!carries_credentials("https://example.com/@path"));
        assert_eq!(
            classify_link("https://remote.example.com:9899/"),
            Some(CodeNomadLink::Address {
                base_url: "https://remote.example.com:9899".into()
            })
        );
        assert_eq!(
            classify_link("https://remote.example.com/remote-pair#code=abc123"),
            Some(CodeNomadLink::Pairing {
                base_url: "https://remote.example.com".into(),
                entry_url: "https://remote.example.com/remote-pair#abc123".into(),
            })
        );
        assert_eq!(
            classify_link("https://remote.example.com/remote-pair?code=xyz789"),
            Some(CodeNomadLink::Pairing {
                base_url: "https://remote.example.com".into(),
                entry_url: "https://remote.example.com/remote-pair#xyz789".into(),
            })
        );
        assert_eq!(
            classify_link("https://remote.example.com/remote-pair"),
            None
        );
        assert_eq!(classify_link("https://remote.example.com/#frag"), None);
        assert_eq!(classify_link("https://user@remote.example.com"), None);
        assert_eq!(classify_link("ftp://remote.example.com"), None);
        assert!(id_ok("srv-abc_123"));
        assert!(!id_ok("../evil"));
        assert!(!id_ok("a?b=c"));
    }

    #[test]
    fn ssh_host_validation_and_display_name_disambiguation() {
        assert!(valid_ssh_host("dev.example.com"));
        assert!(valid_ssh_host("user@10.0.0.1"));
        assert!(!valid_ssh_host(""));
        assert!(!valid_ssh_host("-bad-flag"));
        assert!(!valid_ssh_host("host with spaces"));

        let a = RemoteServerProfile {
            id: "a".into(),
            name: "mybox.local:9899".into(),
            base_url: "https://mybox.local:9899".into(),
            skip_tls_verify: false,
            ssh: None,
            extra: Default::default(),
        };
        let b = RemoteServerProfile {
            id: "b".into(),
            name: "".into(),
            base_url: "https://mybox.local:9900".into(),
            skip_tls_verify: false,
            ssh: None,
            extra: Default::default(),
        };
        assert_eq!(display_name(&a, std::slice::from_ref(&a)), "mybox.local");
        assert_eq!(display_name(&a, &[a.clone(), b]), "mybox.local:9899");
    }

    #[test]
    fn parse_profiles_filters_malformed_entries_and_preserves_timestamps() {
        let state = json!({
            "remoteServers": [
                {
                    "id": "srv-1",
                    "name": "Studio",
                    "baseUrl": "https://studio.local:9899",
                    "skipTlsVerify": true,
                    "createdAt": "2026-11-29T01:00:00.000Z",
                    "updatedAt": "2026-11-29T02:00:00.000Z",
                    "lastConnectedAt": "2026-11-29T03:00:00.000Z"
                },
                { "id": "", "name": "Bad", "baseUrl": "https://bad.local" },
                { "id": "srv-2", "name": "SSH", "baseUrl": "http://127.0.0.1:9899", "ssh": { "host": "studio" } }
            ]
        });
        let profiles = parse_profiles(&state);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].id, "srv-1");
        assert!(profiles[0].skip_tls_verify);
        assert_eq!(
            profiles[0].extra.get("createdAt"),
            Some(&json!("2026-11-29T01:00:00.000Z"))
        );
        assert_eq!(
            profiles[0].extra.get("lastConnectedAt"),
            Some(&json!("2026-11-29T03:00:00.000Z"))
        );
        assert_eq!(profiles[1].ssh.as_ref().unwrap().host, "studio");
    }
}
