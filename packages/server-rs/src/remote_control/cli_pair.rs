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
    settings::document::Location,
};

use super::{Manager, lease::OwnerLease, tunnel::START_TIMEOUT};

const PATH: &str = "/api/remote-control/local-pair";
const PROOF: &str = "x-codenomad-local-pair";
const RECORD: &str = "remote-control-cli.json";
const RECORD_LOCK: &str = "remote-control-cli.lock";
const MAX_REPLY: usize = 32 * 1024;
const MAX_REQUEST: usize = 1024;
const NO_TUNNEL: &str = "No running Remote Control tunnel for this configuration";
pub(super) const NO_PAIR_SERVER: &str = "No running Remote Control tunnel or direct HTTPS address for this configuration. Start with `codenomad-rs serve --remote-control` or `codenomad-rs serve --host 0.0.0.0`.";
const WRITE_UNCONFIRMED: &str =
    "Invitation change outcome is unknown. Check with `codenomad-rs pair --invites` using the same configuration.";

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Pair {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        address: Option<String>,
    },
    Invite {
        name: String,
        days: u8,
    },
    Invites,
    RevokeInvite {
        name: String,
        with_devices: bool,
    },
}

impl Operation {
    fn writes_invitation(&self) -> bool {
        matches!(self, Self::Invite { .. } | Self::RevokeInvite { .. })
    }

