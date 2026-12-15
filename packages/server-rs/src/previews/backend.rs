//! Saved destination and authenticated server identity for a remote preview generation.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Request,
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use super::ssh;
use crate::{Shared, auth::Principal};

mod credentials;
mod endpoints;
#[cfg(test)]
mod limits_tests;
mod pairing;
#[cfg(test)]
mod pairing_tests;
mod relay;
mod relay_admin;
#[cfg(test)]
mod tests;
mod upstream;

use credentials::{Destination, erase_credential, profile, prune_credentials, saved_origin};
use endpoints::{connect, forget, metadata, probe, ssh_hosts};
pub(crate) use relay::has_event_proof;
pub use upstream::control;
use upstream::{destination_client, verified_destination, verify_forward};

pub const PROOF: &str = "x-codenomad-backend-authority";
pub(crate) const EXPECTED_SERVER: &str = "x-codenomad-expected-server-id";
pub(crate) const IDENTITY_CHALLENGE: &str = "x-codenomad-server-challenge";

#[derive(Default)]
pub struct Owners {
    generations: Mutex<HashMap<String, Arc<Generation>>>,
    mutations: Mutex<HashMap<String, Weak<Lane>>>,
    credentials: Mutex<()>,
    tunnels: Mutex<HashMap<String, (Destination, Arc<ssh::Tunnel>)>>,
    closing_tunnels: Mutex<Vec<(String, Arc<ssh::Tunnel>)>>,
    closed: CancellationToken,
}
#[derive(Default)]
struct Lane {
    serial: tokio::sync::Mutex<()>,
    scope: Mutex<LaneScope>,
}

#[derive(Default)]
struct LaneScope {
    // Fence against the saved profile at admission, absent for a first pairing.
    admitted: Option<(Option<Destination>, CancellationToken)>,
    forgetting: usize,
}

struct Forget<'a>(&'a Lane);
impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.0.scope.lock().unwrap().forgetting -= 1;
    }
}

struct Trial<'a> {
    owners: &'a Owners,
    id: &'a str,
    forward: Option<Arc<ssh::Tunnel>>,
}

impl Trial<'_> {
    fn keep(&mut self) {
        self.forward = None;
    }
}

impl Drop for Trial<'_> {
    fn drop(&mut self) {
        let Some(forward) = &self.forward else { return };
        let attached = self.owners.generations.lock().unwrap().get(self.id).is_some_and(|generation| {
            generation.forward.lock().unwrap().as_ref().is_some_and(|owned| Arc::ptr_eq(owned, forward))
        });
        if attached {
            return;
        }
        let mut tunnels = self.owners.tunnels.lock().unwrap();
        if tunnels.get(self.id).is_some_and(|(_, stored)| Arc::ptr_eq(stored, forward))
            && let Some((_, stored)) = tunnels.remove(self.id)
        {
            self.owners.stop_forward(self.id, stored);
        }
    }
}

