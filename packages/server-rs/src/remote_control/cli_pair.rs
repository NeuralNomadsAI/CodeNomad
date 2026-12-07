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

use crate::{Shared, auth, host, settings::document::Location};

use super::{Manager, tunnel::START_TIMEOUT};

const PATH: &str = "/api/remote-control/local-pair";
const PROOF: &str = "x-codenomad-local-pair";
const RECORD: &str = "remote-control-cli.json";
const MAX_REPLY: usize = 4096;
const NO_SERVER: &str = "No running Remote Control tunnel for this configuration";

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
}

impl Registration {
    pub(super) fn publish(data: &Path, port: u16) -> io::Result<Self> {
        let path = data.join(RECORD);
        let record = Record { port, secret: random()? };
        auth::tls::write_private(&path, &serde_json::to_vec(&record)?)?;
        Ok(Self { path, record })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // The tunnel's launch lease is still held while its registration is removed.
        let _ = fs::remove_file(&self.path);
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

fn authorized(record: &Record, req: &Request) -> Option<[u8; 32]> {
    let headers = req.headers();
    if !req.extensions().get::<ConnectInfo<SocketAddr>>().is_some_and(|peer| peer.0.ip().to_canonical().is_loopback())
        || req.extensions().get::<auth::tls::Channel>().is_some()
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
    bool::from(record.proof(b"request", &nonce, b"").as_ref().ct_eq(&proof)).then_some(nonce)
}

/// Mounted only on the local HTTP listener, outside the UI session gate.
pub fn routes() -> Router<Shared> {
    Router::new().route(PATH, post(|State(app): State<Shared>, req: Request| async move { issue(&app, req) }))
}

fn issue(app: &Shared, req: Request) -> Response {
    let private = [(header::CACHE_CONTROL, "no-store")];
    let state = app.remote_control.state.lock().unwrap();
    let Some(record) = state.cli_pairing.as_ref().map(|registration| &registration.record) else {
        return (StatusCode::NOT_FOUND, private).into_response();
    };
    let Some(nonce) = authorized(record, &req) else {
        return (StatusCode::FORBIDDEN, private).into_response();
    };
    let result = Manager::issue_cli_pairing(app, &state);
    let body = serde_json::to_vec(&result).expect("pairing reply serializes");
    let proof = URL_SAFE_NO_PAD.encode(record.proof(b"reply", &nonce, &body).as_ref());
    (private, [(header::CONTENT_TYPE, "application/json")], [(PROOF, proof)], body).into_response()
}

pub async fn command(location: &Location) -> Result<(), String> {
    let record = read_record(&location.base).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData => NO_SERVER.to_owned(),
        _ => format!("Could not read the local pair registration: {err}"),
    })?;
    if !io::stdout().is_terminal() {
        return Err(terminal_hint(location));
    }
    let pairing = request(&record).await?;
    print_pairing(&pairing)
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

async fn request(record: &Record) -> Result<Value, String> {
    let nonce = random().map_err(|err| err.to_string())?;
    let proof = URL_SAFE_NO_PAD.encode(record.proof(b"request", &nonce, b"").as_ref());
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
    let mut reply = client
        .post(format!("http://{host}{PATH}"))
        .header(header::HOST, host)
        .header(PROOF, credential)
        .send()
        .await
        .map_err(|_| NO_SERVER)?;
    let proof = reply.headers().get(PROOF).and_then(|h| decode(h.to_str().ok()?)).ok_or(NO_SERVER)?;
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| NO_SERVER)? {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err(NO_SERVER.into());
        }
        body.extend_from_slice(&chunk);
    }
    if !bool::from(record.proof(b"reply", &nonce, &body).as_ref().ct_eq(&proof)) {
        return Err(NO_SERVER.into());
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
