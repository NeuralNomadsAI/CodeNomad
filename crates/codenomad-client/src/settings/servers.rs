//! Saved remote CodeNomad server profiles (`Owner::State.remoteServers`) and relay operations.
use crate::{
    backend::{Backend, read_json, read_json_limited},
    pairing::{self, TlsPin},
    settings::Owner,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub skip_tls_verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_pin: Option<TlsPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshConfig>,
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeNomadLink {
    Pairing {
        base_url: String,
        entry_url: String,
        tls_pin: Option<TlsPin>,
    },
    Address {
        base_url: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerError {
    Required,
    Credentials,
    Invalid,
    SecretEntryForbidden,
    TlsError,
    PinMismatch,
    Auth,
    PairingExpired,
    PairingLinkInvalid,
    PairingRateLimited,
    PairingUnavailable,
    PairingFull,
    InUse,
    Save,
    Conflict,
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
            Self::PinMismatch => "remoteBrowse.tlsPinMismatch",
            Self::Auth => "authRecovery.credentials",
            Self::PairingExpired => "remoteBrowse.pairingExpired",
            Self::PairingLinkInvalid => "remoteBrowse.pairingLinkInvalid",
            Self::PairingRateLimited => "remoteBrowse.pairingRateLimited",
            Self::PairingUnavailable => "remoteBrowse.pairingUnavailable",
            Self::PairingFull => "remoteControl.approval.full",
            Self::InUse => "remoteRestore.inUse",
            Self::Save => "settings.preferenceSaveFailed",
            Self::Conflict => "settings.servers.saveConflict",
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
            Some("tls_pin_mismatch") => Self::PinMismatch,
            Some("auth" | "needs_credentials") => Self::Auth,
            Some("pairing_expired") => Self::PairingExpired,
            Some("pairing_link_invalid") => Self::PairingLinkInvalid,
            Some("pairing_rate_limited") => Self::PairingRateLimited,
            Some("pairing_unavailable") => Self::PairingUnavailable,
            Some("approval_full" | "invitation_full") => Self::PairingFull,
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
        && a.tls_pin == b.tls_pin
        && a.ssh == b.ssh
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteAdmissionError {
    Refused,
    Unauthorized,
    Unreachable,
    PinMismatch,
}

impl std::fmt::Display for RemoteAdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str("remote backend refused"),
            Self::Unauthorized => f.write_str("remote backend unauthorized"),
            Self::Unreachable => f.write_str("remote backend unreachable"),
            Self::PinMismatch => {
                f.write_str("Server certificate changed. Pair again with a new link.")
            }
        }
    }
}

impl std::error::Error for RemoteAdmissionError {}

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
                && id.encode_utf16().count() <= 512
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

fn with_local_origin(
    builder: reqwest::RequestBuilder,
    backend: &Backend,
) -> reqwest::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(origin) = crate::http::strict_loopback_origin(&backend.base) {
        return builder.header(reqwest::header::ORIGIN, origin);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = backend;
    builder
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
    if url.path() == pairing::PAIR_PAGE_PATH
        && url
            .fragment()
            .is_some_and(|fragment| fragment.contains(codenomad_tls_pin::PAIRING_PIN_SEPARATOR))
    {
        let link = pairing::parse_pairing_link(text)?;
        let pin = link.tls_pin.as_ref()?;
        let entry_url = format!(
            "{base_url}/remote-pair#{}{}{pin_value}",
            link.code(),
            codenomad_tls_pin::PAIRING_PIN_SEPARATOR,
            pin_value = pin.as_str()
        );
        return Some(CodeNomadLink::Pairing {
            base_url,
            entry_url,
            tls_pin: link.tls_pin,
        });
    }
    if url.path() == "/remote-pair"
        && let Some(code) = pairing_code(&url)
    {
        let entry_url = format!("{base_url}/remote-pair#{code}");
        return Some(CodeNomadLink::Pairing {
            base_url,
            entry_url,
            tls_pin: None,
        });
    }
    if url.fragment().is_some() || url.path() == "/remote-pair" {
        return None;
    }
    Some(CodeNomadLink::Address { base_url })
}

pub fn valid_ssh_host(host: &str) -> bool {
    // Offline saves use the relay's destination grammar (server-rs/src/previews/ssh.rs).
    fn token(value: &str, extra: &[u8]) -> bool {
        !value.is_empty()
            && !value.starts_with('-')
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
    }
    if host.len() > 255 {
        return false;
    }
    let uri = host.strip_prefix("ssh://");
    let mut host = uri.unwrap_or(host);
    if let Some((user, address)) = host.split_once('@') {
        if !token(user, b"_.-+") {
            return false;
        }
        host = address;
    }
    if uri.is_some()
        && !host.ends_with(']')
        && let Some((address, port)) = host.rsplit_once(':')
    {
        if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0) {
            return false;
        }
        host = address;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return ip.parse::<std::net::Ipv6Addr>().is_ok();
    }
    token(host, b"_.-") || (uri.is_none() && host.parse::<std::net::Ipv6Addr>().is_ok())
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

#[cfg(test)]
pub(crate) mod tests;
