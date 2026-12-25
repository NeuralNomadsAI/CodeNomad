use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// A server that pings, every five seconds, is gone after this long without a frame.
const SILENCE: Duration = Duration::from_secs(12);
const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Minimal RFC 3174 SHA-1 used exclusively for the RFC 6455 `Sec-WebSocket-Accept` digest.
pub(super) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.as_bytes());
    input.extend_from_slice(WS_GUID);
    STANDARD.encode(sha1(&input))
}

pub(super) async fn write_masked_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut mask = [0u8; 4];
    getrandom::fill(&mut mask).map_err(|_| std::io::Error::other("rng failed"))?;
    let mut header = Vec::with_capacity(14 + payload.len());
    header.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len < 126 {
        header.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        header.push(0x80 | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(0x80 | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    header.extend_from_slice(&mask);
    for (i, &byte) in payload.iter().enumerate() {
        header.push(byte ^ mask[i & 3]);
    }
    writer.write_all(&header).await?;
    writer.flush().await
}

enum RawFrame {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    Close(u16, String),
    Invalid,
}

async fn read_next_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    fragment_buf: &mut Vec<u8>,
    in_fragment: &mut bool,
) -> std::io::Result<RawFrame> {
    loop {
        let mut head = [0u8; 2];
        reader.read_exact(&mut head).await?;
        let fin = (head[0] & 0x80) != 0;
        let rsv = head[0] & 0x70;
        let opcode = head[0] & 0x0F;
        let masked = (head[1] & 0x80) != 0;
        if rsv != 0 || masked {
            return Ok(RawFrame::Invalid);
        }
        let len_code = head[1] & 0x7F;
        let len: usize = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext).await?;
            u16::from_be_bytes(ext) as usize
        } else {
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext).await?;
            let raw = u64::from_be_bytes(ext);
            if raw > LIVE_VOICE_PROVIDER_BYTES as u64 {
                return Ok(RawFrame::Invalid);
            }
            raw as usize
        };
        if len > LIVE_VOICE_PROVIDER_BYTES {
            return Ok(RawFrame::Invalid);
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            reader.read_exact(&mut payload).await?;
        }
        match opcode {
            0x8 => {
                if !fin || len > 125 {
                    return Ok(RawFrame::Invalid);
                }
                if payload.len() == 1 {
                    return Ok(RawFrame::Invalid);
                }
                let (code, reason) = if payload.len() >= 2 {
                    let code = u16::from_be_bytes([payload[0], payload[1]]);
                    let Ok(reason) = String::from_utf8(payload[2..].to_vec()) else {
                        return Ok(RawFrame::Invalid);
                    };
                    (code, reason)
                } else {
                    (1005, String::new())
                };
                return Ok(RawFrame::Close(code, reason));
            }
            0x9 => {
                if !fin || len > 125 {
                    return Ok(RawFrame::Invalid);
                }
                return Ok(RawFrame::Ping(payload));
            }
            0xA => {
                if !fin || len > 125 {
                    return Ok(RawFrame::Invalid);
                }
                return Ok(RawFrame::Pong);
            }
            0x1 => {
                if *in_fragment {
                    return Ok(RawFrame::Invalid);
                }
                if fin {
                    let Ok(text) = String::from_utf8(payload) else {
                        return Ok(RawFrame::Invalid);
                    };
                    return Ok(RawFrame::Text(text));
                }
                fragment_buf.clear();
                fragment_buf.extend_from_slice(&payload);
                *in_fragment = true;
            }
            0x0 => {
                if !*in_fragment {
                    return Ok(RawFrame::Invalid);
                }
                if fragment_buf.len().saturating_add(payload.len()) > LIVE_VOICE_PROVIDER_BYTES {
                    return Ok(RawFrame::Invalid);
                }
                fragment_buf.extend_from_slice(&payload);
                if fin {
                    *in_fragment = false;
                    let bytes = std::mem::take(fragment_buf);
                    let Ok(text) = String::from_utf8(bytes) else {
                        return Ok(RawFrame::Invalid);
                    };
                    return Ok(RawFrame::Text(text));
                }
            }
            _ => return Ok(RawFrame::Invalid),
        }
    }
}

pub(super) fn connect_task<E: Send + 'static>(
    backend: &Backend,
    wire: Wire<E>,
    wake: Wake,
) -> (
    Receiver<E>,
    Sender<OutboundCommand>,
    Box<dyn FnOnce() + Send>,
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>,
) {
    let (event_tx, event_rx) = bounded(128);
    let (cmd_tx, cmd_rx) = bounded::<OutboundCommand>(128);
    let (cancel_tx, cancel_rx) = bounded::<()>(1);
    let backend = backend.clone();
    let task = Box::pin(async move {
        let closed = wire.closed;
        let reason = futures_lite::future::or(
            run_socket(&backend, wire, &event_tx, &cmd_rx, &wake),
            async {
                let _ = cancel_rx.recv().await;
                LiveVoiceCloseReason::Stopped
            },
        )
        .await;
        let _ = event_tx.send(closed(reason)).await;
        wake();
    });
    let close: Box<dyn FnOnce() + Send> = Box::new(move || {
        cancel_tx.close();
    });
    (event_rx, cmd_tx, close, task)
}

