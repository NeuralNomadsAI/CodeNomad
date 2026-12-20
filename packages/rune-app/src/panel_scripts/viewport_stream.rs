//! Direct local binary loopback stream for native integration viewports (zero HTTP, zero unsafe).

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
const MAX_FRAME_DIM: u32 = 4096;
const MAX_FRAME_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_STATE_PAYLOAD: usize = 2 * 1024 * 1024;
const INPUT_QUEUE_CAP: usize = 64;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendInput {
    Sent,
    Full,
    Fallback,
}

pub(super) struct DirectStream {
    endpoint: DirectEndpoint,
    /// Conversation whose viewport state offered this stream; inputs from another one never use it.
    session: Option<String>,
    tx: mpsc::Sender<String>,
    /// Cleared when the stream is replaced or closed, so a late packet never lands in the panel.
    live: Arc<AtomicBool>,
    /// The connection task; dropping the stream aborts it with its queued inputs.
    task: tokio::task::AbortHandle,
}

impl Drop for DirectStream {
    fn drop(&mut self) {
        self.live.store(false, Ordering::SeqCst);
        self.task.abort();
    }
}

impl DirectStream {
    pub(super) fn matches(&self, endpoint: &DirectEndpoint, session: Option<&str>) -> bool {
        &self.endpoint == endpoint && self.session.as_deref() == session && !self.tx.is_closed()
    }

    pub(super) fn serves(&self, session: Option<&str>) -> bool {
        self.session.as_deref() == session
    }

    /// Queues `payload` on the stream, reports `Full` under backpressure, or `Fallback` when the
    /// stream is closed or does not advertise this input kind.
    pub(super) fn send_input(&self, payload: &Value) -> SendInput {
        if let Some(inputs) = &self.endpoint.inputs {
            let kind = payload.get("kind").and_then(Value::as_str);
            if !kind.is_some_and(|kind| inputs.iter().any(|allowed| allowed == kind)) {
                return SendInput::Fallback;
            }
        }
        let Ok(mut line) = serde_json::to_string(payload) else {
            return SendInput::Fallback;
        };
        line.push('\n');
        match self.tx.try_send(line) {
            Ok(()) => SendInput::Sent,
            Err(mpsc::error::TrySendError::Full(_)) => SendInput::Full,
            Err(mpsc::error::TrySendError::Closed(_)) => SendInput::Fallback,
        }
    }

    #[cfg(test)]
    pub(super) fn test_stream(
        session: Option<String>,
        tx: mpsc::Sender<String>,
        inputs: Option<Vec<String>>,
    ) -> Self {
        Self {
            endpoint: DirectEndpoint {
                port: 1,
                token: "test".into(),
                inputs,
            },
            session,
            tx,
            live: Arc::new(AtomicBool::new(true)),
            task: tokio::spawn(async {}).abort_handle(),
        }
    }
}

/// Drops `integration`'s stream and the pictures and state it pushed, so the panel falls back to its
/// integration (and shows its own content instead of a frozen frame).
pub(super) fn close(shared: &Shared, integration: &str, no_host: bool) {
    let stream = shared.direct_streams.lock().unwrap().remove(integration);
    if stream.is_some() || no_host {
        drop(stream);
        forget_pictures(shared, integration);
    }
}

/// Drops every stream and every picture and state they or the integration's RPC left.
pub(super) fn reset(shared: &Shared) {
    let streams = std::mem::take(&mut *shared.direct_streams.lock().unwrap());
    drop(streams);
    shared.viewport_rgba.lock().unwrap().clear();
    shared.viewport_frames.lock().unwrap().clear();
    let mut pushed = shared.pushed_states.lock().unwrap();
    pushed.clear();
    shared.viewport_states.lock().unwrap().clear();
    drop(pushed);
    *shared.arrived.lock().unwrap() = true;
}

fn forget_pictures(shared: &Shared, integration: &str) {
    shared.viewport_rgba.lock().unwrap().remove(integration);
    shared.viewport_frames.lock().unwrap().remove(integration);
    // Same lock order as the stream's state packets: pushed states, then the cached state.
    let mut pushed = shared.pushed_states.lock().unwrap();
    pushed.retain(|(key, _)| key != integration);
    shared.viewport_states.lock().unwrap().remove(integration);
    drop(pushed);
    *shared.arrived.lock().unwrap() = true;
}

