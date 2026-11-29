//! Loopback HTTP client and proxy-blocking sandbox for the embedded Hex service,
//! ported from `packages/tauri-app/src-tauri/src/device_speech_hex_http.rs`.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use reqwest::{Client, StatusCode, redirect::Policy};
use serde_json::Value;

const TICK: Duration = Duration::from_millis(25);
const MAX_RESPONSE: usize = 128 * 1024;
const MAX_TRANSCRIPT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexError {
    Unavailable,
    Cancelled,
    Failed,
}

/// Loopback TCP sink bound as `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` for the Hex child
/// so Hex never performs unexpected outbound network requests.
pub(super) struct RejectProxy {
    pub(super) addr: SocketAddr,
    stopped: Arc<AtomicBool>,
}

impl RejectProxy {
    pub(super) fn start() -> Result<Self, HexError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| HexError::Failed)?;
        let addr = listener.local_addr().map_err(|_| HexError::Failed)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let exit = stopped.clone();
        thread::Builder::new()
            .name("rune-hex-reject-proxy".into())
            .spawn(move || {
                while !exit.load(Ordering::Acquire) {
                    if let Err(error) = listener.accept()
                        && error.kind() != io::ErrorKind::Interrupted
                    {
                        break;
                    }
                }
            })
            .map_err(|_| HexError::Failed)?;
        Ok(Self { addr, stopped })
    }
}

impl Drop for RejectProxy {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, TICK);
    }
}

#[derive(Clone)]
pub(super) struct Endpoint {
    client: Client,
    url: String,
    token: String,
    transcription: String,
}

impl Endpoint {
    pub(super) fn from_ready(line: &[u8], child_pid: u32, model: &str) -> Result<Self, HexError> {
        let value: Value = serde_json::from_slice(line).map_err(|_| HexError::Failed)?;
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let api_version = value
            .get("apiVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        let pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
        let raw_url = value.get("url").and_then(Value::as_str).unwrap_or("");
        let token = value.get("token").and_then(Value::as_str).unwrap_or("");

        let port = raw_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|port| port.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .ok_or(HexError::Failed)?;
        let url = format!("http://127.0.0.1:{port}");
        let valid_token = token.strip_prefix("hex_").is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });

        if kind != "ready"
            || api_version != "2"
            || pid != Some(child_pid)
            || raw_url != url
            || !valid_token
        {
            return Err(HexError::Failed);
        }

        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .build()
            .map_err(|_| HexError::Failed)?;
        Ok(Self {
            client,
            transcription: format!("/transcriptions?model={model}&language=auto"),
            url,
            token: token.to_owned(),
        })
    }

    pub(super) async fn health(
        &self,
        version: &str,
        timeout: Duration,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<(), HexError> {
        let value = self.request("/health", None, timeout, cancelled).await?;
        if value.get("apiVersion").and_then(Value::as_str) != Some("2")
            || value.get("version").and_then(Value::as_str) != Some(version)
        {
            return Err(HexError::Failed);
        }
        Ok(())
    }

    pub(super) async fn transcribe(
        &self,
        wav: Vec<u8>,
        timeout: Duration,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<String, HexError> {
        let value = self
            .request(&self.transcription, Some(wav), timeout, cancelled)
            .await?;
        value
            .get("transcript")
            .and_then(Value::as_str)
            .filter(|text| text.len() <= MAX_TRANSCRIPT)
            .map(str::to_owned)
            .ok_or(HexError::Failed)
    }

    async fn request(
        &self,
        path: &str,
        wav: Option<Vec<u8>>,
        timeout: Duration,
        cancelled: &codenomad_client::Receiver<()>,
    ) -> Result<Value, HexError> {
        if cancelled.is_closed() || !cancelled.is_empty() || super::super::is_shutting_down() {
            return Err(HexError::Cancelled);
        }
        let url = format!("{}{path}", self.url);
        let builder = match wav {
            Some(wav) => self
                .client
                .post(url)
                .header("content-type", "audio/wav")
                .body(wav),
            None => self.client.get(url),
        }
        .bearer_auth(&self.token)
        .timeout(timeout);

        let mut response = super::super::cancellable_or_shutdown(cancelled, builder.send())
            .await
            .ok_or(HexError::Cancelled)?
            .map_err(|_| HexError::Failed)?;
        if response.status() != StatusCode::OK {
            return Err(HexError::Failed);
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE as u64)
        {
            return Err(HexError::Failed);
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = super::super::cancellable_or_shutdown(cancelled, response.chunk())
                .await
                .ok_or(HexError::Cancelled)?
                .map_err(|_| HexError::Failed)?;
            let Some(chunk) = chunk else {
                break;
            };
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
                return Err(HexError::Failed);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| HexError::Failed)
    }
}
