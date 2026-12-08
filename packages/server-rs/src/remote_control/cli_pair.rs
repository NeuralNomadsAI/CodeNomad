//! Local CLI pairing over the application's private loopback HTTP listener.
use std::{
    fs::{self, File},
    io::{self, IsTerminal, Read},
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    Router,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use qrcode::{QrCode, render::unicode};
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use crate::{
    Shared,
    auth::{self, devices::invitations},
    host,
    settings::document::Location,
};

use super::{Manager, lease::OwnerLease, tunnel::START_TIMEOUT};

const PATH: &str = "/api/remote-control/local-pair";
const PROOF: &str = "x-codenomad-local-pair";
const RECORD: &str = "remote-control-cli.json";
const MAX_REPLY: usize = 32 * 1024;
const MAX_REQUEST: usize = 1024;
pub(super) const NO_SERVER: &str = "No running Remote Control tunnel for this configuration";
const WRITE_UNCONFIRMED: &str =
    "Invitation change outcome is unknown. Check with `codenomad-rs pair --invites` using the same configuration.";

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Pair,
    Invite { name: String, days: u8 },
    Invites,
    RevokeInvite { name: String, with_devices: bool },
}

impl Operation {
    fn writes_invitation(&self) -> bool {
        matches!(self, Self::Invite { .. } | Self::RevokeInvite { .. })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Record {
    port: u16,
    secret: [u8; 32],
}

impl Record {
    // The secret stays in the profile. A stale record whose port was reused
    // cannot cause the CLI to trust a replacement listener's pairing link.
    fn proof(&self, domain: &[u8], nonce: &[u8; 32], body: &[u8]) -> hmac::Tag {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &self.secret);
        let mut mac = hmac::Context::with_key(&key);
        mac.update(domain);
        mac.update(nonce);
        mac.update(body);
        mac.sign()
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

pub(super) struct Registration {
    path: PathBuf,
    record: Record,
    lease: OwnerLease,
}

impl Registration {
    pub(super) fn publish(lease: &OwnerLease, data: &Path, port: u16) -> io::Result<Self> {
        let _guard = lease.lock_mutex_file()?;
        if !lease.is_owner() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Remote Control lease is held by another process",
            ));
        }
        let path = data.join(RECORD);
        let record = Record { port, secret: random()? };
        auth::tls::write_private(&path, &serde_json::to_vec(&record)?)?;
        Ok(Self { path, record, lease: lease.clone() })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let Ok(_guard) = self.lease.lock_mutex_file() else {
            return;
        };
        if read_record_file(&self.path).is_ok_and(|current| bool::from(current.secret.ct_eq(&self.record.secret))) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("Secure random source unavailable"))?;
    Ok(bytes)
}

fn decode(value: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    (URL_SAFE_NO_PAD.decode_slice(value, &mut bytes).ok()? == bytes.len()).then_some(bytes)
}

fn authorized(record: &Record, req: &axum::http::request::Parts, body: &[u8]) -> Option<[u8; 32]> {
    let headers = &req.headers;
    if !req.extensions.get::<ConnectInfo<SocketAddr>>().is_some_and(|peer| peer.0.ip().to_canonical().is_loopback())
        || req.extensions.get::<auth::tls::Channel>().is_some()
        || headers.get_all(header::HOST).iter().count() != 1
        || headers.get(header::HOST).is_none_or(|host| host != record.host().as_str())
        || ["cookie", "x-codenomad-server-request", "origin", "referer", "sec-fetch-site"]
            .iter()
            .any(|name| headers.contains_key(*name))
        || headers.get_all(PROOF).iter().count() != 1
    {
        return None;
    }
    let (nonce, proof) = headers.get(PROOF)?.to_str().ok()?.split_once('.')?;
    let (nonce, proof) = (decode(nonce)?, decode(proof)?);
    bool::from(record.proof(b"request", &nonce, body).as_ref().ct_eq(&proof)).then_some(nonce)
}

/// Mounted only on the local HTTP listener, outside the UI session gate.
pub fn routes() -> Router<Shared> {
    Router::new().route(PATH, post(handle))
}

