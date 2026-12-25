use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json,
    extract::{Path, Request, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Generation, PROOF,
    credentials::{
        Credential, Destination, Secret, Ssh, connecting_origin, credentials_path, erase_credential, normalize,
        profile, read_credential_file, recall_key, remember_key, saved_origin,
    },
    deny, enabled, guard, id_ok,
    pairing::{StagedProfile, commit_pairing_profile, listed_profile, profile_matches, redeem_pairing},
    proof, refused, ssh,
    upstream::{
        attest_before_credentials, auth_status, login, pairing_destination, remote_metadata, server_id,
        transport_failure, verified_destination, verify_forward,
    },
};
use crate::{Shared, auth_types::Principal};

pub(super) fn ssh_failure(error: ssh::Error) -> Response {
    let status = match error {
        ssh::Error::Identity => Status::NOT_FOUND,
        ssh::Error::Credentials => Status::CONFLICT,
        _ => Status::BAD_GATEWAY,
    };
    endpoint_error(status, error.code())
}

pub(super) fn endpoint_error(status: Status, code: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":code}))).into_response()
}

pub(super) async fn metadata(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
    }
    let Some(p) = proof(request.headers()) else { return refused() };
    let principal = request.extensions().get::<Principal>().unwrap();
    let observe = async {
        if !id_ok(&id) {
            return None;
        }
        let lane = app.previews.owners.lane(&id);
        let dest = connecting_origin(&app, &id)?;
        let admitted = lane.admit(Some(&dest))?;
        let _serialized = lane.serial.lock().await;
        if p != "bootstrap" {
            app.previews.owners.exact(&app, &id, p)?;
        }
        let (observed, credential) = profile(&app, &id)?;
        if observed != dest {
            return None;
        }
        if credential.unbound_ssh(&dest) {
            return Some(ssh_failure(ssh::Error::Credentials));
        }
        let current = || {
            !admitted.is_cancelled()
                && enabled(&app)
                && !app.previews.owners.closed.is_cancelled()
                && profile(&app, &id)
                    .is_some_and(|(current, saved)| current == dest && saved.digest() == credential.digest())
        };
        if !current() {
            return None;
        }
        let action = async {
            let forward = app.previews.owners.forward(&id, &dest)?;
            let _trial = app.previews.owners.trial(&id, &forward);
            verify_forward(&app, &id, &dest, &credential, &forward).await?;
            let client = verified_destination(
                &app,
                &dest,
                forward.as_deref(),
                credential.server_id.as_deref(),
                &credential,
                true,
            )
            .await?;
            if !current() {
                return Err(ssh::Error::Identity);
            }
            let old = app
                .previews
                .owners
                .generations
                .lock()
                .unwrap()
                .get(&id)
                .filter(|live| live.identity == credential.digest())
                .cloned();
            let mut cookie =
                old.as_ref().and_then(|live| live.cookie.lock().unwrap().clone()).or_else(|| credential.cookie());
            let mut meta = remote_metadata(&client, &dest, &credential, &cookie).await;
            if !credential.legacy_identity
                && meta == Err(ssh::Error::Credentials)
                && current()
                && let Secret::Password { username, password, .. } = &credential.secret
            {
                if dest.ssh.is_none()
                    && let Some(server) = &credential.server_id
                {
                    attest_before_credentials(&client, &dest, server).await?;
                }
                cookie = Some(login(&client, &dest.origin, username, password, credential.server_id.as_deref()).await?);
                meta = remote_metadata(&client, &dest, &credential, &cookie).await;
            }
            let meta = meta?;
            if let Some(expected) = &credential.server_id
                && server_id(&meta)? != expected
            {
                let _ = app.previews.owners.retire(&id);
                return Err(ssh::Error::Identity);
            }
            if !current() || principal.0.is_cancelled() {
                return Err(ssh::Error::Identity);
            }
            let owner = publish_generation(&app, &id, dest.clone(), &credential, &meta, cookie, forward)?;
            Ok(([(PROOF, owner.proof.clone()), ("cache-control", "no-store".into())], Json(meta)).into_response())
        };
        tokio::select! {
            biased;
            _ = admitted.cancelled() => None,
            result = action => Some(result.unwrap_or_else(ssh_failure)),
        }
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => refused(),
        r = tokio::time::timeout(Duration::from_secs(45), observe) => r.ok().flatten().unwrap_or_else(refused),
    }
}

