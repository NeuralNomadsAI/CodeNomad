use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use axum::http::{HeaderMap, Method, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};

use super::{
    EXPECTED_SERVER, Generation, IDENTITY_CHALLENGE,
    credentials::{Credential, Destination, Secret, erase_credential, profile},
    identity_answer, ssh,
};
use crate::Shared;

pub(super) async fn destination_client(
    app: &Shared,
    dest: &Destination,
    forward: Option<&ssh::Tunnel>,
    decode: bool,
) -> Result<Client, ssh::Error> {
    if let Some(forward) = forward {
        let cell = if decode { &forward.decoded } else { &forward.raw };
        let client = cell
            .get_or_try_init(|| async {
                forward
                    .attach(super::super::proxy::client_builder(dest.skip, decode, dest.tls_pin.as_ref()).await)
                    .await
            })
            .await
            .cloned()?;
        if forward.failed() {
            return Err(ssh::Error::Network);
        }
        return Ok(client);
    }
    super::super::proxy::pinned_client(app, &dest.origin, dest.skip, decode, dest.tls_pin.as_ref())
        .await
        .map_err(|_| ssh::Error::Network)
}

pub(super) async fn verified_destination(
    app: &Shared,
    dest: &Destination,
    forward: Option<&ssh::Tunnel>,
    expected: Option<&str>,
    credential: &Credential,
    decode: bool,
) -> Result<Client, ssh::Error> {
    if let (Some(forward), Some(expected)) = (forward, expected) {
        let client = forward
            .attach_once(super::super::proxy::client_builder(dest.skip, decode, dest.tls_pin.as_ref()).await)
            .await?;
        attest_ssh(&client, dest, expected, forward, credential).await?;
        return Ok(client);
    }
    destination_client(app, dest, forward, decode).await
}

/// Open the pairing candidate without the saved secret or a client cached for the old TLS policy.
pub(super) async fn pairing_destination(
    app: &Shared,
    dest: &Destination,
    forward: Option<&ssh::Tunnel>,
    expected_server: Option<&str>,
    expected_ssh_key: Option<&str>,
) -> Result<Client, ssh::Error> {
    let client = if let Some(forward) = forward {
        let client =
            forward.attach_once(super::super::proxy::client_builder(false, true, dest.tls_pin.as_ref()).await).await?;
        if let Some(expected) = expected_ssh_key
            && forward.host_key().map(|key| URL_SAFE_NO_PAD.encode(key)).as_deref() != Some(expected)
        {
            return Err(ssh::Error::HostKey);
        }
        client
    } else {
        destination_client(app, dest, None, true).await?
    };
    if let Some(expected) = expected_server {
        attest_before_credentials(&client, dest, expected).await?;
    }
    Ok(client)
}

fn same_forward(a: &Option<Arc<ssh::Tunnel>>, b: &Option<Arc<ssh::Tunnel>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn server_id(meta: &Value) -> Result<&str, ssh::Error> {
    meta["serverId"].as_str().filter(|id| !id.trim().is_empty() && id.len() <= 256).ok_or(ssh::Error::Identity)
}

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    let c = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .filter(|pair| {
            pair.split_once('=').is_some_and(|(name, value)| {
                (name == crate::auth_types::DEFAULT_COOKIE || name.starts_with("codenomad_session_"))
                    && !value.is_empty()
            })
        })
        .collect::<Vec<_>>();
    (!c.is_empty()).then(|| c.join("; "))
}