pub(super) fn ensure_connected(
    shared: &Arc<Shared>,
    integration: &str,
    endpoint: DirectEndpoint,
    session: Option<String>,
    initial_state: Option<Value>,
    wake: codenomad_client::Wake,
) {
    let mut map = shared.direct_streams.lock().unwrap();
    // `closed` is set before the panel's reset takes this lock, so a late answer never outlives the panel.
    if shared.closed.load(Ordering::SeqCst) {
        return;
    }
    if map
        .get(integration)
        .is_some_and(|existing| existing.matches(&endpoint, session.as_deref()))
    {
        if let Some(state) = initial_state {
            shared.publish_viewport_state_if_absent(integration, state);
        }
        return;
    }

    // The map stays locked until the new stream is in place (lock order: streams, then pictures): the previous
    // stream's pictures are cleared before the new one can push its first frame, and nothing interleaves.
    // Includes an RPC picture of a previous host, which must not sit under the new host's controls.
    drop(map.remove(integration));
    forget_pictures(shared, integration);
    // Publish the HTTP snapshot before spawning `run_stream`, so an immediate `TAG_STATE_JSON`
    // push from the direct stream always supersedes it instead of being overwritten by it.
    if let Some(state) = initial_state {
        shared.publish_viewport_state(integration, state);
    }
    let (tx, rx) = mpsc::channel::<String>(INPUT_QUEUE_CAP);
    let live = Arc::new(AtomicBool::new(true));
    let ended = wake.clone();
    let task = tokio::spawn(run_stream(
        shared.clone(),
        integration.to_owned(),
        endpoint.clone(),
        live.clone(),
        rx,
        wake,
    ));
    map.insert(
        integration.to_owned(),
        DirectStream {
            endpoint,
            session,
            tx,
            live: live.clone(),
            task: task.abort_handle(),
        },
    );
    drop(map);

    let shared_ref = shared.clone();
    let key = integration.to_owned();
    platform::spawn(async move {
        let _ = task.await;
        // A redock refresh holds the epoch lock through publication of its initial state.
        // Even a stream that exits immediately must deliver the disconnect after that state.
        let epochs = shared_ref.viewport_epochs.lock().unwrap();
        // Locked while clearing, so a replacing stream cannot publish in between and lose its first frame.
        let mut map = shared_ref.direct_streams.lock().unwrap();
        if map.get(&key).is_some_and(|s| Arc::ptr_eq(&s.live, &live)) {
            map.remove(&key);
            forget_pictures(&shared_ref, &key);
            shared_ref.pushed_states.lock().unwrap().push((key, None));
            drop(map);
            drop(epochs);
            // The host went away on its own: redraw so the panel shows its own content again.
            ended();
        }
    });
}

