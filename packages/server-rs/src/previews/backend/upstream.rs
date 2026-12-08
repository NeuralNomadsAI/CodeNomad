use std::{sync::Arc, time::Duration};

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
                (name == crate::auth::DEFAULT_COOKIE || name.starts_with("codenomad_session_")) && !value.is_empty()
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

pub(super) fn is_tls_error(err: &reqwest::Error) -> bool {
    // Walk `err.source()` rather than `err` itself so the request URL in `reqwest::Error`'s
    // display text (e.g. a hostname containing "tls" or "ssl") never triggers a false positive.
    let mut current = std::error::Error::source(err);
    while let Some(source) = current {
        if source.is::<rustls::Error>() {
            return true;
        }
        let msg = source.to_string().to_ascii_lowercase();
        if msg.contains("certificate")
            || msg.contains("tls")
            || msg.contains("ssl")
            || msg.contains("invalidpeer")
            || msg.contains("unknownissuer")
        {
            return true;
        }
        current = source.source();
    }
    false
}

pub(super) fn transport_failure(error: reqwest::Error) -> ssh::Error {
    if codenomad_tls_pin::is_pin_mismatch(&error) {
        ssh::Error::PinMismatch
    } else if is_tls_error(&error) {
        ssh::Error::Certificate
    } else {
        ssh::Error::Network
    }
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
            let body = crate::opencode::read_json(response, 64 * 1024).await.map_err(|_| ssh::Error::Identity)?;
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
    let anonymous = Credential {
        origin: dest.scope(),
        skip_tls_verify: dest.skip,
        tls_pin: dest.tls_pin.clone(),
        server_id: None,
        ssh_key: None,
        legacy_identity: false,
        secret: Secret::None,
    };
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