async fn run_socket<E>(
    backend: &Backend,
    wire: Wire<E>,
    event_tx: &Sender<E>,
    cmd_rx: &Receiver<OutboundCommand>,
    wake: &Wake,
) -> LiveVoiceCloseReason {
    let url_str = format!("{}{LIVE_VOICE_PATH}?{}", backend.base, wire.query);
    let Ok(parsed) = reqwest::Url::parse(&url_str) else {
        return LiveVoiceCloseReason::Connection;
    };
    let origin = parsed.origin().ascii_serialization();
    let mut nonce = [0u8; 16];
    if getrandom::fill(&mut nonce).is_err() {
        return LiveVoiceCloseReason::Connection;
    }
    let ws_key = STANDARD.encode(nonce);
    let expected_accept = accept_key(&ws_key);

    let request = backend.client.get(url_str);
    // A saved server's relay request already names the local origin with its proof.
    let request = if backend.client.relayed() {
        request
    } else {
        request.header(reqwest::header::ORIGIN, origin)
    };
    let request = request
        .header(reqwest::header::CONNECTION, "Upgrade")
        .header(reqwest::header::UPGRADE, "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &ws_key);
    let establish = Duration::from_millis(LIVE_VOICE_ESTABLISH_MS);
    let Ok(Ok(response)) = tokio::time::timeout(establish, request.send()).await else {
        return LiveVoiceCloseReason::Connection;
    };

    if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        return match response.status() {
            reqwest::StatusCode::SERVICE_UNAVAILABLE => LiveVoiceCloseReason::Unconfigured,
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::CONFLICT => {
                LiveVoiceCloseReason::Busy
            }
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
                LiveVoiceCloseReason::Revoked
            }
            _ => LiveVoiceCloseReason::Connection,
        };
    }

    let accept_ok = response
        .headers()
        .get("sec-websocket-accept")
        .and_then(|v| v.to_str().ok())
        == Some(expected_accept.as_str());
    if !accept_ok {
        return LiveVoiceCloseReason::Connection;
    }

    let Ok(upgraded) = response.upgrade().await else {
        return LiveVoiceCloseReason::Connection;
    };
    let (mut reader, mut writer) = tokio::io::split(upgraded);
    if let Some(connected) = wire.connected {
        if event_tx.send(connected).await.is_err() {
            return LiveVoiceCloseReason::Stopped;
        }
        wake();
    }

    enum ControlOut {
        Pong(Vec<u8>),
        CloseEcho(u16),
    }
    let (ctrl_tx, ctrl_rx) = bounded::<ControlOut>(8);
    let write_cmd_rx = cmd_rx.clone();
    let drops_unsent = wire.queue_until_open;
    let write_task = tokio::spawn(async move {
        loop {
            enum Out {
                Cmd(Result<OutboundCommand, async_channel::RecvError>),
                Ctrl(Result<ControlOut, async_channel::RecvError>),
            }
            let next =
                futures_lite::future::or(async { Out::Cmd(write_cmd_rx.recv().await) }, async {
                    Out::Ctrl(ctrl_rx.recv().await)
                })
                .await;
            match next {
                Out::Cmd(Ok(OutboundCommand::Text(text)))
                    if !(drops_unsent && write_cmd_rx.is_closed()) =>
                {
                    if write_masked_frame(&mut writer, 0x1, text.as_bytes())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Out::Cmd(_) => {
                    let _ = write_masked_frame(&mut writer, 0x8, &1000u16.to_be_bytes()).await;
                    break;
                }
                Out::Ctrl(Ok(ControlOut::Pong(payload))) => {
                    if write_masked_frame(&mut writer, 0xA, &payload)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Out::Ctrl(Ok(ControlOut::CloseEcho(code))) => {
                    let payload = if code == 1005 {
                        Vec::new()
                    } else {
                        code.to_be_bytes().to_vec()
                    };
                    let _ = write_masked_frame(&mut writer, 0x8, &payload).await;
                    break;
                }
                Out::Ctrl(Err(_)) => break,
            }
        }
    });

    let mut fragment_buf = Vec::new();
    let mut in_fragment = false;
    let mut pinged = false;
    let close_reason = loop {
        let next = read_next_frame(&mut reader, &mut fragment_buf, &mut in_fragment);
        let frame = if pinged {
            match tokio::time::timeout(SILENCE, next).await {
                Ok(frame) => frame,
                Err(_) => break LiveVoiceCloseReason::Connection,
            }
        } else {
            next.await
        };
        match frame {
            Ok(RawFrame::Text(text)) => {
                let Some(parsed) = (wire.parse)(&text) else {
                    break LiveVoiceCloseReason::InvalidMessage;
                };
                if event_tx.send(parsed).await.is_err() {
                    break LiveVoiceCloseReason::Stopped;
                }
                wake();
            }
            Ok(RawFrame::Ping(payload)) => {
                pinged = true;
                let _ = ctrl_tx.try_send(ControlOut::Pong(payload));
            }
            Ok(RawFrame::Pong) => {}
            Ok(RawFrame::Close(code, reason)) => {
                let _ = ctrl_tx.try_send(ControlOut::CloseEcho(code));
                break LiveVoiceCloseReason::from_close_frame(code, &reason);
            }
            Ok(RawFrame::Invalid) => break LiveVoiceCloseReason::InvalidMessage,
            Err(_) => break LiveVoiceCloseReason::Connection,
        }
    };
    ctrl_tx.close();
    let _ = tokio::time::timeout(Duration::from_millis(150), write_task).await;
    close_reason
}