async fn handle(State(app): State<Shared>, req: Request) -> Response {
    let private = [(header::CACHE_CONTROL, "no-store")];
    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_REQUEST).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, private).into_response();
    };
    let (record, nonce, operation) = {
        let state = app.remote_control.state.lock().unwrap();
        let Some(record) = state.cli_pairing.as_ref().map(|registration| &registration.record) else {
            return (StatusCode::NOT_FOUND, private).into_response();
        };
        let Some(nonce) = authorized(record, &parts, &body) else {
            return (StatusCode::FORBIDDEN, private).into_response();
        };
        let operation = if body.is_empty() { Ok(Operation::Pair) } else { serde_json::from_slice(&body) };
        let Ok(operation) = operation else {
            return signed_reply(record, &nonce, Err("Invalid local pair request".into()));
        };
        if matches!(operation, Operation::Pair) {
            return signed_reply(record, &nonce, Manager::issue_cli_pairing(&app, &state).map_err(str::to_owned));
        }
        (record.clone(), nonce, operation)
    };
    let result = manage_invites(app, operation, record.clone()).await;
    signed_reply(&record, &nonce, result)
}

fn signed_reply(record: &Record, nonce: &[u8; 32], result: Result<Value, String>) -> Response {
    let body = serde_json::to_vec(&result).expect("pairing reply serializes");
    let proof = URL_SAFE_NO_PAD.encode(record.proof(b"reply", nonce, &body).as_ref());
    ([(header::CACHE_CONTROL, "no-store"), (header::CONTENT_TYPE, "application/json")], [(PROOF, proof)], body)
        .into_response()
}

async fn manage_invites(app: Shared, operation: Operation, record: Record) -> Result<Value, String> {
    tokio::spawn(async move {
        let devices = app.devices.as_ref().ok_or("Remote Control registry unavailable")?;
        if devices.lock().unwrap().disabled_by_admin {
            return Err(super::REMOTE_CONTROL_DISABLED.into());
        }
        let lease = app.remote_control.lease.read().unwrap().clone();
        let guard_lease = lease.clone();
        // Keep ownership serialized with handoff until the registry operation settles,
        // even if the CLI has disconnected.
        let _guard = tokio::task::spawn_blocking(move || guard_lease.lock_mutex_file())
            .await
            .map_err(|_| "Could not check the Remote Control launch lease")?
            .map_err(|_| "Could not lock the Remote Control launch lease")?;
        let current_url = || {
            let state = app.remote_control.state.lock().unwrap();
            if !lease.is_owner()
                || !state.cli_pairing.as_ref().is_some_and(|active| active.record.secret == record.secret)
            {
                return Err(NO_SERVER);
            }
            Manager::cli_tunnel_url(&state).map(str::to_owned)
        };
        let url = current_url()?;
        let writes = operation.writes_invitation();
        let result = match operation {
            Operation::Invite { name, days } => invitations::create(devices, &url, name, days).await,
            Operation::Invites => invitations::list(devices).await,
            Operation::RevokeInvite { name, with_devices } => invitations::revoke(&app, name, with_devices).await,
            Operation::Pair => unreachable!("ordinary pairing is issued under the tunnel state lock"),
        };
        if writes && result.is_ok() && current_url().is_err() {
            return Err("Remote Control ownership changed; check the invitation list after reconnecting".into());
        }
        result
    })
    .await
    .map_err(|_| "Local invitation task failed")?
}

pub async fn command(location: &Location, operation: Operation) -> Result<(), String> {
    let record = read_record(&location.base).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData => NO_SERVER.to_owned(),
        _ => format!("Could not read the local pair registration: {err}"),
    })?;
    let prints_link = matches!(operation, Operation::Pair | Operation::Invite { .. });
    if prints_link && !io::stdout().is_terminal() {
        return Err(if matches!(operation, Operation::Pair) {
            terminal_hint(location)
        } else {
            "Run pair --invite in a terminal to see the invitation link.".into()
        });
    }
    let result = request(&record, &operation).await?;
    match operation {
        Operation::Pair | Operation::Invite { .. } => print_pairing(&result),
        Operation::Invites => {
            host::line(&serde_json::to_string_pretty(&result).expect("invitation list serializes"));
            Ok(())
        }
        Operation::RevokeInvite { .. } => {
            let count = result["revokedDevices"].as_u64().ok_or("Missing revoked device count")?;
            host::line(&format!("Invitation revoked. Devices revoked: {count}."));
            Ok(())
        }
    }
}

fn read_record_file(path: &Path) -> io::Result<Record> {
    serde_json::from_reader(File::open(path)?.take(1024)).map_err(io::Error::from)
}