fn publish_generation(
    app: &Shared,
    id: &str,
    dest: Destination,
    credential: &Credential,
    meta: &Value,
    cookie: Option<String>,
    forward: Option<Arc<ssh::Tunnel>>,
) -> Result<Arc<Generation>, ssh::Error> {
    let server = server_id(meta)?;
    let identity = credential.digest();
    remember_key(app, id, &dest);
    let mut live = app.previews.owners.generations.lock().unwrap();
    if app.previews.owners.closed.is_cancelled() || !enabled(app) || saved_origin(app, id).as_ref() != Some(&dest) {
        return Err(ssh::Error::Identity);
    }
    if let Some(g) = live.get(id).filter(|g| g.destination() == dest) {
        if g.server != server {
            let old_identity = g.identity;
            drop(live);
            let _ = app.previews.owners.retire(id);
            let _ = erase_credential(app, id, Some(&old_identity));
            return Err(ssh::Error::Identity);
        }
        if g.identity == identity && g.current(app) {
            *g.cookie.lock().unwrap() = cookie;
            *g.forward.lock().unwrap() = forward;
            return Ok(g.clone());
        }
    }
    let mut entropy = [0_u8; 32];
    getrandom::fill(&mut entropy).map_err(|_| ssh::Error::Network)?;
    let signal = CancellationToken::new();
    let g = Arc::new(Generation {
        id: id.to_owned(),
        origin: dest.origin,
        skip_tls: dest.skip,
        tls_pin: dest.tls_pin.clone(),
        proof: URL_SAFE_NO_PAD.encode(entropy),
        identity,
        server: server.to_owned(),
        transfers: Mutex::new(signal.child_token()),
        signal,
        cookie: Mutex::new(cookie),
        ssh: dest.ssh,
        forward: Mutex::new(forward),
    });
    if let Some(prior) = live.insert(id.to_owned(), g.clone()) {
        prior.signal.cancel();
    }
    drop(live);
    app.previews.notify_sweep();
    Ok(g)
}

pub(super) async fn forget(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
    }
    if !id_ok(&id) {
        return refused();
    }
    let lane = app.previews.owners.lane(&id);
    let _revoked = lane.forget();
    let _ = app.previews.owners.retire(&id);
    let _serialized = lane.serial.lock().await;
    let _ = app.previews.owners.retire(&id);
    if !guard(&app, &request) {
        return deny();
    }
    if erase_credential(&app, &id, None).is_err() {
        return refused();
    }
    let forwards: Vec<_> = app
        .previews
        .owners
        .closing_tunnels
        .lock()
        .unwrap()
        .iter()
        .filter(|(owner, _)| owner == &id)
        .map(|(_, forward)| forward.clone())
        .collect();
    if tokio::time::timeout(Duration::from_secs(5), async {
        futures_util::future::join_all(forwards.iter().map(|forward| forward.closed())).await;
    })
    .await
    .is_err()
    {
        return endpoint_error(Status::BAD_GATEWAY, "unreachable");
    }
    Json(json!({"ok":true})).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeRequest {
    base_url: String,
    #[serde(default)]
    skip_tls_verify: bool,
    tls_pin: Option<codenomad_tls_pin::TlsPin>,
}

