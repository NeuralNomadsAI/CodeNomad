//! Saved destination and authenticated server identity for a remote preview generation.
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use super::ssh;
use crate::{Shared, auth::Principal};

mod relay;
pub(crate) use relay::has_event_proof;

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
    admitted: Option<(Destination, CancellationToken)>,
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
    fn admit(&self, target: &Destination) -> Option<CancellationToken> {
        let mut scope = self.scope.lock().unwrap();
        if scope.forgetting != 0 {
            return None;
        }
        if let Some((saved, token)) = &scope.admitted {
            if target == saved && !token.is_cancelled() {
                return Some(token.clone());
            }
            token.cancel();
        }
        let token = CancellationToken::new();
        scope.admitted = Some((target.clone(), token.clone()));
        Some(token)
    }
    fn revoke(&self, current: impl FnOnce(&Destination) -> bool) {
        let mut scope = self.scope.lock().unwrap();
        if scope.admitted.as_ref().is_some_and(|(target, _)| !current(target))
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
    pub proof: String,
    server: String,
    identity: [u8; 32],
    pub signal: CancellationToken,
    transfers: Mutex<CancellationToken>,
    cookie: Mutex<Option<String>>,
    ssh: Option<String>,
    forward: Mutex<Option<Arc<ssh::Tunnel>>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    id: String,
    base_url: String,
    #[serde(default)]
    skip_tls_verify: bool,
    ssh: Option<Ssh>,
}
#[derive(Deserialize)]
struct Ssh {
    host: String,
}
#[derive(Clone, PartialEq, Eq)]
struct Destination {
    origin: Url,
    skip: bool,
    ssh: Option<String>,
}
impl Destination {
    fn scope(&self) -> String {
        let origin = self.origin.origin().ascii_serialization();
        self.ssh.as_ref().map_or_else(|| origin.clone(), |host| format!("ssh:{host}|{origin}"))
    }
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Secret {
    #[serde(skip)]
    None,
    Device {
        cookie: String,
    },
    Session {
        cookie: String,
    },
    Password {
        username: String,
        password: String,
        cookie: Option<String>,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Credential {
    origin: String,
    #[serde(default)]
    skip_tls_verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    legacy_identity: bool,
    secret: Secret,
}
impl Credential {
    fn unbound_ssh(&self, dest: &Destination) -> bool {
        dest.ssh.is_some() && self.server_id.is_none() && !matches!(self.secret, Secret::None)
    }

    fn cookie(&self) -> Option<String> {
        match &self.secret {
            Secret::None => None,
            Secret::Device { cookie } | Secret::Session { cookie } => Some(cookie.clone()),
            Secret::Password { cookie, .. } => cookie.clone(),
        }
    }
    fn digest(&self) -> [u8; 32] {
        let secret = match &self.secret {
            Secret::None => Value::Null,
            Secret::Password { username, password, .. } => json!(["password", username, password]),
            _ => serde_json::to_value(&self.secret).unwrap(),
        };
        Sha256::digest(json!([self.origin, self.skip_tls_verify, secret]).to_string()).into()
    }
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
fn normalize(raw: &str) -> Option<Url> {
    static ORIGIN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)^https?://[^/?#\\\s]+/?$").unwrap());
    if !ORIGIN.is_match(raw) || raw.contains('@') {
        return None;
    }
    let u = Url::parse(raw).ok()?;
    u.host_str().is_some_and(|s| !s.contains('*')).then_some(u)
}
fn saved_origin(app: &crate::App, id: &str) -> Option<Destination> {
    if !id_ok(id) {
        return None;
    }
    destination(&app.settings.private_state_owner("ui").ok()?, id)
}
fn destination(ui: &serde_json::Map<String, Value>, id: &str) -> Option<Destination> {
    let p = ui
        .get("remoteServers")?
        .as_array()?
        .iter()
        .filter_map(|v| serde_json::from_value::<Profile>(v.clone()).ok())
        .find(|p| p.id == id)?;
    Some(Destination { origin: normalize(&p.base_url)?, skip: p.skip_tls_verify, ssh: p.ssh.map(|ssh| ssh.host) })
}
fn profile(app: &crate::App, id: &str) -> Option<(Destination, Credential)> {
    let dest = saved_origin(app, id)?;
    let scope = dest.scope();
    let saved = read_credential_file(app).ok();
    let credential = saved
        .as_ref()
        .and_then(|value| value["servers"].get(id))
        .and_then(|value| serde_json::from_value::<Credential>(value.clone()).ok())
        .filter(|value| value.origin == scope && value.skip_tls_verify == dest.skip);
    let skip_tls_verify = dest.skip;
    Some((
        dest,
        credential.unwrap_or(Credential {
            origin: scope,
            skip_tls_verify,
            server_id: None,
            ssh_key: None,
            legacy_identity: false,
            secret: Secret::None,
        }),
    ))
}
fn credentials_path(app: &crate::App) -> std::path::PathBuf {
    app.settings.location.base.join("remote-server-credentials.json")
}
fn read_credential_file(app: &crate::App) -> Result<Value, ()> {
    use std::io::Read;
    let path = credentials_path(app);
    let file = std::fs::File::open(path).map_err(|_| ())?;
    let mut input = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut input).map_err(|_| ())?;
    if input.len() > 1024 * 1024 {
        return Err(());
    }
    let v: Value = serde_json::from_slice(&input).map_err(|_| ())?;
    if !v["servers"].is_object() {
        return Err(());
    }
    Ok(v)
}
fn erase_credential(app: &crate::App, id: &str, identity: Option<&[u8; 32]>) -> Result<(), ()> {
    let _locked = app.previews.owners.credentials.lock().unwrap();
    let file = credentials_path(app);
    if std::fs::symlink_metadata(&file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(());
    }
    let mut stored = read_credential_file(app)?;
    let servers = stored["servers"].as_object_mut().unwrap();
    let matching = identity.is_none_or(|expected| {
        servers.get(id).is_some_and(|v| {
            serde_json::from_value::<Credential>(v.clone()).is_ok_and(|credential| &credential.digest() == expected)
        })
    });
    if matching && servers.remove(id).is_some() {
        crate::auth::tls::write_private(&file, stored.to_string().as_bytes()).map_err(|_| ())?;
    }
    Ok(())
}

fn prune_credentials(app: &crate::App) {
    let _locked = app.previews.owners.credentials.lock().unwrap();
    let Ok(mut stored) = read_credential_file(app) else { return };
    let Ok(ui) = app.settings.private_state_owner("ui") else { return };
    let Some(servers) = stored["servers"].as_object_mut() else { return };
    let before = servers.len();
    servers.retain(|id, raw| {
        let Ok(value) = serde_json::from_value::<Credential>(raw.clone()) else { return true };
        destination(&ui, id).is_some_and(|dest| value.origin == dest.scope() && value.skip_tls_verify == dest.skip)
    });
    if servers.len() != before {
        let _ = crate::auth::tls::write_private(&credentials_path(app), stored.to_string().as_bytes());
    }
}

impl Generation {
    fn destination(&self) -> Destination {
        Destination { origin: self.origin.clone(), skip: self.skip_tls, ssh: self.ssh.clone() }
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
        let admitted = lane.admit(dest).ok_or(ssh::Error::Identity)?;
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
                lane.revoke(|target| enabled && saved_origin(app, id).as_ref() == Some(target));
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

fn ssh_failure(error: ssh::Error) -> Response {
    let status = match error {
        ssh::Error::Identity => Status::NOT_FOUND,
        ssh::Error::Credentials => Status::CONFLICT,
        _ => Status::BAD_GATEWAY,
    };
    endpoint_error(status, error.code())
}

async fn destination_client(
    app: &Shared,
    dest: &Destination,
    forward: Option<&ssh::Tunnel>,
    decode: bool,
) -> Result<Client, ssh::Error> {
    if let Some(forward) = forward {
        let cell = if decode { &forward.decoded } else { &forward.raw };
        let client = cell
            .get_or_try_init(|| async { forward.attach(super::proxy::client_builder(dest.skip, decode).await).await })
            .await
            .cloned()?;
        if forward.failed() {
            return Err(ssh::Error::Network);
        }
        return Ok(client);
    }
    super::proxy::pinned_client(app, &dest.origin, dest.skip, decode).await.map_err(|_| ssh::Error::Network)
}

async fn verified_destination(
    app: &Shared,
    dest: &Destination,
    forward: Option<&ssh::Tunnel>,
    expected: Option<&str>,
    credential: &Credential,
    decode: bool,
) -> Result<Client, ssh::Error> {
    if let (Some(forward), Some(expected)) = (forward, expected) {
        let client = forward.attach_once(super::proxy::client_builder(dest.skip, decode).await).await?;
        attest_ssh(&client, dest, expected, forward, credential).await?;
        return Ok(client);
    }
    destination_client(app, dest, forward, decode).await
}

async fn metadata(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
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
        let dest = saved_origin(&app, &id)?;
        let admitted = lane.admit(&dest)?;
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
        r = tokio::time::timeout(Duration::from_secs(45),observe) => r.ok().flatten().unwrap_or_else(refused),
    }
}

fn same_forward(a: &Option<Arc<ssh::Tunnel>>, b: &Option<Arc<ssh::Tunnel>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn server_id(meta: &Value) -> Result<&str, ssh::Error> {
    meta["serverId"].as_str().filter(|id| !id.trim().is_empty() && id.len() <= 256).ok_or(ssh::Error::Identity)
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
    Ok(g)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Kind;

    #[tokio::test]
    async fn ssh_connect_browse_and_forget_own_one_exact_forward() {
        let directory = crate::shared::test_dir("ssh-relay");
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            directory.join("config.yaml").to_str().unwrap(),
        ));
        assert!(settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok());
        let server = json!({"id":"build","baseUrl":"http://far.example:9987","ssh":{"host":"fixture"}});
        assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[server]})).is_ok());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, _) = tokio::sync::mpsc::channel(1);
        let app = Arc::new(crate::App::new(
            crate::auth::Auth::new(crate::auth::Settings {
                username: "test".into(),
                password: None,
                file: None,
                cookie: "cn".into(),
                token: false,
                managed_local: false,
                skip: true,
                idle: Duration::from_secs(60),
                absolute: Duration::from_secs(60),
            })
            .unwrap(),
            address.port(),
            directory.clone(),
            directory.clone(),
            false,
            settings,
            json!({"serverId":"host-fixture"}),
            crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
            None,
        ));
        let dest = saved_origin(&app, "build").unwrap();
        let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
        let router = routes()
            .merge(crate::auth::routes())
            .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
            .with_state(app.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{address}");
        let client = Client::builder().no_proxy().build().unwrap();
        let host = format!("{base}/api/remote-servers/build");
        let identity = client.get(format!("{base}/api/auth/status"));
        let challenge = "x".repeat(43);
        let confirmed = identity.try_clone().unwrap().header(IDENTITY_CHALLENGE, &challenge).send().await.unwrap();
        assert_eq!(confirmed.headers()[IDENTITY_CHALLENGE], identity_answer(&challenge, "host-fixture"));
        assert_eq!(identity.header(EXPECTED_SERVER, "other-fixture").send().await.unwrap().status(), Status::NOT_FOUND);
        let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
        let wrong =
            json!({"expected":{"baseUrl":"http://another.example","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
        assert_eq!(connect.try_clone().unwrap().json(&wrong).send().await.unwrap().status(), Status::NOT_FOUND);
        let expected =
            json!({"expected":{"baseUrl":"http://far.example:9987","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
        let mut wrong_identity = expected.clone();
        wrong_identity["expectedServerId"] = json!("another-installation");
        wrong_identity["username"] = json!("fixture");
        wrong_identity["password"] = json!("synthetic-only");
        let stale = connect.try_clone().unwrap().json(&wrong_identity).send().await.unwrap();
        assert_eq!(stale.status(), Status::NOT_FOUND);
        assert_eq!(stale.json::<Value>().await.unwrap()["error"], "unknown_server");
        let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
        let connected = connect.try_clone().unwrap().json(&expected).send().await.unwrap();
        assert_eq!(connected.status(), Status::OK);
        let proof = connected.headers()[PROOF].clone();
        let browse =
            client.post(format!("{host}/browse")).header(header::ORIGIN, &base).json(&json!({})).send().await.unwrap();
        assert_eq!(browse.status(), Status::OK);
        assert_eq!(browse.json::<Value>().await.unwrap()["listing"]["absolute"], "/");
        let relay = format!("{base}/api/backends/build/api");
        let metadata = client
            .get(format!("{relay}/meta"))
            .header(header::ORIGIN, &base)
            .header(PROOF, "bootstrap")
            .send()
            .await
            .unwrap();
        assert_eq!(metadata.status(), Status::OK);
        assert_eq!(metadata.headers()[PROOF], proof);
        let workspace = client.get(format!("{relay}/workspaces")).header(PROOF, proof.clone());
        assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
        let bound = client
            .get(format!("{base}/api/backends/build/workspaces/fixture/instance/api/session/ses_1"))
            .header(PROOF, proof.clone())
            .header("x-codenomad-session-placement", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(bound.status(), Status::OK);
        assert_eq!(bound.headers()["x-codenomad-history-placement"], "fixture");
        assert_eq!(bound.json::<Value>().await.unwrap()["data"]["id"], "ses_1");
        let refused_admin =
            client.get(format!("{relay}/opencode/logs")).header(PROOF, proof.clone()).send().await.unwrap();
        assert_eq!(refused_admin.status(), Status::NOT_FOUND);
        forward.until.cancel();
        forward.closed().await;
        let renewed = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), renewed.clone()));
        assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
        assert_eq!(
            app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).unwrap().proof,
            proof.to_str().unwrap()
        );
        renewed.until.cancel();
        renewed.closed().await;
        let replacement = Arc::new(ssh::tests::fake(dest.origin.clone(), "replacement"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), replacement.clone()));
        let response = workspace.try_clone().unwrap().send().await.unwrap();
        assert!(!response.status().is_success());
        replacement.closed().await;
        assert!(app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).is_none());
        let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, forward.clone()));
        let connected = connect.json(&expected).send().await.unwrap();
        assert_eq!(connected.status(), Status::OK);
        let forgotten = client.get(format!("{relay}/workspaces")).header(PROOF, connected.headers()[PROOF].clone());
        assert_eq!(
            client.post(format!("{host}/forget")).header(header::ORIGIN, &base).send().await.unwrap().status(),
            Status::OK
        );
        tokio::time::timeout(Duration::from_secs(8), forward.closed()).await.unwrap();
        assert_eq!(forgotten.send().await.unwrap().status(), Status::NOT_FOUND);
        let dest = saved_origin(&app, "build").unwrap();
        let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
        legacy.attach(reqwest::Client::builder()).await.unwrap();
        let key = URL_SAFE_NO_PAD.encode(legacy.host_key().unwrap());
        let bound_secret = json!({"servers":{"build":{
            "origin":dest.scope(), "serverId":"fake-ssh", "sshKey":key, "legacyIdentity":true,
        "secret":{"kind":"password","username":"fixture","password":"old-synthetic","cookie":"codenomad_session=synthetic-fixture"}
        }}});
        let mut unbound_secret = bound_secret.clone();
        unbound_secret["servers"]["build"].as_object_mut().unwrap().remove("serverId");
        std::fs::write(credentials_path(&app), unbound_secret.to_string()).unwrap();
        let mut recovering = expected.clone();
        recovering["expectedServerId"] = json!("fake-ssh");
        let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
        assert_eq!(connect.try_clone().unwrap().json(&recovering).send().await.unwrap().status(), Status::NOT_FOUND);
        assert_eq!(connect.try_clone().unwrap().json(&json!({})).send().await.unwrap().status(), Status::CONFLICT);
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), legacy.clone()));
        let mut explicit = expected.clone();
        explicit["username"] = json!("fixture");
        explicit["password"] = json!("synthetic-only");
        assert_eq!(connect.try_clone().unwrap().json(&explicit).send().await.unwrap().status(), Status::CONFLICT);
        legacy.closed().await;
        std::fs::write(credentials_path(&app), bound_secret.to_string()).unwrap();
        let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
        app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, legacy.clone()));
        recovering["username"] = json!("fixture");
        recovering["password"] = json!("synthetic-only");
        let receipt = connect.json(&recovering).send().await.unwrap();
        assert_eq!(receipt.status(), Status::OK);
        let response =
            client.get(format!("{relay}/workspaces")).header(PROOF, &receipt.headers()[PROOF]).send().await.unwrap();
        assert_eq!(response.status(), Status::OK);
        assert!(app.previews.close().await);
        assert!(legacy.finished());
        task.abort();
        let _ = task.await;
        drop(app);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn queued_operations_keep_their_revocable_destination_generation() {
        let lane = Lane::default();
        let a = Destination { origin: Url::parse("http://a.test/").unwrap(), skip: false, ssh: Some("a".into()) };
        let b = Destination { origin: Url::parse("http://b.test/").unwrap(), ..a.clone() };
        let first = lane.admit(&a).unwrap();
        let queued = lane.admit(&a).unwrap();
        lane.revoke(|target| target == &b);
        assert!(first.is_cancelled() && queued.is_cancelled());
        let fresh = lane.admit(&a).unwrap();
        let forgetting = lane.forget();
        assert!(fresh.is_cancelled() && lane.admit(&a).is_none());
        drop(forgetting);
        assert!(!lane.admit(&a).unwrap().is_cancelled());
    }

    #[test]
    fn saved_origins_and_proofs_retain_their_exact_scope() {
        assert_eq!(normalize("HTTPS://127.0.0.1:3000/").unwrap().as_str(), "https://127.0.0.1:3000/");
        for input in [
            "https://localhost/.",
            "https://localhost?",
            "https://localhost#",
            "https://user@localhost",
            "https://localhost\\path",
            "https://*.localhost",
            "file:///C:/test",
        ] {
            assert!(normalize(input).is_none(), "{input}");
        }
        assert!(sound_proof(&"x".repeat(43)));
        assert!(!sound_proof("bootstrap"));
        let mut headers = HeaderMap::new();
        headers.append(PROOF, "bootstrap".parse().unwrap());
        headers.append(PROOF, "other".parse().unwrap());
        assert_eq!(proof(&headers), None);
    }

    #[test]
    fn detach_cancels_existing_transfers_only() {
        let signal = CancellationToken::new();
        let g = Generation {
            id: "fixture".into(),
            origin: normalize("https://127.0.0.1:3000").unwrap(),
            skip_tls: false,
            proof: "x".repeat(43),
            server: "fixture".into(),
            identity: [0; 32],
            transfers: Mutex::new(signal.child_token()),
            signal,
            cookie: Mutex::new(None),
            ssh: None,
            forward: Mutex::new(None),
        };
        let first = g.preview_lifetime();
        g.detach();
        assert!(first.is_cancelled());
        let second = g.preview_lifetime();
        assert!(!second.is_cancelled());
        g.signal.cancel();
        assert!(second.is_cancelled());
    }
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
async fn control_request(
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

fn transport_failure(error: reqwest::Error) -> ssh::Error {
    if is_tls_error(&error) { ssh::Error::Certificate } else { ssh::Error::Network }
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

async fn login(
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

async fn auth_status(client: &Client, dest: &Destination, credential: &Credential) -> Result<bool, ssh::Error> {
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

async fn remote_metadata(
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
async fn attest_before_credentials(client: &Client, dest: &Destination, expected: &str) -> Result<(), ssh::Error> {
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

async fn verify_forward(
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
        forward.attach_once(super::proxy::client_builder(dest.skip, true).await).await?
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
        r = tokio::time::timeout(Duration::from_secs(10),call) => r.ok().flatten(),
    }
}

async fn forget(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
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
}

fn is_tls_error(err: &reqwest::Error) -> bool {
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

async fn probe(State(app): State<Shared>, request: Request) -> Response {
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
    let Ok(client) = super::proxy::pinned_client(&app, &origin, skip, true).await else {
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
            let code = if !skip && is_tls_error(&err) { "tls_error" } else { "unreachable" };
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

async fn ssh_hosts(State(app): State<Shared>, request: Request) -> Response {
    if !guard(&app, &request) {
        return deny();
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
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    base_url: String,
    skip_tls_verify: bool,
    ssh: Option<Ssh>,
}
impl Expected {
    fn matches(&self, dest: &Destination) -> bool {
        normalize(&self.base_url).as_ref() == Some(&dest.origin)
            && self.skip_tls_verify == dest.skip
            && self.ssh.as_ref().map(|ssh| &ssh.host) == dest.ssh.as_ref()
    }
}

fn endpoint_error(status: Status, code: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error":code}))).into_response()
}
async fn connect(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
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
    let Some(dest) = saved_origin(&app, &id) else { return refused() };
    let lane = app.previews.owners.lane(&id);
    let Some(admitted) = lane.admit(&dest) else { return refused() };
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
        let (observed, saved) = profile(&app, &id)?;
        if observed != dest || admitted.is_cancelled() || !enabled(&app) || app.previews.owners.closed.is_cancelled() {
            return None;
        }
        if body.expected.as_ref().is_some_and(|expected| !expected.matches(&dest)) {
            return Some(endpoint_error(Status::NOT_FOUND, "unknown_server"));
        }
        let origin = &dest.origin;
        let (login_input, pairing) = match (body.username, body.password, body.pairing_link) {
            (None, None, Some(link)) if origin.scheme() == "https" && !dest.skip => {
                let marker = format!("{}/remote-pair#", origin.origin().ascii_serialization());
                let Some(code) = link.strip_prefix(&marker).filter(|code| {
                    code.len() == 32 && code.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                }) else {
                    return Some(endpoint_error(Status::CONFLICT, "pairing_expired"));
                };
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
        if body.expected_server_id.as_ref().is_some_and(|requested| {
            saved.server_id.as_ref().is_some_and(|saved| requested != saved) || saved.unbound_ssh(&dest)
        }) {
            return Some(ssh_failure(ssh::Error::Identity));
        }
        if login_input.is_none() && pairing.is_none() && saved.unbound_ssh(&dest) {
            return Some(ssh_failure(ssh::Error::Credentials));
        }
        let forward = match app.previews.owners.forward(&id, &dest) {
            Ok(forward) => forward,
            Err(error) => return Some(ssh_failure(error)),
        };
        let mut trial = app.previews.owners.trial(&id, &forward);
        let target_identity = saved.server_id.clone().or_else(|| body.expected_server_id.clone());
        let mut legacy_session_valid = false;
        let client =
            match verified_destination(&app, &dest, forward.as_deref(), target_identity.as_deref(), &saved, true).await
            {
                Ok(client) => {
                    legacy_session_valid = saved.legacy_identity
                        && saved.server_id.is_some()
                        && saved.ssh_key.is_some()
                        && forward.is_some();
                    client
                }
                Err(ssh::Error::Credentials)
                    if saved.legacy_identity && (login_input.is_some() || pairing.is_some()) && forward.is_some() =>
                {
                    let forward = forward.as_deref()?;
                    match forward.attach_once(super::proxy::client_builder(dest.skip, true).await).await {
                        Ok(client) => client,
                        Err(error) => return Some(ssh_failure(error)),
                    }
                }
                Err(error) if forward.is_some() => return Some(ssh_failure(error)),
                Err(_) => return Some(endpoint_error(Status::BAD_GATEWAY, "unreachable")),
            };
        let current = || {
            !admitted.is_cancelled()
                && saved_origin(&app, &id).as_ref() == Some(&dest)
                && enabled(&app)
                && !app.previews.owners.closed.is_cancelled()
                && forward.as_ref().is_none_or(|forward| !forward.failed())
                && !principal.is_cancelled()
        };
        if !current() {
            return None;
        }
        let known_recovery = match verify_forward(&app, &id, &dest, &saved, &forward).await {
            Ok(()) => false,
            Err(ssh::Error::Credentials) if login_input.is_some() || pairing.is_some() => true,
            Err(error) => return Some(ssh_failure(error)),
        };
        if !current() {
            return None;
        }
        let restore_password = login_input.is_none() && pairing.is_none();
        let secret = match (login_input, pairing) {
            (None, Some(code)) => {
                let request = client
                    .post(origin.join("/api/remote-control/server-pair").ok()?)
                    .header("x-codenomad-server-pairing", "1")
                    .json(&json!({"code":code,"hostName":"CodeNomad"}))
                    .timeout(Duration::from_secs(8));
                let request =
                    if let Some(server) = &target_identity { request.header(EXPECTED_SERVER, server) } else { request };
                let response = match request.send().await {
                    Ok(response) => response,
                    Err(error) => return Some(ssh_failure(transport_failure(error))),
                };
                if !response.status().is_success() {
                    let code = match response.status() {
                        Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED => "pairing_unavailable",
                        Status::TOO_MANY_REQUESTS => "pairing_rate_limited",
                        _ => "pairing_expired",
                    };
                    return Some(endpoint_error(Status::CONFLICT, code));
                }
                let receipt = crate::opencode::read_json(response, 16 * 1024).await.ok()?;
                settle_reused_connection().await;
                let cookie = receipt["credential"].as_str().filter(|s| sound_proof(s))?;
                Secret::Device { cookie: format!("{}={cookie}", crate::auth::devices::COOKIE) }
            }
            (Some(_), None) if legacy_session_valid => saved.secret,
            (Some((username, password)), None) => {
                let cookie = match login(&client, origin, &username, &password, target_identity.as_deref()).await {
                    Ok(cookie) => cookie,
                    Err(error) => return Some(ssh_failure(error)),
                };
                Secret::Password { username, password, cookie: Some(cookie) }
            }
            (None, None) => saved.secret,
            _ => return None,
        };
        let mut credential = Credential {
            origin: dest.scope(),
            skip_tls_verify: dest.skip,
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
            if let Some(old) = old.filter(|old| old.destination() == dest && server_id(meta).ok() != Some(&old.server))
            {
                let _ = app.previews.owners.retire(&id);
                let _ = erase_credential(&app, &id, Some(&old.identity));
                return Some(ssh_failure(ssh::Error::Identity));
            }
            credential.server_id = server_id(meta).ok().map(str::to_owned);
            credential.legacy_identity = forward.is_some()
                && !meta["capabilities"]
                    .as_array()
                    .is_some_and(|caps| caps.iter().any(|cap| cap == "saved-profile-open"));
        }
        if !matches!(credential.secret, Secret::None) {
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
            stored["servers"][&id] = serde_json::to_value(&credential).ok()?;
            crate::auth::tls::write_private(&file, stored.to_string().as_bytes()).ok()?;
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
                    forward.clone(),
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
        r = tokio::time::timeout(Duration::from_secs(45),action) => r.ok().flatten().unwrap_or_else(refused),
    }
}