    fn no_server_error(&self) -> &'static str {
        match self {
            Self::Pair { .. } => NO_PAIR_SERVER,
            Self::Invite { .. } | Self::Invites | Self::RevokeInvite { .. } => NO_TUNNEL,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Record {
    port: u16,
    secret: [u8; 32],
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    tunnel: bool,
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

fn lock_record(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    file.lock()?;
    Ok(file)
}

fn read_existing_record(path: &Path) -> Option<Record> {
    serde_json::from_reader(File::open(path).ok()?.take(1024)).ok()
}

pub(super) struct Registration {
    path: PathBuf,
    lock_path: PathBuf,
    record: Record,
    armed: bool,
}

impl Registration {
    pub(super) fn sync(
        slot: &mut Option<Self>,
        data: &Path,
        port: u16,
        lease: &OwnerLease,
        want_tunnel: bool,
    ) -> io::Result<()> {
        let path = data.join(RECORD);
        let lock_path = data.join(RECORD_LOCK);
        let _guard = lock_record(&lock_path)?;
        let pid = lease.pid();
        let existing = read_existing_record(&path);
        if let Some(mut active) = slot.take() {
            let owns_disk = existing.as_ref().is_some_and(|disk| bool::from(disk.secret.ct_eq(&active.record.secret)));
            if owns_disk {
                if want_tunnel && !lease.is_owner() {
                    *slot = Some(active);
                    return Ok(());
                }
                if !want_tunnel && lease.live_owner().is_some_and(|owner| owner != pid) {
                    let _ = fs::remove_file(&path);
                    active.armed = false;
                    return Ok(());
                }
                if active.record.tunnel == want_tunnel && active.record.port == port && active.record.pid == pid {
                    *slot = Some(active);
                    return Ok(());
                }
                let mut updated = active.record.clone();
                updated.port = port;
                updated.pid = pid;
                updated.tunnel = want_tunnel;
                let write_res = serde_json::to_vec(&updated)
                    .map_err(io::Error::from)
                    .and_then(|bytes| auth::tls::write_private(&path, &bytes));
                match write_res {
                    Ok(()) => {
                        active.record = updated;
                        *slot = Some(active);
                        return Ok(());
                    }
                    Err(err) => {
                        *slot = Some(active);
                        return Err(err);
                    }
                }
            }
            active.armed = false;
        }
        if want_tunnel {
            if !lease.is_owner() {
                return Ok(());
            }
        } else {
            if lease.live_owner().is_some_and(|owner| owner != pid) {
                return Ok(());
            }
            if existing.as_ref().is_some_and(|prev| prev.pid != pid && lease.pid_alive(prev.pid)) {
                return Ok(());
            }
        }
        let record = Record { port, secret: random()?, pid, tunnel: want_tunnel };
        auth::tls::write_private(&path, &serde_json::to_vec(&record)?)?;
        *slot = Some(Self { path, lock_path, record, armed: true });
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Ok(_guard) = lock_record(&self.lock_path) else {
            return;
        };
        if read_existing_record(&self.path).is_some_and(|disk| bool::from(disk.secret.ct_eq(&self.record.secret))) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Only ever returns one of the server's own origins; the request merely picks it.
pub(super) fn select_direct_origin(origins: &[String], raw: &str) -> Result<String, String> {
    if origins.is_empty() {
        return Err(
            "No direct HTTPS address is available for this configuration. Start with `codenomad-rs serve --host 0.0.0.0` (or set `CODENOMAD_ALLOWED_ORIGINS`)."
                .into(),
        );
    }
    let requested = raw.trim().to_ascii_lowercase();
    let wanted = requested.strip_prefix("https://").unwrap_or(&requested);
    let wanted = wanted.strip_suffix('/').unwrap_or(wanted);
    if let Some(exact) = origins.iter().find(|origin| origin.strip_prefix("https://") == Some(wanted)) {
        return Ok(exact.clone());
    }
    let matches: Vec<&String> = origins
        .iter()
        .filter(|origin| {
            reqwest::Url::parse(origin).ok().is_some_and(|url| {
                url.host_str().is_some_and(|host| host == wanted || host.trim_matches(['[', ']']) == wanted)
            })
        })
        .collect();
    match matches.as_slice() {
        [single] => Ok((*single).clone()),
        [] => Err(format!("Unknown direct HTTPS address '{raw}'. Available addresses: {}", origins.join(", "))),
        _ => Err(format!("Ambiguous direct HTTPS address '{raw}'. Specify one of: {}", origins.join(", "))),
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
        let operation =
            if body.is_empty() { Ok(Operation::Pair { address: None }) } else { serde_json::from_slice(&body) };
        let Ok(operation) = operation else {
            return signed_reply(record, &nonce, Err("Invalid local pair request".into()));
        };
        if let Operation::Pair { address } = operation {
            return signed_reply(record, &nonce, Manager::issue_cli_pairing(&app, &state, address.as_deref()));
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
                return Err(NO_TUNNEL);
            }
            Manager::cli_tunnel_url(&state).map(str::to_owned)
        };
        let url = current_url()?;
        let writes = operation.writes_invitation();
        let result = match operation {
            Operation::Invite { name, days } => invitations::create(devices, &url, name, days).await,
            Operation::Invites => invitations::list(devices).await,
            Operation::RevokeInvite { name, with_devices } => invitations::revoke(&app, name, with_devices).await,
            Operation::Pair { .. } => unreachable!("ordinary pairing is issued under the tunnel state lock"),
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
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData => operation.no_server_error().to_owned(),
        _ => format!("Could not read the local pair registration: {err}"),
    })?;
    let prints_link = matches!(operation, Operation::Pair { .. } | Operation::Invite { .. });
    if prints_link && !io::stdout().is_terminal() {
        return Err(if matches!(operation, Operation::Pair { .. }) {
            terminal_hint(location)
        } else {
            "Run pair --invite in a terminal to see the invitation link.".into()
        });
    }
    let result = request(&record, &operation).await?;
    match operation {
        Operation::Pair { .. } | Operation::Invite { .. } => print_pairing(&result, location),
        Operation::Invites => {
            crate::shared::stdout_line(&serde_json::to_string_pretty(&result).expect("invitation list serializes"));
            Ok(())
        }
        Operation::RevokeInvite { .. } => {
            let count = result["revokedDevices"].as_u64().ok_or("Missing revoked device count")?;
            crate::shared::stdout_line(&format!("Invitation revoked. Devices revoked: {count}."));
            Ok(())
        }
    }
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
    serde_json::from_reader(File::open(path)?.take(1024)).map_err(io::Error::from)
}

async fn request(record: &Record, operation: &Operation) -> Result<Value, String> {
    let body = match operation {
        Operation::Pair { address: None } => Vec::new(),
        _ => serde_json::to_vec(operation).expect("local pairing operation serializes"),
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
    let no_server = operation.no_server_error();
    let unconfirmed = if operation.writes_invitation() { WRITE_UNCONFIRMED } else { no_server };
    let mut reply = client
        .post(format!("http://{host}{PATH}"))
        .header(header::HOST, host)
        .header(PROOF, credential)
        .body(body)
        .send()
        .await
        .map_err(|err| if err.is_connect() { no_server } else { unconfirmed })?;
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
        let pairing = Manager::issue_cli_pairing(app, &app.remote_control.state.lock().unwrap(), None)?;
        print_pairing(&pairing, &app.settings.location)
    } else {
        crate::shared::stdout_line(&terminal_hint(&app.settings.location));
        Ok(())
    }
}

pub fn announce_direct_hint(app: &Shared) {
    if !io::stdout().is_terminal() {
        return;
    }
    // Another backend may own the shared registration: `pair` would then reach that one.
    let state = app.remote_control.state.lock().unwrap();
    let registered = state.cli_pairing.is_some();
    let allowed = app.devices.as_ref().is_some_and(|devices| !devices.lock().unwrap().disabled_by_admin);
    drop(state);
    if registered && allowed {
        crate::shared::stdout_line(&terminal_hint(&app.settings.location));
    }
}

fn pair_command(location: &Location) -> String {
    let mut command = String::from("codenomad-rs pair");
    if location.config != Location::resolve("").config {
        let path = location.config.to_string_lossy();
        #[cfg(windows)]
        let quoted = path.replace('\'', "''");
        #[cfg(not(windows))]
        let quoted = path.replace('\'', "'\\''");
        command.push_str(&format!(" --config '{quoted}'"));
    }
    command
}

fn terminal_hint(location: &Location) -> String {
    format!("Run `{}` in a terminal to see a pairing link.", pair_command(location))
}

fn format_pairing(pairing: &Value, location: &Location) -> Result<(String, Result<(), &'static str>), String> {
    let url = pairing["url"].as_str().ok_or("Missing pairing link")?;
    let expires = pairing["expiresAt"].as_str().ok_or("Missing pairing expiry")?;
    let qr = QrCode::new(url).map_err(|_| "Could not render the pairing QR code");
    let direct = pairing["channel"].as_str() == Some("direct");
    let heading = if direct { "Direct HTTPS pairing link" } else { "Remote Control pairing link" };
    // Pairing links and QR codes are credentials; stdout is their only output.
    let mut output = format!("{heading} (expires {expires}):\n{url}");
    if let Ok(qr) = &qr {
        output.push_str("\n\x1b[30;107m"); // Black modules on white, independent of the terminal theme.
        output.push_str(&qr.render::<unicode::Dense1x2>().build());
        output.push_str("\x1b[0m");
    }
    if let Some(others) = pairing["otherOrigins"].as_array().filter(|list| !list.is_empty()) {
        let base = pair_command(location);
        output.push_str("\nOther direct HTTPS addresses:");
        for origin in others.iter().filter_map(Value::as_str) {
            if origin.contains('[') {
                output.push_str(&format!("\n  {base} --address '{origin}'"));
            } else {
                output.push_str(&format!("\n  {base} --address {origin}"));
            }
        }
    }
    Ok((output, qr.map(|_| ())))
}

fn print_pairing(pairing: &Value, location: &Location) -> Result<(), String> {
    let (output, qr) = format_pairing(pairing, location)?;
    crate::shared::stdout_line(&output);
    qr.map_err(str::to_owned)
}

#[cfg(test)]
mod tests;