pub(super) async fn probe(State(app): State<Shared>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
    }
    let principal = request.extensions().get::<Principal>().unwrap().0.clone();
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), 16 * 1024).await else {
        return (Status::BAD_REQUEST, Json(json!({ "error": "Invalid request" }))).into_response();
    };
    let Ok(body) = serde_json::from_slice::<ProbeRequest>(&bytes) else {
        return (Status::BAD_REQUEST, Json(json!({ "error": "Invalid request" }))).into_response();
    };
    let Some(origin) = normalize(body.base_url.trim()) else {
        return (Status::BAD_REQUEST, Json(json!({ "error": "invalid" }))).into_response();
    };
    let normalized = origin.origin().ascii_serialization();
    let skip = body.skip_tls_verify;
    if body.tls_pin.is_some() && (origin.scheme() != "https" || skip) {
        return endpoint_error(Status::BAD_REQUEST, "invalid");
    }
    if let Some(pin) = &body.tls_pin {
        recall_key(&app, None, pin);
    }
    let Ok(client) = super::super::proxy::pinned_client(&app, &origin, skip, true, body.tls_pin.as_ref()).await else {
        return Json(json!({
            "ok": false,
            "reachable": false,
            "normalizedUrl": normalized,
            "skipTlsVerify": skip,
            "requiresAuth": false,
            "authenticated": false,
            "errorCode": "unreachable"
        }))
        .into_response();
    };
    let Some(url) = origin.join("/api/auth/status").ok() else {
        return (Status::BAD_REQUEST, Json(json!({ "error": "invalid" }))).into_response();
    };
    let fut = client.get(url).header(header::ACCEPT, "application/json").timeout(Duration::from_secs(8)).send();
    let response = tokio::select! {
        biased;
        () = principal.cancelled() => return refused(),
        res = fut => res,
    };
    let response = match response {
        Ok(resp) => resp,
        Err(err) => {
            let code = match transport_failure(err) {
                ssh::Error::Certificate if skip => "unreachable",
                error => error.code(),
            };
            return Json(json!({
                "ok": false,
                "reachable": false,
                "normalizedUrl": normalized,
                "skipTlsVerify": skip,
                "requiresAuth": false,
                "authenticated": false,
                "errorCode": code
            }))
            .into_response();
        }
    };
    if !response.status().is_success() {
        return Json(json!({
            "ok": false,
            "reachable": true,
            "normalizedUrl": normalized,
            "skipTlsVerify": skip,
            "requiresAuth": false,
            "authenticated": false,
            "error": format!("Remote server returned HTTP {}", response.status().as_u16()),
            "errorCode": "http_error"
        }))
        .into_response();
    }
    let Some(payload) = crate::opencode::read_json(response, 16 * 1024).await.ok() else {
        return Json(json!({
            "ok": false,
            "reachable": true,
            "normalizedUrl": normalized,
            "skipTlsVerify": skip,
            "requiresAuth": false,
            "authenticated": false,
            "errorCode": "invalid_server"
        }))
        .into_response();
    };
    let Some(authenticated) = payload["authenticated"].as_bool() else {
        return Json(json!({
            "ok": false,
            "reachable": true,
            "normalizedUrl": normalized,
            "skipTlsVerify": skip,
            "requiresAuth": false,
            "authenticated": false,
            "errorCode": "invalid_server"
        }))
        .into_response();
    };
    Json(json!({
        "ok": true,
        "reachable": true,
        "normalizedUrl": normalized,
        "skipTlsVerify": skip,
        "requiresAuth": !authenticated,
        "authenticated": authenticated
    }))
    .into_response()
}