fn read_record(data: &Path) -> io::Result<Record> {
    let path = data.join(RECORD);
    let metadata = fs::symlink_metadata(&path)?;
    let owner = crate::shared::data_owner::owned_by_current_user;
    if !metadata.is_file() || !owner(data)? || !owner(&path)? {
        return Err(io::Error::other("Registration must be a private file owned by the server user"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("Registration must be readable by the server user only"));
        }
    }
    read_record_file(&path)
}

async fn request(record: &Record, operation: &Operation) -> Result<Value, String> {
    let body = if matches!(operation, Operation::Pair) {
        Vec::new()
    } else {
        serde_json::to_vec(operation).expect("local pairing operation serializes")
    };
    let nonce = random().map_err(|err| err.to_string())?;
    let proof = URL_SAFE_NO_PAD.encode(record.proof(b"request", &nonce, &body).as_ref());
    let mut credential = HeaderValue::from_str(&format!("{}.{proof}", URL_SAFE_NO_PAD.encode(nonce)))
        .expect("base64url is a valid header value");
    credential.set_sensitive(true);
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "Could not initialize the local pair client")?;
    let host = record.host();
    let unconfirmed = if operation.writes_invitation() { WRITE_UNCONFIRMED } else { NO_SERVER };
    let mut reply = client
        .post(format!("http://{host}{PATH}"))
        .header(header::HOST, host)
        .header(PROOF, credential)
        .body(body)
        .send()
        .await
        .map_err(|err| if err.is_connect() { NO_SERVER } else { unconfirmed })?;
    let proof = reply.headers().get(PROOF).and_then(|h| decode(h.to_str().ok()?)).ok_or(unconfirmed)?;
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| unconfirmed)? {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err(unconfirmed.into());
        }
        body.extend_from_slice(&chunk);
    }
    if !bool::from(record.proof(b"reply", &nonce, &body).as_ref().ct_eq(&proof)) {
        return Err(unconfirmed.into());
    }
    serde_json::from_slice::<Result<Value, String>>(&body).map_err(|_| "Invalid local pair response")?
}

pub async fn start(app: Shared, shutdown: CancellationToken) {
    let started = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return,
        result = tokio::time::timeout(START_TIMEOUT, app.remote_control.start_at_launch(&app)) => result,
    };
    let result = match started {
        Ok(Ok(())) => show_startup_pairing(&app, io::stdout().is_terminal()),
        Ok(Err(message)) => Err(message),
        Err(_) => Err(format!("Timed out waiting for the tunnel. {}", terminal_hint(&app.settings.location))),
    };
    if let Err(message) = result {
        eprintln!("Remote Control startup: {message}");
    }
}

fn show_startup_pairing(app: &Shared, terminal: bool) -> Result<(), String> {
    if terminal {
        let pairing = Manager::issue_cli_pairing(app, &app.remote_control.state.lock().unwrap())?;
        print_pairing(&pairing)
    } else {
        host::line(&terminal_hint(&app.settings.location));
        Ok(())
    }
}

fn terminal_hint(location: &Location) -> String {
    let mut command = String::from("codenomad-rs pair");
    if location.config != Location::resolve("").config {
        let path = location.config.to_string_lossy();
        #[cfg(windows)]
        let quoted = path.replace('\'', "''");
        #[cfg(not(windows))]
        let quoted = path.replace('\'', "'\\''");
        command.push_str(&format!(" --config '{quoted}'"));
    }
    format!("Run `{command}` in a terminal to see a pairing link.")
}

fn print_pairing(pairing: &Value) -> Result<(), String> {
    let url = pairing["url"].as_str().ok_or("Missing pairing link")?;
    let expires = pairing["expiresAt"].as_str().ok_or("Missing pairing expiry")?;
    let qr = QrCode::new(url).map_err(|_| "Could not render the pairing QR code");
    // Pairing links and QR codes are credentials; stdout is their only output.
    let mut output = format!("Remote Control pairing link (expires {expires}):\n{url}");
    if let Ok(qr) = &qr {
        output.push_str("\n\x1b[30;107m"); // Black modules on white, independent of the terminal theme.
        output.push_str(&qr.render::<unicode::Dense1x2>().build());
        output.push_str("\x1b[0m");
    }
    host::line(&output);
    qr.map(|_| ()).map_err(str::to_owned)
}

#[cfg(test)]
mod tests;