impl Lane {
    fn admit(&self, original: Option<&Destination>) -> Option<CancellationToken> {
        let mut scope = self.scope.lock().unwrap();
        if scope.forgetting != 0 {
            return None;
        }
        if let Some((saved, token)) = &scope.admitted {
            if original == saved.as_ref() && !token.is_cancelled() {
                return Some(token.clone());
            }
            token.cancel();
        }
        let token = CancellationToken::new();
        scope.admitted = Some((original.cloned(), token.clone()));
        Some(token)
    }
    fn revoke(&self, current: impl FnOnce(Option<&Destination>) -> bool) {
        let mut scope = self.scope.lock().unwrap();
        if scope.admitted.as_ref().is_some_and(|(original, _)| !current(original.as_ref()))
            && let Some((_, token)) = scope.admitted.take()
        {
            token.cancel();
        }
    }
    fn forget(&self) -> Forget<'_> {
        let mut scope = self.scope.lock().unwrap();
        scope.forgetting += 1;
        if let Some((_, token)) = scope.admitted.take() {
            token.cancel();
        }
        Forget(self)
    }
}
pub struct Generation {
    pub id: String,
    pub origin: Url,
    pub skip_tls: bool,
    tls_pin: Option<codenomad_tls_pin::TlsPin>,
    pub proof: String,
    server: String,
    identity: [u8; 32],
    pub signal: CancellationToken,
    transfers: Mutex<CancellationToken>,
    cookie: Mutex<Option<String>>,
    ssh: Option<String>,
    forward: Mutex<Option<Arc<ssh::Tunnel>>>,
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/backends/{id}/api/meta", get(metadata))
        .route("/api/backends/{id}/api/auth/login", post(connect))
        .route("/api/backends/{id}/{*tail}", axum::routing::any(relay::business))
        .route("/api/remote-servers/probe", post(probe))
        .route("/api/remote-servers/ssh-hosts", get(ssh_hosts))
        .route("/api/remote-servers/{id}/connect", post(connect))
        .route("/api/remote-servers/{id}/browse", post(relay::browse))
        .route("/api/remote-servers/{id}/forget", post(forget))
}
pub fn enabled(app: &crate::App) -> bool {
    app.settings
        .raw_config_owner("ui")
        .is_ok_and(|x| x.get("settings").and_then(|s| s.get("multiBackend")).is_none_or(|value| value == true))
}
pub(crate) fn explicitly_enabled(app: &crate::App) -> bool {
    app.settings
        .raw_config_owner("ui")
        .is_ok_and(|value| value.get("settings").is_some_and(|settings| settings["multiBackend"] == true))
}
pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Profile declarations may retain a pin at its origin, or remove the declaration.
/// Only a verified pairing may install a pin or change one at the same origin.
pub(crate) fn profile_pins_preserved(before: Option<&Value>, after: Option<&Value>) -> bool {
    fn rows(value: Option<&Value>) -> impl Iterator<Item = &Value> {
        value.and_then(Value::as_array).into_iter().flatten()
    }
    let old: std::collections::HashMap<_, _> =
        rows(before).filter_map(|row| row["id"].as_str().map(|id| (id, row))).collect();
    rows(after).all(|row| {
        let prior = row["id"].as_str().and_then(|id| old.get(id));
        if let Some(prior) = prior.filter(|prior| {
            prior["baseUrl"].as_str().and_then(credentials::normalize)
                == row["baseUrl"].as_str().and_then(credentials::normalize)
        }) {
            row["tlsPin"] == prior["tlsPin"]
        } else {
            row["tlsPin"].is_null()
        }
    })
}
pub(crate) fn remote_route(path: &str, method: &Method) -> bool {
    if let Some((id, tail)) = path.strip_prefix("/api/backends/").and_then(|path| path.split_once('/')) {
        return id_ok(id)
            && (relay::allowed(method, &format!("/{tail}")) || method == Method::POST && tail == "api/auth/login");
    }
    if let Some(tail) = path.strip_prefix("/api/remote-servers/") {
        return match *method {
            Method::GET | Method::HEAD => tail == "ssh-hosts",
            Method::POST => {
                tail == "probe"
                    || tail
                        .split_once('/')
                        .is_some_and(|(id, action)| id_ok(id) && matches!(action, "connect" | "browse" | "forget"))
            }
            _ => false,
        };
    }
    false
}
pub fn proof(headers: &HeaderMap) -> Option<&str> {
    if headers.get_all(PROOF).iter().count() != 1 {
        return None;
    }
    headers.get(PROOF)?.to_str().ok()
}
pub fn sound_proof(p: &str) -> bool {
    p.len() == 43 && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub fn refused() -> Response {
    (Status::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":"unreachable"}))).into_response()
}
pub fn guard(app: &Shared, request: &Request) -> bool {
    let h = request.headers();
    let remote = crate::auth::tls::https_only(request);
    if (remote.is_some()
        && (!enabled(app) || request.extensions().get::<crate::auth::remote::BrowserDevice>().is_none()))
        || h.contains_key("x-codenomad-server-request")
        || request.extensions().get::<Principal>().is_none_or(|p| p.0.is_cancelled())
        || h.get_all(header::ORIGIN).iter().count() > 1
        || h.get_all(header::REFERER).iter().count() > 1
    {
        return false;
    }
    if let Some(channel) = remote {
        return h
            .get(header::ORIGIN)
            .map_or_else(|| matches!(*request.method(), Method::GET | Method::HEAD), |h| h == channel.origin.as_str());
    }
    let Some(host) = h.get(header::HOST).and_then(|h| h.to_str().ok()) else { return false };
    if !h.contains_key(header::ORIGIN)
        && !h.contains_key(header::REFERER)
        && request.uri().path().starts_with("/api/backends/")
        && proof(h).is_some_and(sound_proof)
    {
        return true;
    }
    let own = format!("http://{host}");
    h.get(header::ORIGIN).map_or_else(
        || {
            matches!(*request.method(), Method::GET | Method::HEAD)
                && h.get("sec-fetch-site").is_some_and(|v| v == "same-origin")
                && h.get(header::REFERER)
                    .and_then(|h| Url::parse(h.to_str().ok()?).ok())
                    .is_some_and(|u| u.origin().ascii_serialization() == own)
        },
        |source| source == own.as_str(),
    )
}
pub fn deny() -> Response {
    (Status::FORBIDDEN, [(header::CONNECTION, "close")], Json(json!({"error":"auth"}))).into_response()
}

impl Generation {
    fn destination(&self) -> Destination {
        Destination {
            origin: self.origin.clone(),
            skip: self.skip_tls,
            tls_pin: self.tls_pin.clone(),
            ssh: self.ssh.clone(),
        }
    }

    fn same_scope(&self, app: &crate::App) -> bool {
        enabled(app)
            && profile(app, &self.id)
                .is_some_and(|(dest, credential)| dest == self.destination() && credential.digest() == self.identity)
    }

    pub fn current(&self, app: &crate::App) -> bool {
        !self.signal.is_cancelled() && self.same_scope(app)
    }

    pub(super) async fn client(&self, app: &Shared, decode: bool) -> Result<Client, ssh::Error> {
        let dest = self.destination();
        let forward = self.ready_forward(app, &dest).await?;
        destination_client(app, &dest, forward.as_deref(), decode).await
    }

    async fn credential_client(&self, app: &Shared, decode: bool) -> Result<Client, ssh::Error> {
        let dest = self.destination();
        let forward = self.ready_forward(app, &dest).await?;
        let (_, credential) = profile(app, &self.id).ok_or(ssh::Error::Identity)?;
        let client =
            verified_destination(app, &dest, forward.as_deref(), Some(&self.server), &credential, decode).await;
        if matches!(client, Err(ssh::Error::Identity)) {
            self.signal.cancel();
            if let Some(forward) = forward {
                forward.until.cancel();
            }
        }
        client
    }

    async fn ready_forward(&self, app: &Shared, dest: &Destination) -> Result<Option<Arc<ssh::Tunnel>>, ssh::Error> {
        let cached = self.forward.lock().unwrap().clone();
        if dest.ssh.is_none() || cached.as_ref().is_some_and(|forward| !forward.failed()) {
            return Ok(cached);
        }
        let lane = app.previews.owners.lane(&self.id);
        let admitted = lane.admit(Some(dest)).ok_or(ssh::Error::Identity)?;
        let _serialized = lane.serial.lock().await;
        if admitted.is_cancelled() || !self.current(app) {
            return Err(ssh::Error::Network);
        }
        let (_, credential) = profile(app, &self.id).ok_or(ssh::Error::Network)?;
        let forward = app.previews.owners.forward(&self.id, dest)?;
        let _trial = app.previews.owners.trial(&self.id, &forward);
        verify_forward(app, &self.id, dest, &credential, &forward).await?;
        Ok(forward)
    }
    pub fn preview_lifetime(&self) -> CancellationToken {
        self.transfers.lock().unwrap().child_token()
    }
    pub fn detach(&self) {
        let mut previews = self.transfers.lock().unwrap();
        previews.cancel();
        *previews = self.signal.child_token();
    }
}

pub(crate) fn matches_expected_server(app: &crate::App, headers: &HeaderMap) -> bool {
    let mut expected = headers.get_all(EXPECTED_SERVER).iter();
    expected
        .next()
        .is_none_or(|value| expected.next().is_none() && app.meta["serverId"].as_str().is_some_and(|id| value == id))
}
fn identity_answer(challenge: &str, server: &str) -> String {
    let mut sha = Sha256::new();
    sha.update(challenge.as_bytes());
    sha.update(server.as_bytes());
    URL_SAFE_NO_PAD.encode(sha.finalize())
}

pub(crate) fn challenge_answer(app: &crate::App, headers: &HeaderMap) -> Option<String> {
    let challenge = headers.get(IDENTITY_CHALLENGE)?.to_str().ok().filter(|v| sound_proof(v))?;
    Some(identity_answer(challenge, app.meta["serverId"].as_str()?))
}

pub(crate) fn confirm_expected_server(response: &mut Response, answer: Option<String>) {
    if response.status() == Status::OK
        && let Some(answer) = answer
    {
        response.headers_mut().insert(IDENTITY_CHALLENGE, answer.parse().unwrap());
    }
}
impl Owners {
    fn trial<'a>(&'a self, id: &'a str, forward: &Option<Arc<ssh::Tunnel>>) -> Trial<'a> {
        Trial { owners: self, id, forward: forward.clone() }
    }
    fn stop_forward(&self, id: &str, tunnel: Arc<ssh::Tunnel>) {
        tunnel.until.cancel();
        let mut closing = self.closing_tunnels.lock().unwrap();
        closing.retain(|(_, tunnel)| !tunnel.finished());
        closing.push((id.to_owned(), tunnel));
    }

    fn lane(&self, id: &str) -> Arc<Lane> {
        let mut lanes = self.mutations.lock().unwrap();
        if let Some(lane) = lanes.get(id).and_then(Weak::upgrade) {
            return lane;
        }
        lanes.retain(|_, lane| lane.strong_count() > 0);
        let lane = Arc::new(Lane::default());
        lanes.insert(id.to_owned(), Arc::downgrade(&lane));
        lane
    }

    fn forward(&self, id: &str, dest: &Destination) -> Result<Option<Arc<ssh::Tunnel>>, ssh::Error> {
        let Some(host) = &dest.ssh else { return Ok(None) };
        if crate::bench::isolated_opencode() {
            return Err(ssh::Error::Unavailable);
        }
        let mut tunnels = self.tunnels.lock().unwrap();
        if self.closed.is_cancelled() {
            return Err(ssh::Error::Network);
        }
        if let Some((owner, tunnel)) = tunnels.get(id) {
            if owner == dest && !tunnel.failed() {
                return Ok(Some(tunnel.clone()));
            }
        }
        if let Some((_, tunnel)) = tunnels.remove(id) {
            self.stop_forward(id, tunnel);
        }
        let tunnel = Arc::new(ssh::Tunnel::start(host.clone(), dest.origin.clone()));
        tunnels.insert(id.to_owned(), (dest.clone(), tunnel.clone()));
        Ok(Some(tunnel))
    }

    pub fn exact(&self, app: &crate::App, id: &str, proof: &str) -> Option<Arc<Generation>> {
        if !sound_proof(proof) {
            return None;
        }
        let g = self.generations.lock().unwrap().get(id).cloned()?;
        if !g.current(app) {
            g.signal.cancel();
            return None;
        }
        bool::from(g.proof.as_bytes().ct_eq(proof.as_bytes())).then_some(g)
    }
    fn retire(&self, id: &str) -> Option<Arc<ssh::Tunnel>> {
        if let Some(g) = self.generations.lock().unwrap().remove(id) {
            g.signal.cancel();
        }
        let mut active = self.tunnels.lock().unwrap();
        let (_, tunnel) = active.remove(id)?;
        self.stop_forward(id, tunnel.clone());
        Some(tunnel)
    }
    pub fn reconcile(&self, app: &crate::App) {
        let enabled = enabled(app);
        for (id, lane) in self.mutations.lock().unwrap().iter() {
            if let Some(lane) = lane.upgrade() {
                lane.revoke(|original| enabled && pairing::profile_matches(app, id, original));
            }
        }
        self.generations.lock().unwrap().retain(|_, g| {
            let live = g.same_scope(app);
            if !live {
                g.signal.cancel();
                if saved_origin(app, &g.id) != Some(g.destination()) {
                    let _ = erase_credential(app, &g.id, Some(&g.identity));
                }
            }
            live
        });
        let mut tunnels = self.tunnels.lock().unwrap();
        tunnels.retain(|id, (dest, tunnel)| {
            let current = enabled && saved_origin(app, id).as_ref() == Some(dest) && !tunnel.failed();
            if !current {
                self.stop_forward(id, tunnel.clone());
            }
            current
        });
        drop(tunnels);
        prune_credentials(app);
    }
    pub async fn close(&self) -> bool {
        self.closed.cancel();
        for lane in self.mutations.lock().unwrap().values().filter_map(Weak::upgrade) {
            lane.revoke(|_| false);
        }
        for (_, g) in self.generations.lock().unwrap().drain() {
            g.signal.cancel();
        }
        for (id, (_, tunnel)) in self.tunnels.lock().unwrap().drain() {
            self.stop_forward(&id, tunnel);
        }
        let tunnels = std::mem::take(&mut *self.closing_tunnels.lock().unwrap());
        tokio::time::timeout(Duration::from_secs(5), async {
            futures_util::future::join_all(tunnels.iter().map(|(_, tunnel)| tunnel.closed())).await;
        })
        .await
        .is_ok()
    }
}