/// Aborts the writer task with its queued inputs when the stream ends or is cancelled.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run_stream(
    shared: Arc<Shared>,
    integration: String,
    endpoint: DirectEndpoint,
    live: Arc<AtomicBool>,
    mut rx: mpsc::Receiver<String>,
    wake: codenomad_client::Wake,
) -> std::io::Result<()> {
    let integration = integration.as_str();
    let stream = TcpStream::connect(("127.0.0.1", endpoint.port)).await?;
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();

    let mut hs = serde_json::json!({ "token": endpoint.token }).to_string();
    hs.push('\n');
    writer.write_all(hs.as_bytes()).await?;
    writer.flush().await?;

    // A closed stream (panel gone, conversation switched) sends nothing it still had queued.
    let writing = live.clone();
    let _writer = AbortOnDrop(tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if !writing.load(Ordering::SeqCst) || writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            while let Ok(next) = rx.try_recv() {
                if !writing.load(Ordering::SeqCst)
                    || writer.write_all(next.as_bytes()).await.is_err()
                {
                    return;
                }
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    }));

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
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(4));
                if width == 0
                    || height == 0
                    || width > MAX_FRAME_DIM
                    || height > MAX_FRAME_DIM
                    || expected != Some(rgba_len)
                {
                    break;
                }
                let mut rgba = vec![0u8; rgba_len];
                if reader.read_exact(&mut rgba).await.is_err() {
                    break;
                }
                {
                    // Checked under the lock `forget_pictures` takes after clearing `live`.
                    let mut frames = shared.viewport_rgba.lock().unwrap();
                    if !live.load(Ordering::SeqCst) {
                        break;
                    }
                    let entry = frames
                        .entry(integration.to_owned())
                        .or_insert_with(|| (ViewportBuffer::new(), [width, height], 0));
                    entry.0.set_rgba(width, height, rgba);
                    entry.1 = [width, height];
                    entry.2 = seq;
                }
                let render_ms = f64::from(render_ms_x100) / 100.0;
                {
                    let mut states = shared.viewport_states.lock().unwrap();
                    if let Some(cached) = states.get_mut(integration)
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
                    let mut pushed = shared.pushed_states.lock().unwrap();
                    if !live.load(Ordering::SeqCst) {
                        break;
                    }
                    shared
                        .viewport_states
                        .lock()
                        .unwrap()
                        .insert(integration.to_owned(), state.clone());
                    if let Some(existing) = pushed.iter_mut().find(|(key, _)| key == integration) {
                        existing.1 = Some(state);
                    } else {
                        pushed.push((integration.to_owned(), Some(state)));
                    }
                    drop(pushed);
                    *shared.arrived.lock().unwrap() = true;
                    wake();
                }
            }
            _ => break,
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sends_only_advertised_inputs_for_its_conversation() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let endpoint = DirectEndpoint::from_state(
            &json!({ "direct_stream": { "port": 1, "token": "t", "inputs": ["orbit"] } }),
        )
        .unwrap();
        let (tx, mut rx) = mpsc::channel(INPUT_QUEUE_CAP);
        let stream = DirectStream {
            endpoint,
            session: Some("a".into()),
            tx,
            live: Arc::new(AtomicBool::new(true)),
            task: tokio::spawn(async {}).abort_handle(),
        };
        assert_eq!(
            stream.send_input(&json!({ "kind": "orbit" })),
            SendInput::Sent
        );
        assert_eq!(
            stream.send_input(&json!({ "kind": "stop" })),
            SendInput::Fallback
        );
        assert!(stream.serves(Some("a")) && !stream.serves(Some("b")));
        assert_eq!(rx.try_recv().unwrap(), "{\"kind\":\"orbit\"}\n");
        assert!(rx.try_recv().is_err());

        // Under backpressure, the bounded input channel reports Full (not Fallback) so callers drop
        // excess inputs cleanly instead of spawning out-of-order HTTP RPC storms.
        for _ in 0..INPUT_QUEUE_CAP {
            assert_eq!(
                stream.send_input(&json!({ "kind": "orbit" })),
                SendInput::Sent
            );
        }
        assert_eq!(
            stream.send_input(&json!({ "kind": "orbit" })),
            SendInput::Full
        );

        // Once the stream closes, send_input reports Fallback so callers route through HTTP.
        drop(rx);
        assert_eq!(
            stream.send_input(&json!({ "kind": "orbit" })),
            SendInput::Fallback
        );
    }

    #[test]
    fn coalesces_pushed_states_and_rejects_frames_over_max_dimension() {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let send_bad_frame = |width: u32, height: u32, states: bool| async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let server = tokio::spawn(async move {
                    let (stream, _) = listener.accept().await.unwrap();
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    let _handshake = lines.next_line().await.unwrap().unwrap();

                    if states {
                        let write_state = |body: &[u8]| {
                            let mut pkt = Vec::with_capacity(5 + body.len());
                            pkt.push(TAG_STATE_JSON);
                            pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
                            pkt.extend_from_slice(body);
                            pkt
                        };
                        writer.write_all(&write_state(br#"{"seq":1}"#)).await.unwrap();
                        writer.write_all(&write_state(br#"{"seq":2}"#)).await.unwrap();
                        writer.flush().await.unwrap();
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                    }

                    let rgba_len = (width as usize) * (height as usize) * 4;
                    let payload_len = (FRAME_META_LEN + rgba_len) as u32;
                    let mut pkt = Vec::with_capacity(5 + payload_len as usize);
                    pkt.push(TAG_FRAME_RGBA8);
                    pkt.extend_from_slice(&payload_len.to_le_bytes());
                    let mut meta = [0u8; FRAME_META_LEN];
                    meta[0..8].copy_from_slice(&1u64.to_le_bytes());
                    meta[8..12].copy_from_slice(&width.to_le_bytes());
                    meta[12..16].copy_from_slice(&height.to_le_bytes());
                    pkt.extend_from_slice(&meta);
                    pkt.resize(pkt.len() + rgba_len, 0xAA);
                    let _ = writer.write_all(&pkt).await;
                    let _ = writer.flush().await;
                    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                });

                let shared = Arc::new(Shared::default());
                let endpoint = DirectEndpoint {
                    port,
                    token: "tok".into(),
                    inputs: None,
                };
                let (_tx, rx) = mpsc::channel(INPUT_QUEUE_CAP);
                let live = Arc::new(AtomicBool::new(true));
                let res = run_stream(
                    shared.clone(),
                    "usd".into(),
                    endpoint,
                    live,
                    rx,
                    Arc::new(|| {}),
                )
                .await;
                assert!(res.is_ok());
                server.await.unwrap();
                shared
            };

            // Width > 4096 + state coalescing.
            let shared = send_bad_frame(4097, 1, true).await;
            {
                let pushed = shared.pushed_states.lock().unwrap();
                assert_eq!(
                    pushed.len(),
                    1,
                    "multiple unpolled state pushes for one integration must coalesce, got {pushed:?}"
                );
                assert_eq!(pushed[0].1.as_ref().unwrap()["seq"], 2);
            }
            assert!(
                shared.viewport_rgba.lock().unwrap().is_empty(),
                "frame with width=4097 must be rejected and not stored"
            );

            // Height > 4096 and zero dimensions must also be rejected.
            for (w, h) in [(1u32, 4097u32), (0u32, 16u32), (16u32, 0u32), (0u32, 0u32)] {
                let shared = send_bad_frame(w, h, false).await;
                assert!(
                    shared.viewport_rgba.lock().unwrap().is_empty(),
                    "frame with dimensions {w}x{h} must be rejected"
                );
            }
        });
    }

    #[test]
    fn ensure_connected_seeds_initial_state_before_stream_pushes_supersede_it() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        crate::platform::block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                let _handshake = lines.next_line().await.unwrap().unwrap();

                let body = br#"{"status":"ok","source":"stream","conn":1}"#;
                let mut pkt = Vec::with_capacity(5 + body.len());
                pkt.push(TAG_STATE_JSON);
                pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
                pkt.extend_from_slice(body);
                writer.write_all(&pkt).await.unwrap();
                writer.flush().await.unwrap();

                // Hold connection open until the client closes the stream via reset().
                while let Ok(Some(_)) = lines.next_line().await {}
            });

            let shared = Arc::new(Shared::default());
            let endpoint = DirectEndpoint {
                port,
                token: "tok".into(),
                inputs: None,
            };
            let notify = Arc::new(tokio::sync::Notify::new());
            let wake: codenomad_client::Wake = {
                let signal = notify.clone();
                Arc::new(move || signal.notify_one())
            };

            {
                let _epochs = shared.viewport_epochs.lock().unwrap();
                ensure_connected(
                    &shared,
                    "usd",
                    endpoint.clone(),
                    Some("ses-1".into()),
                    Some(json!({ "status": "ok", "source": "http" })),
                    wake.clone(),
                );
            }

            crate::files::test_http::settle_until(&notify, "direct stream state", || {
                shared
                    .viewport_states
                    .lock()
                    .unwrap()
                    .get("usd")
                    .and_then(|v| v["source"].as_str())
                    == Some("stream")
            })
            .await;

            {
                let pushed = shared.pushed_states.lock().unwrap();
                let states = shared.viewport_states.lock().unwrap();
                assert_eq!(states["usd"]["source"], "stream");
                assert_eq!(states["usd"]["conn"], 1);
                assert_eq!(pushed.len(), 1);
                assert_eq!(pushed[0].1.as_ref().unwrap()["source"], "stream");
                assert_eq!(pushed[0].1.as_ref().unwrap()["conn"], 1);
            }

            // A redundant refresh matching the already-live stream must not overwrite live state.
            ensure_connected(
                &shared,
                "usd",
                endpoint,
                Some("ses-1".into()),
                Some(json!({ "status": "ok", "source": "stale-http" })),
                wake,
            );
            {
                let pushed = shared.pushed_states.lock().unwrap();
                let states = shared.viewport_states.lock().unwrap();
                assert_eq!(states["usd"]["source"], "stream");
                assert_eq!(pushed.len(), 1);
                assert_eq!(pushed[0].1.as_ref().unwrap()["source"], "stream");
            }

            reset(&shared);
            server.await.unwrap();
        });
    }
}
