//! Direct local binary loopback stream for native integration viewports (zero HTTP, zero unsafe).

use std::sync::Arc;

use codenomad_panel_script::ViewportBuffer;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
};

use super::runtime::Shared;
use crate::platform;

const TAG_FRAME_RGBA8: u8 = 1;
const TAG_STATE_JSON: u8 = 2;
const FRAME_META_LEN: usize = 25;
const MAX_FRAME_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_STATE_PAYLOAD: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DirectEndpoint {
    pub(super) port: u16,
    pub(super) token: String,
    /// Input kinds the integration accepts over the stream; `None` sends every input directly.
    pub(super) inputs: Option<Vec<String>>,
}

impl DirectEndpoint {
    pub(super) fn from_state(value: &Value) -> Option<Self> {
        let obj = value.get("direct_stream")?.as_object()?;
        let port = obj
            .get("port")?
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())?;
        if port == 0 {
            return None;
        }
        let token = obj.get("token")?.as_str()?.trim();
        if token.is_empty() || token.len() > 256 {
            return None;
        }
        let inputs = obj.get("inputs").and_then(Value::as_array).map(|kinds| {
            kinds
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        Some(Self {
            port,
            token: token.to_owned(),
            inputs,
        })
    }
}

pub(super) struct DirectStream {
    endpoint: DirectEndpoint,
    tx: mpsc::UnboundedSender<String>,
}

impl DirectStream {
    pub(super) fn matches(&self, endpoint: &DirectEndpoint) -> bool {
        &self.endpoint == endpoint && !self.tx.is_closed()
    }

    /// Queues `payload` on the stream, or returns false so the caller routes it through the integration.
    pub(super) fn send_input(&self, payload: &Value) -> bool {
        if let Some(inputs) = &self.endpoint.inputs {
            let kind = payload.get("kind").and_then(Value::as_str);
            if !kind.is_some_and(|kind| inputs.iter().any(|allowed| allowed == kind)) {
                return false;
            }
        }
        let Ok(mut line) = serde_json::to_string(payload) else {
            return false;
        };
        line.push('\n');
        self.tx.send(line).is_ok()
    }
}

pub(super) fn ensure_connected(
    shared: &Arc<Shared>,
    integration: &str,
    endpoint: DirectEndpoint,
    wake: codenomad_client::Wake,
) {
    let mut map = shared.direct_streams.lock().unwrap();
    if let Some(existing) = map.get(integration)
        && existing.matches(&endpoint)
    {
        return;
    }

    let (tx, rx) = mpsc::unbounded_channel::<String>();
    map.insert(
        integration.to_owned(),
        DirectStream {
            endpoint: endpoint.clone(),
            tx,
        },
    );
    drop(map);

    let shared_ref = shared.clone();
    let key = integration.to_owned();
    platform::spawn(async move {
        let _ = run_stream(shared_ref.clone(), key.clone(), endpoint.clone(), rx, wake).await;
        let mut map = shared_ref.direct_streams.lock().unwrap();
        if map.get(&key).is_some_and(|s| s.endpoint == endpoint) {
            map.remove(&key);
        }
    });
}

async fn run_stream(
    shared: Arc<Shared>,
    integration: String,
    endpoint: DirectEndpoint,
    mut rx: mpsc::UnboundedReceiver<String>,
    wake: codenomad_client::Wake,
) -> std::io::Result<()> {
    let stream = TcpStream::connect(("127.0.0.1", endpoint.port)).await?;
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();

    let mut hs = serde_json::json!({ "token": endpoint.token }).to_string();
    hs.push('\n');
    writer.write_all(hs.as_bytes()).await?;
    writer.flush().await?;

    let writer_task = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            while let Ok(next) = rx.try_recv() {
                if writer.write_all(next.as_bytes()).await.is_err() {
                    return;
                }
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut header = [0u8; 5];
    loop {
        if reader.read_exact(&mut header).await.is_err() {
            break;
        }
        let tag = header[0];
        let payload_len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;

        match tag {
            TAG_FRAME_RGBA8 => {
                if !(FRAME_META_LEN..=MAX_FRAME_PAYLOAD).contains(&payload_len) {
                    break;
                }
                let mut meta = [0u8; FRAME_META_LEN];
                if reader.read_exact(&mut meta).await.is_err() {
                    break;
                }
                let seq = u64::from_le_bytes([
                    meta[0], meta[1], meta[2], meta[3], meta[4], meta[5], meta[6], meta[7],
                ]);
                let width = u32::from_le_bytes([meta[8], meta[9], meta[10], meta[11]]);
                let height = u32::from_le_bytes([meta[12], meta[13], meta[14], meta[15]]);
                let acc = u32::from_le_bytes([meta[16], meta[17], meta[18], meta[19]]);
                let render_ms_x100 = u32::from_le_bytes([meta[20], meta[21], meta[22], meta[23]]);
                let rgba_len = payload_len - FRAME_META_LEN;
                let expected = (width as usize)
                    .saturating_mul(height as usize)
                    .saturating_mul(4);
                if expected == 0 || rgba_len != expected {
                    break;
                }
                let mut rgba = vec![0u8; rgba_len];
                if reader.read_exact(&mut rgba).await.is_err() {
                    break;
                }
                {
                    let mut frames = shared.viewport_rgba.lock().unwrap();
                    let entry = frames
                        .entry(integration.clone())
                        .or_insert_with(|| (ViewportBuffer::new(), [width, height], 0));
                    entry.0.set_rgba(width, height, rgba);
                    entry.1 = [width, height];
                    entry.2 = seq;
                }
                let render_ms = f64::from(render_ms_x100) / 100.0;
                {
                    let mut states = shared.viewport_states.lock().unwrap();
                    if let Some(cached) = states.get_mut(&integration)
                        && let Some(obj) = cached.as_object_mut()
                    {
                        obj.insert("last_render_ms".into(), Value::from(render_ms));
                        obj.insert("accumulated_frames".into(), Value::from(acc));
                        obj.insert("frame_seq".into(), Value::from(seq));
                    }
                }
                *shared.arrived.lock().unwrap() = true;
                wake();
            }
            TAG_STATE_JSON => {
                if payload_len == 0 || payload_len > MAX_STATE_PAYLOAD {
                    break;
                }
                let mut buf = vec![0u8; payload_len];
                if reader.read_exact(&mut buf).await.is_err() {
                    break;
                }
                if let Ok(state) = serde_json::from_slice::<Value>(&buf) {
                    shared
                        .viewport_states
                        .lock()
                        .unwrap()
                        .insert(integration.clone(), state.clone());
                    shared
                        .pushed_states
                        .lock()
                        .unwrap()
                        .push((integration.clone(), state));
                    *shared.arrived.lock().unwrap() = true;
                    wake();
                }
            }
            _ => break,
        }
    }

    writer_task.abort();
    Ok(())
}