pub(super) async fn ssh_hosts(State(app): State<Shared>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
    }
    if crate::bench::isolated_opencode() {
        return Json(json!({ "hosts": [] })).into_response();
    }
    let hosts = tokio::task::spawn_blocking(ssh::hosts).await.unwrap_or_default();
    Json(json!({ "hosts": hosts })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Connect {
    username: Option<String>,
    password: Option<String>,
    pairing_link: Option<String>,
    expected: Option<Expected>,
    expected_server_id: Option<String>,
    staged_profile: Option<StagedProfile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    base_url: String,
    skip_tls_verify: bool,
    tls_pin: Option<codenomad_tls_pin::TlsPin>,
    ssh: Option<Ssh>,
}

impl Expected {
    fn matches(&self, dest: &Destination) -> bool {
        normalize(&self.base_url).as_ref() == Some(&dest.origin)
            && self.skip_tls_verify == dest.skip
            && self.tls_pin == dest.tls_pin
            && self.ssh.as_ref().map(|ssh| &ssh.host) == dest.ssh.as_ref()
    }
}

pub(super) async fn connect(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
    }
    let request_proof = if request.headers().contains_key(PROOF) {
        let Some(p) = proof(request.headers()) else { return refused() };
        Some(p.to_owned())
    } else {
        None
    };
    if !id_ok(&id) || !enabled(&app) {
        return refused();
    }
    let original = connecting_origin(&app, &id);
    let lane = app.previews.owners.lane(&id);
    let Some(admitted) = lane.admit(original.as_ref()) else { return refused() };
    let principal = request.extensions().get::<Principal>().unwrap().0.clone();
    let action = async {
        let body = axum::body::to_bytes(request.into_body(), 24 * 1024).await.ok()?;
        let body: Connect = serde_json::from_slice(&body).ok()?;
        let _write = lane.serial.lock().await;
        if request_proof
            .as_deref()
            .is_some_and(|p| p != "bootstrap" && app.previews.owners.exact(&app, &id, p).is_none())
        {
            return None;
        }
        let observed = profile(&app, &id);
        if observed.as_ref().map(|(dest, _)| dest) != original.as_ref()
            || admitted.is_cancelled()
            || !enabled(&app)
            || app.previews.owners.closed.is_cancelled()
        {
            return None;
        }
        let staged = body.staged_profile;
        if body.expected.as_ref().is_some_and(|expected| original.as_ref().is_none_or(|dest| !expected.matches(dest)))
            || staged.is_some() && original.is_some() != body.expected.is_some()
        {
            return Some(endpoint_error(Status::NOT_FOUND, "unknown_server"));
        }
        let mut dest = if let Some(staged) = &staged {
            if body.pairing_link.is_none()
                || original.is_none() && staged.name.is_none()
                || staged.name.as_ref().is_some_and(|name| name.trim().is_empty() || name.len() > 1024)
            {
                return Some(endpoint_error(Status::BAD_REQUEST, "invalid"));
            }
            if original.is_none() && listed_profile(&app, &id)? {
                return Some(endpoint_error(Status::CONFLICT, "save"));
            }
            let Some(origin) = normalize(&staged.base_url) else {
                return Some(endpoint_error(Status::BAD_REQUEST, "invalid"));
            };
            Destination { origin, tls_pin: None, skip: false, ssh: staged.ssh.as_ref().map(|ssh| ssh.host.clone()) }
        } else {
            original.clone()?
        };
        let (login_input, pairing) = match (body.username, body.password, body.pairing_link) {
            (None, None, Some(link)) if dest.origin.scheme() == "https" && !dest.skip => {
                let marker = format!("{}/remote-pair#", dest.origin.origin().ascii_serialization());
                let Some((code, pin)) =
                    link.strip_prefix(&marker).and_then(codenomad_tls_pin::pairing_fragment).filter(|(code, _)| {
                        code.len() == 32 && code.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    })
                else {
                    return Some(endpoint_error(Status::CONFLICT, "pairing_link_invalid"));
                };
                dest.tls_pin = pin;
                (None, Some(code.to_owned()))
            }
            (Some(username), Some(password), None)
                if !username.is_empty() && username.len() <= 1024 && !password.is_empty() && password.len() <= 8192 =>
            {
                (Some((username, password)), None)
            }
            (None, None, None) => (None, None),
            _ => return Some(endpoint_error(Status::BAD_REQUEST, "invalid")),
        };
        let saved = observed.map_or_else(|| Credential::anonymous(&dest), |(_, saved)| saved);
        let destination_changed = original.as_ref() != Some(&dest);
        let same_origin = original.as_ref().is_some_and(|original| original.origin == dest.origin);
        let same_ssh = original.as_ref().is_some_and(|original| original.ssh == dest.ssh);
        let pairing_requested = pairing.is_some();
        let origin = &dest.origin;
        let known = app.previews.owners.generations.lock().unwrap().get(&id).cloned();
        let target_identity = same_origin
            .then(|| {
                saved.server_id.clone().or_else(|| {
                    known
                        .as_ref()
                        .filter(|known| pairing_requested && Some(&known.destination()) == original.as_ref())
                        .map(|known| known.server.clone())
                })
            })
            .flatten()
            .or_else(|| body.expected_server_id.clone());
        if body.expected_server_id.as_ref().is_some_and(|requested| {
            Some(requested) != target_identity.as_ref() || same_origin && saved.unbound_ssh(&dest)
        }) {
            return Some(ssh_failure(ssh::Error::Identity));
        }
        let restore_password = login_input.is_none() && !pairing_requested;
        if restore_password && saved.unbound_ssh(&dest) {
            return Some(ssh_failure(ssh::Error::Credentials));
        }
        let forward = if same_origin && same_ssh {
            match app.previews.owners.forward(&id, original.as_ref()?) {
                Ok(forward) => forward,
                Err(error) => return Some(ssh_failure(error)),
            }
        } else if let Some(host) = &dest.ssh {
            if crate::bench::isolated_opencode() {
                return Some(ssh_failure(ssh::Error::Unavailable));
            }
            // A different route gets a private forward; a failed candidate leaves the old one owned.
            Some(Arc::new(ssh::Tunnel::start(host.clone(), dest.origin.clone())))
        } else {
            None
        };
        let mut trial = app.previews.owners.trial(&id, &forward);
        let current = || {
            !admitted.is_cancelled()
                && profile_matches(&app, &id, original.as_ref())
                && enabled(&app)
                && !app.previews.owners.closed.is_cancelled()
                && forward.as_ref().is_none_or(|forward| !forward.failed())
                && !principal.is_cancelled()
        };
        if !current() {
            return None;
        }
        let (client, secret, known_recovery) = if let Some(code) = pairing {
            let client = match pairing_destination(
                &app,
                &dest,
                forward.as_deref(),
                target_identity.as_deref(),
                saved.ssh_key.as_deref().filter(|_| same_ssh),
            )
            .await
            {
                Ok(client) => client,
                Err(error) => return Some(ssh_failure(error)),
            };
            if !current() {
                return None;
            }
            match redeem_pairing(&client, origin, &code, target_identity.as_deref()).await {
                Ok(secret) => (client, secret, false),
                Err(response) => return Some(response),
            }
        } else {
            let (client, legacy_session_valid) =
                match verified_destination(&app, &dest, forward.as_deref(), target_identity.as_deref(), &saved, true)
                    .await
                {
                    Ok(client) => (
                        client,
                        saved.legacy_identity
                            && saved.server_id.is_some()
                            && saved.ssh_key.is_some()
                            && forward.is_some(),
                    ),
                    Err(ssh::Error::Credentials)
                        if saved.legacy_identity && login_input.is_some() && forward.is_some() =>
                    {
                        match forward
                            .as_deref()?
                            .attach_once(
                                super::super::proxy::client_builder(dest.skip, true, dest.tls_pin.as_ref()).await,
                            )
                            .await
                        {
                            Ok(client) => (client, false),
                            Err(error) => return Some(ssh_failure(error)),
                        }
                    }
                    Err(error) => return Some(ssh_failure(error)),
                };
            let known_recovery = match verify_forward(&app, &id, &dest, &saved, &forward).await {
                Ok(()) => false,
                Err(ssh::Error::Credentials) if login_input.is_some() => true,
                Err(error) => return Some(ssh_failure(error)),
            };
            if !current() {
                return None;
            }
            let secret = if let Some((username, password)) = login_input.filter(|_| !legacy_session_valid) {
                let cookie = match login(&client, origin, &username, &password, target_identity.as_deref()).await {
                    Ok(cookie) => cookie,
                    Err(error) => return Some(ssh_failure(error)),
                };
                Secret::Password { username, password, cookie: Some(cookie) }
            } else {
                saved.secret
            };
            (client, secret, known_recovery)
        };
        let mut credential = Credential {
            origin: dest.scope(),
            skip_tls_verify: dest.skip,
            tls_pin: dest.tls_pin.clone(),
            tls_key: None,
            server_id: target_identity.clone(),
            ssh_key: forward.as_deref().and_then(ssh::Tunnel::host_key).map(|key| URL_SAFE_NO_PAD.encode(key)),
            legacy_identity: saved.legacy_identity,
            secret,
        };
        let mut authenticated = auth_status(&client, &dest, &credential).await;
        if restore_password
            && !credential.legacy_identity
            && authenticated == Ok(false)
            && current()
            && let Secret::Password { username, password, cookie } = &mut credential.secret
        {
            *cookie = match login(&client, origin, username, password, target_identity.as_deref()).await {
                Ok(cookie) => Some(cookie),
                Err(error) => return Some(ssh_failure(error)),
            };
            if current() {
                authenticated = auth_status(&client, &dest, &credential).await;
            }
        }
        match authenticated {
            Ok(true) => {}
            Ok(false) => return Some(ssh_failure(ssh::Error::Credentials)),
            Err(error) => return Some(ssh_failure(error)),
        }
        if !current() {
            return None;
        }
        let meta = if body.expected.is_some()
            || body.expected_server_id.is_some()
            || pairing_requested
            || known_recovery
            || dest.ssh.is_some() && !matches!(credential.secret, Secret::None)
        {
            match remote_metadata(&client, &dest, &credential, &credential.cookie()).await {
                Ok(meta)
                    if server_id(&meta)
                        .is_ok_and(|id| target_identity.as_deref().is_none_or(|expected| id == expected)) =>
                {
                    Some(meta)
                }
                Ok(_) => return Some(ssh_failure(ssh::Error::Identity)),
                Err(error) => return Some(ssh_failure(error)),
            }
        } else {
            None
        };
        if !current() {
            return None;
        }
        if let Some(meta) = &meta {
            let old = app.previews.owners.generations.lock().unwrap().get(&id).cloned();
            if let Some(old) = old.filter(|old| {
                same_origin
                    && Some(&old.destination()) == original.as_ref()
                    && server_id(meta).ok() != Some(&old.server)
            }) {
                if !pairing_requested {
                    let _ = app.previews.owners.retire(&id);
                    let _ = erase_credential(&app, &id, Some(&old.identity));
                }
                return Some(ssh_failure(ssh::Error::Identity));
            }
            credential.server_id = server_id(meta).ok().map(str::to_owned);
            credential.legacy_identity = forward.is_some()
                && !meta["capabilities"]
                    .as_array()
                    .is_some_and(|caps| caps.iter().any(|cap| cap == "saved-profile-open"));
        }
        if !matches!(credential.secret, Secret::None) {
            let remote_hostname = meta
                .as_ref()
                .and_then(|m| m["system"]["hostname"].as_str())
                .and_then(crate::shared::os_name::sanitize_hostname);
            let file = credentials_path(&app);
            let _locked = app.previews.owners.credentials.lock().unwrap();
            if !current() {
                return None;
            }
            let mut stored = if std::fs::symlink_metadata(&file).is_ok() {
                read_credential_file(&app).ok()?
            } else {
                json!({"servers":{}})
            };
            let previous = stored["servers"][&id].take();
            // Read now: the connections above taught or corrected it.
            credential.tls_key = dest.tls_pin.as_ref().and_then(codenomad_tls_pin::TlsPin::key);
            stored["servers"][&id] = serde_json::to_value(&credential).ok()?;
            crate::fs_util::private_io::write_private(&file, stored.to_string().as_bytes()).ok()?;
            if (destination_changed || staged.is_some())
                && !commit_pairing_profile(
                    &app,
                    &id,
                    original.as_ref(),
                    &dest,
                    staged.as_ref(),
                    remote_hostname.as_deref(),
                    current,
                )
            {
                if previous.is_null() {
                    stored["servers"].as_object_mut()?.remove(&id);
                } else {
                    stored["servers"][&id] = previous;
                }
                let _ = crate::fs_util::private_io::write_private(&file, stored.to_string().as_bytes());
                return Some(endpoint_error(Status::CONFLICT, "save"));
            }
        }
        if destination_changed {
            app.previews.owners.reconcile(&app);
        }
        if let Some(meta) = meta {
            return Some(
                match publish_generation(
                    &app,
                    &id,
                    dest.clone(),
                    &credential,
                    &meta,
                    credential.cookie(),
                    if destination_changed { None } else { forward.clone() },
                ) {
                    Ok(owner) if body.expected.is_some() => {
                        ([(PROOF, owner.proof.clone()), ("cache-control", "no-store".into())], Json(json!({"ok":true})))
                            .into_response()
                    }
                    Ok(_) => Json(json!({"ok":true})).into_response(),
                    Err(error) => ssh_failure(error),
                },
            );
        }
        app.previews.owners.reconcile(&app);
        trial.keep();
        Some(Json(json!({"ok":true})).into_response())
    };
    let cancel = principal.clone();
    tokio::select! {
        biased;
        _ = cancel.cancelled() => deny(),
        _ = admitted.cancelled() => refused(),
        r = tokio::time::timeout(Duration::from_secs(45), action) => r.ok().flatten().unwrap_or_else(refused),
    }
}