pub(super) async fn control_request(
    client: &Client,
    origin: &Url,
    credential: &Credential,
    cookie: &Option<String>,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Option<reqwest::Response> {
    upstream_request(client, origin, credential, cookie, method, path, body).await.ok()
}

async fn upstream_request(
    client: &Client,
    origin: &Url,
    credential: &Credential,
    cookie: &Option<String>,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<reqwest::Response, ssh::Error> {
    let mut request = client.request(method, origin.join(path).map_err(|_| ssh::Error::Invalid)?);
    if let Some(c) = cookie {
        request = request.header(header::COOKIE, c);
    }
    if let Some(server) = &credential.server_id {
        request = request.header(EXPECTED_SERVER, server);
    }
    if matches!(credential.secret, Secret::Device { .. }) {
        if origin.scheme() != "https" {
            return Err(ssh::Error::Invalid);
        }
        request = request.header("x-codenomad-server-request", "1");
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    request.timeout(Duration::from_secs(8)).send().await.map_err(transport_failure)
}

fn next_error_source<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a (dyn std::error::Error + 'static)> {
    // std::io::Error::source() skips its wrapped custom error; inspect get_ref() first.
    error
        .downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::get_ref)
        .map(|inner| inner as &(dyn std::error::Error + 'static))
        .or_else(|| error.source())
}

fn is_certificate_error_chain(start: Option<&(dyn std::error::Error + 'static)>) -> bool {
    // Prefer typed rustls errors first so non-certificate alerts (e.g. UnrecognizedName or
    // BadCertificate) never fall through to string matching on an outer std::io::Error.
    let mut current = start;
    while let Some(source) = current {
        if let Some(tls) = source.downcast_ref::<rustls::Error>() {
            return matches!(tls, rustls::Error::InvalidCertificate(_) | rustls::Error::InvalidCertRevocationList(_));
        }
        current = next_error_source(source);
    }
    let mut current = start;
    while let Some(source) = current {
        let msg = source.to_string().to_ascii_lowercase();
        if msg.contains("certificate")
            || msg.contains("invalidpeer")
            || msg.contains("unknownissuer")
            || msg.contains("self signed")
            || msg.contains("notvalidforname")
            || msg.contains("expired")
        {
            return true;
        }
        current = next_error_source(source);
    }
    false
}

pub(super) fn is_tls_error(err: &reqwest::Error) -> bool {
    // Walk `err.source()` rather than `err` itself so the request URL in `reqwest::Error`'s
    // display text never triggers a false positive.
    is_certificate_error_chain(std::error::Error::source(err))
}

pub(super) fn url_host(url: &Url) -> String {
    match url.host_str().map(|host| (host, url.port())) {
        Some((host, Some(port))) => format!("{host}:{port}"),
        Some((host, None)) => host.to_owned(),
        None => "unknown".into(),
    }
}

fn error_host(error: &reqwest::Error) -> String {
    error.url().map_or_else(|| "unknown".into(), url_host)
}

const MAX_CAUSE_CHARS: usize = 200;
const NETWORK_LOG_THROTTLE: Duration = Duration::from_secs(30);
const NETWORK_LOG_MAX_ENTRIES: usize = 128;

static NETWORK_LOG_LAST: LazyLock<Mutex<HashMap<(&'static str, String, String), Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn sanitize_cause(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() {
        return "unknown".into();
    }
    if out.chars().count() > MAX_CAUSE_CHARS {
        let mut capped: String = out.chars().take(MAX_CAUSE_CHARS - 3).collect();
        capped.push_str("...");
        capped
    } else {
        out
    }
}

fn root_error_cause(error: &reqwest::Error) -> String {
    let mut current = std::error::Error::source(error);
    let mut deepest = current;
    while let Some(source) = current {
        deepest = Some(source);
        current = next_error_source(source);
    }
    deepest.map(|source| sanitize_cause(&source.to_string())).unwrap_or_else(|| "unknown".into())
}

fn should_log_network_at(
    cache: &mut HashMap<(&'static str, String, String), Instant>,
    code: &'static str,
    host: &str,
    cause: &str,
    now: Instant,
) -> bool {
    let key = (code, host.to_owned(), cause.to_owned());
    if let Some(&last) = cache.get(&key)
        && now.saturating_duration_since(last) < NETWORK_LOG_THROTTLE
    {
        return false;
    }
    if cache.len() >= NETWORK_LOG_MAX_ENTRIES {
        cache.retain(|_, ts| now.saturating_duration_since(*ts) < NETWORK_LOG_THROTTLE);
        if cache.len() >= NETWORK_LOG_MAX_ENTRIES {
            cache.clear();
        }
    }
    cache.insert(key, now);
    true
}

pub(super) fn transport_failure(error: reqwest::Error) -> ssh::Error {
    let classified = if codenomad_tls_pin::is_pin_mismatch(&error) {
        ssh::Error::PinMismatch
    } else if is_tls_error(&error) {
        ssh::Error::Certificate
    } else {
        ssh::Error::Network
    };
    let prefix = match classified {
        ssh::Error::Certificate | ssh::Error::PinMismatch => "TLS verification failed",
        _ => "Upstream transport failed",
    };
    let code = classified.code();
    let host = error_host(&error);
    let cause = root_error_cause(&error);
    let should_log = if classified == ssh::Error::Network {
        let mut cache = NETWORK_LOG_LAST.lock().unwrap_or_else(|e| e.into_inner());
        should_log_network_at(&mut cache, code, &host, &cause, Instant::now())
    } else {
        true
    };
    if should_log {
        crate::host::log_file::info("remote-servers", &format!("{prefix}: code={code} host={host} cause={cause}"));
    }
    classified
}

// hyper-util returns a drained HTTP/1.1 keep-alive connection to its idle pool asynchronously
// (`Connection` -> `on_idle` -> `Pool::put`). On an `attach_once` SSH client whose one-shot
// listener is already closed, starting the next request before `on_idle` runs makes
// `select(checkout, connect)` fail immediately on the removed socket.
pub(super) async fn settle_reused_connection() {
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(2)).await;
}

pub(super) async fn login(
    client: &Client,
    origin: &Url,
    username: &str,
    password: &str,
    expected: Option<&str>,
) -> Result<String, ssh::Error> {
    let request = client
        .post(origin.join("/api/auth/login").map_err(|_| ssh::Error::Invalid)?)
        .header(header::ORIGIN, origin.origin().ascii_serialization())
        .json(&json!({"username": username, "password": password}))
        .timeout(Duration::from_secs(8));
    let request = if let Some(server) = expected { request.header(EXPECTED_SERVER, server) } else { request };
    let response = request.send().await.map_err(transport_failure)?;
    match response.status() {
        Status::UNAUTHORIZED | Status::FORBIDDEN => Err(ssh::Error::Credentials),
        status if status.is_success() => {
            let cookie = session_cookie(response.headers());
            let _ = crate::opencode::read_bytes(response, 64 * 1024).await;
            settle_reused_connection().await;
            cookie.ok_or(ssh::Error::Network)
        }
        _ => Err(ssh::Error::Network),
    }
}

pub(super) async fn auth_status(
    client: &Client,
    dest: &Destination,
    credential: &Credential,
) -> Result<bool, ssh::Error> {
    let response =
        upstream_request(client, &dest.origin, credential, &credential.cookie(), Method::GET, "/api/auth/status", None)
            .await?;
    let status = response.status();
    if status == Status::UNAUTHORIZED {
        let _ = crate::opencode::read_bytes(response, 4096).await;
        settle_reused_connection().await;
        return Ok(false);
    }
    if status != Status::OK {
        return Err(ssh::Error::Network);
    }
    let body = crate::opencode::read_json(response, 4096).await.map_err(|_| ssh::Error::Network)?;
    settle_reused_connection().await;
    body["authenticated"].as_bool().ok_or(ssh::Error::Network)
}

pub(super) async fn remote_metadata(
    client: &Client,
    dest: &Destination,
    credential: &Credential,
    cookie: &Option<String>,
) -> Result<Value, ssh::Error> {
    let response = upstream_request(client, &dest.origin, credential, cookie, Method::GET, "/api/meta", None).await?;
    match response.status() {
        Status::OK => {
            let body = crate::opencode::read_json(response, 2 * 1024 * 1024).await.map_err(|_| ssh::Error::Identity)?;
            settle_reused_connection().await;
            Ok(body)
        }
        Status::UNAUTHORIZED | Status::FORBIDDEN => {
            let _ = crate::opencode::read_bytes(response, 4096).await;
            settle_reused_connection().await;
            Err(ssh::Error::Credentials)
        }
        _ => Err(ssh::Error::Network),
    }
}

// A protected Rust peer can confirm the expected installation without receiving a credential.
// Public metadata of an unauthenticated compatible peer can establish the same fact.
pub(super) async fn attest_before_credentials(
    client: &Client,
    dest: &Destination,
    expected: &str,
) -> Result<(), ssh::Error> {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| ssh::Error::Network)?;
    let challenge = URL_SAFE_NO_PAD.encode(nonce);
    let answer = identity_answer(&challenge, expected);
    let status = client
        .get(dest.origin.join("/api/auth/status").map_err(|_| ssh::Error::Invalid)?)
        .header(IDENTITY_CHALLENGE, challenge)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(transport_failure)?;
    if status.status() == Status::OK
        && let Some(value) = status.headers().get(IDENTITY_CHALLENGE)
    {
        if value != &answer {
            return Err(ssh::Error::Identity);
        }
        crate::opencode::read_json(status, 4096).await.map_err(|_| ssh::Error::Identity)?;
        settle_reused_connection().await;
        return Ok(());
    }
    let _ = crate::opencode::read_json(status, 4096).await;
    settle_reused_connection().await;
    let anonymous = Credential::anonymous(dest);
    let meta = remote_metadata(client, dest, &anonymous, &None).await?;
    if server_id(&meta)? != expected {
        return Err(ssh::Error::Identity);
    }
    Ok(())
}

async fn attest_ssh(
    client: &Client,
    dest: &Destination,
    expected: &str,
    forward: &ssh::Tunnel,
    credential: &Credential,
) -> Result<(), ssh::Error> {
    let key = forward.host_key().map(|key| URL_SAFE_NO_PAD.encode(key));
    if credential.ssh_key.is_some() && credential.ssh_key != key {
        return Err(ssh::Error::HostKey);
    }
    // Legacy hosts can close the HTTP channel on an anonymous denial. Authenticated metadata is
    // safe to request within this saved SSH host-key scope; the cookie never starts a fresh login.
    if credential.legacy_identity
        && key.is_some()
        && credential.server_id.as_deref() == Some(expected)
        && credential.ssh_key == key
    {
        let cookie = credential.cookie().ok_or(ssh::Error::Credentials)?;
        let meta = remote_metadata(client, dest, credential, &Some(cookie)).await?;
        if server_id(&meta)? != expected {
            return Err(ssh::Error::Identity);
        }
        return Ok(());
    }
    attest_before_credentials(client, dest, expected).await
}

pub(super) async fn verify_forward(
    app: &Shared,
    id: &str,
    dest: &Destination,
    saved: &Credential,
    forward: &Option<Arc<ssh::Tunnel>>,
) -> Result<(), ssh::Error> {
    let generation = app.previews.owners.generations.lock().unwrap().get(id).cloned();
    let Some(known) =
        generation.filter(|known| known.current(app) && !same_forward(&known.forward.lock().unwrap(), forward))
    else {
        return Ok(());
    };
    let client = if let Some(forward) = forward {
        forward.attach_once(super::super::proxy::client_builder(dest.skip, true, dest.tls_pin.as_ref()).await).await?
    } else {
        destination_client(app, dest, None, true).await?
    };
    let previous = known.forward.lock().unwrap().clone();
    if let Some(previous_key) = previous.as_deref().and_then(ssh::Tunnel::host_key)
        && forward.as_deref().and_then(ssh::Tunnel::host_key) != Some(previous_key)
    {
        return Err(ssh::Error::HostKey);
    }
    let check = if let Some(forward) = forward {
        attest_ssh(&client, dest, &known.server, forward, saved).await
    } else {
        attest_before_credentials(&client, dest, &known.server).await
    };
    if let Err(error) = check {
        if error == ssh::Error::Credentials {
            return Err(error);
        }
        let _ = app.previews.owners.retire(id);
        return Err(error);
    }
    let mut cookie = known.cookie.lock().unwrap().clone().or_else(|| saved.cookie());
    let meta = match remote_metadata(&client, dest, saved, &cookie).await {
        Err(ssh::Error::Credentials) if !saved.legacy_identity && known.current(app) => {
            let Secret::Password { username, password, .. } = &saved.secret else {
                return Err(ssh::Error::Credentials);
            };
            cookie = Some(login(&client, &dest.origin, username, password, Some(&known.server)).await?);
            remote_metadata(&client, dest, saved, &cookie).await?
        }
        Err(ssh::Error::Identity) => {
            let _ = app.previews.owners.retire(id);
            return Err(ssh::Error::Identity);
        }
        result => result?,
    };
    if !known.current(app) || forward.as_ref().is_some_and(|forward| forward.failed()) {
        return Err(ssh::Error::Network);
    }
    if server_id(&meta).ok() != Some(known.server.as_str()) {
        let _ = app.previews.owners.retire(id);
        let _ = erase_credential(app, id, Some(&known.identity));
        return Err(ssh::Error::Identity);
    }
    *known.cookie.lock().unwrap() = cookie;
    *known.forward.lock().unwrap() = forward.clone();
    Ok(())
}

pub async fn control(
    app: &Shared,
    g: &Generation,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Option<reqwest::Response> {
    if !g.current(app) {
        g.signal.cancel();
        return None;
    }
    let (_, credential) = profile(app, &g.id)?;
    let call = async {
        let client = g.credential_client(app, true).await.ok()?;
        if !g.current(app) {
            g.signal.cancel();
            return None;
        }
        let cookie = g.cookie.lock().unwrap().clone();
        let response = control_request(&client, &g.origin, &credential, &cookie, method, path, body).await?;
        if response.status() == Status::UNAUTHORIZED || !g.current(app) {
            g.signal.cancel();
            return None;
        }
        Some(response)
    };
    tokio::select! {
        _ = g.signal.cancelled() => None,
        r = tokio::time::timeout(Duration::from_secs(10), call) => r.ok().flatten(),
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[test]
    fn certificate_error_chain_matches_only_certificate_failures() {
        for cert_err in [
            rustls::CertificateError::UnknownIssuer,
            rustls::CertificateError::NotValidForName,
            rustls::CertificateError::Expired,
        ] {
            let bare = rustls::Error::InvalidCertificate(cert_err.clone());
            assert!(is_certificate_error_chain(Some(&bare)), "bare {cert_err:?}");
            let wrapped = io::Error::new(io::ErrorKind::InvalidData, rustls::Error::InvalidCertificate(cert_err));
            assert!(is_certificate_error_chain(Some(&wrapped)), "wrapped {wrapped}");
        }

        for non_cert in [
            rustls::Error::AlertReceived(rustls::AlertDescription::UnrecognisedName),
            rustls::Error::AlertReceived(rustls::AlertDescription::BadCertificate),
            rustls::Error::General("tls handshake failed".into()),
            rustls::Error::NoApplicationProtocol,
        ] {
            assert!(!is_certificate_error_chain(Some(&non_cert)), "bare {non_cert:?}");
            let wrapped = io::Error::new(io::ErrorKind::InvalidData, non_cert);
            assert!(!is_certificate_error_chain(Some(&wrapped)), "wrapped {wrapped}");
        }

        let eof = io::Error::new(io::ErrorKind::UnexpectedEof, "tls handshake eof");
        assert!(!is_certificate_error_chain(Some(&eof)));
        let generic_ssl = io::Error::other("ssl handshake dropped");
        assert!(!is_certificate_error_chain(Some(&generic_ssl)));
        let self_signed = io::Error::other("self signed certificate");
        assert!(is_certificate_error_chain(Some(&self_signed)));
    }

    #[tokio::test]
    async fn transport_failure_classifies_unrecognized_name_and_handshake_eof_as_network() {
        let eof_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eof_addr = eof_listener.local_addr().unwrap();
        let eof_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = eof_listener.accept().await {
                let mut buf = [0u8; 64];
                let _ = socket.read(&mut buf).await;
                drop(socket);
            }
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let eof_err = client.get(format!("https://{eof_addr}/api/auth/status")).send().await.unwrap_err();
        assert!(!is_tls_error(&eof_err), "eof cause: {}", root_error_cause(&eof_err));
        assert_eq!(transport_failure(eof_err), ssh::Error::Network);
        let _ = eof_server.await;

        let alert_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alert_addr = alert_listener.local_addr().unwrap();
        let alert_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = alert_listener.accept().await {
                let mut buf = [0u8; 256];
                let _ = socket.read(&mut buf).await;
                // TLS fatal alert: UnrecognizedName (112 = 0x70).
                let _ = socket.write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x70]).await;
                let _ = socket.shutdown().await;
            }
        });

        let alert_err = client.get(format!("https://{alert_addr}/api/auth/status")).send().await.unwrap_err();
        let cause = root_error_cause(&alert_err);
        assert!(cause.contains("UnrecognisedName"), "unexpected alert cause: {cause}");
        assert!(!is_tls_error(&alert_err), "UnrecognisedName must not be classified as certificate error");
        assert_eq!(transport_failure(alert_err), ssh::Error::Network);
        let _ = alert_server.await;
    }

    #[tokio::test]
    async fn transport_failure_classifies_untrusted_cert_and_strips_url_secrets_from_host() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().self_signed(&key).unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await {
                let _ = acceptor.accept(socket).await;
            }
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let err = client
            .get(format!("https://user:secret@127.0.0.1:{}/private?token=abc#frag", addr.port()))
            .send()
            .await
            .unwrap_err();
        assert_eq!(error_host(&err), format!("127.0.0.1:{}", addr.port()));
        assert!(is_tls_error(&err), "cause: {}", root_error_cause(&err));
        assert_eq!(transport_failure(err), ssh::Error::Certificate);
        let _ = server.await;
    }

    #[tokio::test]
    async fn transport_failure_logs_network_error_without_url_secrets() {
        let _capture = crate::host::log_file::start_test_capture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 64];
                let _ = socket.read(&mut buf).await;
                drop(socket);
            }
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let err = client
            .get(format!("https://alice:top-secret@127.0.0.1:{}/remote-pair?code=pair-secret#frag-secret", addr.port()))
            .send()
            .await
            .unwrap_err();
        assert_eq!(transport_failure(err), ssh::Error::Network);
        let _ = server.await;

        let logs = crate::host::log_file::take_test_capture();
        assert_eq!(logs.len(), 1, "expected one remote-servers info log: {logs:?}");
        let (level, component, message) = &logs[0];
        assert_eq!(*level, crate::host::log_file::Level::Info);
        assert_eq!(component, "remote-servers");
        assert!(message.contains("code=unreachable"), "missing unreachable code: {message}");
        assert!(message.contains(&format!("host=127.0.0.1:{}", addr.port())), "missing host: {message}");
        assert!(message.contains("cause="), "missing cause: {message}");
        for forbidden in ["alice", "top-secret", "remote-pair", "pair-secret", "frag-secret"] {
            assert!(!message.contains(forbidden), "log leaked {forbidden:?}: {message}");
        }
    }

    #[test]
    fn sanitize_cause_strips_controls_and_caps_unicode_length() {
        assert_eq!(sanitize_cause("\r\n\t\x1b\0  "), "unknown");
        assert_eq!(sanitize_cause("line1\r\n\x1b[31mboom\0\tline2"), "line1 [31mboom line2");

        let long_unicode = "é".repeat(250);
        let capped = sanitize_cause(&long_unicode);
        assert_eq!(capped.chars().count(), MAX_CAUSE_CHARS);
        assert!(capped.ends_with("..."), "expected ellipsis: {capped}");
        assert!(capped.chars().all(|c| !c.is_control()));

        let exact = "a".repeat(MAX_CAUSE_CHARS);
        assert_eq!(sanitize_cause(&exact), exact);
    }

    #[test]
    fn network_log_throttle_suppresses_repeats_within_window_and_bounds_cache() {
        let mut cache = HashMap::new();
        let t0 = Instant::now();
        assert!(should_log_network_at(&mut cache, "unreachable", "h1:9899", "eof", t0));
        assert!(!should_log_network_at(&mut cache, "unreachable", "h1:9899", "eof", t0 + Duration::from_secs(5),));
        assert!(should_log_network_at(&mut cache, "unreachable", "h2:9899", "eof", t0 + Duration::from_secs(5),));
        assert!(should_log_network_at(&mut cache, "unreachable", "h1:9899", "timeout", t0 + Duration::from_secs(5),));
        assert!(should_log_network_at(&mut cache, "unreachable", "h1:9899", "eof", t0 + NETWORK_LOG_THROTTLE,));

        for idx in 0..=NETWORK_LOG_MAX_ENTRIES {
            assert!(should_log_network_at(
                &mut cache,
                "unreachable",
                &format!("host-{idx}:9899"),
                "eof",
                t0 + NETWORK_LOG_THROTTLE + Duration::from_secs(1),
            ));
        }
        assert!(cache.len() <= NETWORK_LOG_MAX_ENTRIES);
    }

    #[tokio::test]
    async fn transport_failure_throttles_repeated_identical_network_errors() {
        let _capture = crate::host::log_file::start_test_capture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut socket, _)) = listener.accept().await {
                    let mut buf = [0u8; 64];
                    let _ = socket.read(&mut buf).await;
                    drop(socket);
                }
            }
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let url = format!("https://127.0.0.1:{}/api/auth/status", addr.port());
        let first = client.get(&url).send().await.unwrap_err();
        let second = client.get(&url).send().await.unwrap_err();
        assert_eq!(transport_failure(first), ssh::Error::Network);
        assert_eq!(transport_failure(second), ssh::Error::Network);
        let _ = server.await;

        let logs = crate::host::log_file::take_test_capture();
        assert_eq!(logs.len(), 1, "identical network failure within throttle window must log once: {logs:?}");
    }
}
