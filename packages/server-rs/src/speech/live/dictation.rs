//! Live dictation (`?engine=dictation` on the live voice path): the client streams its microphone
//! and reads the text as it is recognised. It shares the calls' admission and handoff, and has its
//! own slots so that neither ends the other.
use std::{future::Future, pin::Pin};

use futures_util::{StreamExt, stream::SplitStream};
use serde_json::{Map, Value, json};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

use super::{
    super::{
        config::resolve_stt_settings,
        live_transcription::{
            CHUNK, CHUNK_BYTES, Heard, Resampler, append, commit, connect, heard, uses_live_transcription,
        },
        provider::{ProviderError, decode_audio_base64},
        realtime_tts::UpstreamWs,
    },
    Budget, CallGuard, ClientWs, PING_EVERY, WriterCmd, WsWriter, close_client,
    contract::{LiveVoiceClientMessage, LiveVoiceEndReason, read_client_message, read_object},
    secret_needles, send_client_json,
};
use crate::{Shared, auth_types::Principal};

pub(super) const QUERY: &str = "engine=dictation";
/// The app's recording limit: bounds what one dictation can bill and buffer.
const MAX_RECORDING_SECONDS: usize = 120;

type PendingConnect = Pin<Box<dyn Future<Output = Result<UpstreamWs, ProviderError>> + Send>>;

struct Start {
    rate: u64,
    language: Option<String>,
    prompt: Option<String>,
}

fn read_start(message: &Map<String, Value>) -> Option<Start> {
    if !message.keys().all(|key| matches!(key.as_str(), "type" | "sampleRate" | "language" | "prompt")) {
        return None;
    }
    let text = |key: &str| match message.get(key) {
        None => Some(None),
        Some(value) => value.as_str().map(|text| Some(text.to_owned())),
    };
    Some(Start { rate: message.get("sampleRate")?.as_u64()?, language: text("language")?, prompt: text("prompt")? })
}

pub(super) async fn run(
    app: Shared,
    mut client: ClientWs,
    identity: String,
    principal: Principal,
    socket_cancel: Option<CancellationToken>,
) {
    let settings = resolve_stt_settings(&app.settings)
        .ok()
        .filter(|settings| settings.api_key.is_some() && uses_live_transcription(&settings.stt_model));
    let Some(settings) = settings else {
        close_client(&mut client, LiveVoiceEndReason::Unconfigured).await;
        return;
    };
    let Some(slot) = CallGuard::acquire(&app.live_voice.dictations, identity) else {
        close_client(&mut client, LiveVoiceEndReason::Busy).await;
        return;
    };
    let (encoded_key, uri_key) = secret_needles(settings.api_key.as_deref().unwrap_or_default());

    let setup_sleep = tokio::time::sleep(app.live_voice.establish_duration());
    tokio::pin!(setup_sleep);
    let idle_duration = app.live_voice.idle_duration();
    let idle_sleep = tokio::time::sleep(idle_duration);
    tokio::pin!(idle_sleep);
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);

    let mut client_messages = Budget::new(120.0, 120.0);
    let mut client_data = Budget::new((128 * 1024) as f64, (128 * 1024) as f64);
    let mut client_control = Budget::new(20.0, 5.0);
    let mut provider_messages = Budget::new(512.0, 256.0);
    let mut provider_data = Budget::new((1024 * 1024) as f64, (1024 * 1024) as f64);

    let (client_sink, mut client_stream) = client.split();
    let client_writer = WsWriter::spawn(client_sink);
    let client_write_failed = client_writer.failed.clone();
    let emit = |value: Value| send_client_json(&client_writer, &value, &encoded_key, &uri_key);

    let mut pending_connect: Option<PendingConnect> = None;
    let mut upstream_stream: Option<SplitStream<UpstreamWs>> = None;
    let mut upstream_writer: Option<WsWriter> = None;
    let mut upstream_write_failed = CancellationToken::new();
    let shutdown = app.events.shutdown.clone();

    let mut resampler: Option<Resampler> = None;
    // Bytes of audio the client may still send.
    let mut room = 0usize;
    // Resampled audio still to send. The provider drops words fed faster than real time, so what
    // piled up while it connected goes out at the pace it was spoken, and the commit follows it.
    let mut waiting = Vec::new();
    let mut next_append = tokio::time::Instant::now();
    let mut sent = 0usize;
    let (mut finished, mut committed) = (false, false);
    let mut text = String::new();

    let end_reason = 'session: loop {
        let next_upstream = async {
            match upstream_stream.as_mut() {
                Some(ws) => ws.next().await,
                None => std::future::pending().await,
            }
        };
        let next_connect = async {
            match pending_connect.as_mut() {
                Some(future) => future.await,
                None => std::future::pending().await,
            }
        };
        let next_socket_cancel = async {
            match socket_cancel.as_ref() {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };

        let event: Result<(), LiveVoiceEndReason> = tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err(LiveVoiceEndReason::Revoked),
            _ = next_socket_cancel => Err(LiveVoiceEndReason::Revoked),
            _ = shutdown.cancelled() => Err(LiveVoiceEndReason::Stopped),
            _ = client_write_failed.cancelled() => Err(LiveVoiceEndReason::Connection),
            _ = upstream_write_failed.cancelled() => Err(LiveVoiceEndReason::Connection),
            _ = &mut setup_sleep, if upstream_writer.is_none() => Err(LiveVoiceEndReason::SetupTimeout),
            _ = slot.replaced.cancelled() => Err(LiveVoiceEndReason::Busy),
            _ = &mut idle_sleep => Err(LiveVoiceEndReason::Idle),
            _ = tokio::time::sleep_until(next_append), if upstream_writer.is_some() && !waiting.is_empty() => Ok(()),
            _ = ping.tick() => {
                let _ = client_writer.tx.try_send(WriterCmd::Ping);
                Ok(())
            }
            connected = next_connect => {
                pending_connect = None;
                match connected {
                    Ok(ws) => {
                        let (sink, stream) = ws.split();
                        let writer = WsWriter::spawn(sink);
                        upstream_write_failed = writer.failed.clone();
                        upstream_writer = Some(writer);
                        upstream_stream = Some(stream);
                        emit(json!({ "type": "ready" }))
                    }
                    Err(_) => Err(LiveVoiceEndReason::ProviderError),
                }
            }
            message = client_stream.next() => match message {
                None | Some(Ok(WsMessage::Close(_))) => Err(LiveVoiceEndReason::Stopped),
                Some(Err(_) | Ok(WsMessage::Binary(_))) => Err(LiveVoiceEndReason::InvalidMessage),
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {
                    if client_control.consume(1.0) { Ok(()) } else { Err(LiveVoiceEndReason::Limit) }
                }
                Some(Ok(WsMessage::Frame(_))) => Ok(()),
                Some(Ok(WsMessage::Text(frame))) => {
                    idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_duration);
                    if !client_messages.consume(1.0) || !client_data.consume(frame.len() as f64) {
                        Err(LiveVoiceEndReason::Limit)
                    } else {
                        let Some(message) = read_object(frame.as_bytes()) else {
                            break 'session LiveVoiceEndReason::InvalidMessage;
                        };
                        if message.get("type").and_then(Value::as_str) == Some("start") {
                            match read_start(&message).and_then(|start| Some((Resampler::new(start.rate)?, start))) {
                                Some((created, start)) if resampler.is_none() => {
                                    resampler = Some(created);
                                    room = start.rate as usize * 2 * MAX_RECORDING_SECONDS;
                                    let settings = settings.clone();
                                    pending_connect = Some(Box::pin(async move {
                                        let (language, prompt) = (start.language.as_deref(), start.prompt.as_deref());
                                        connect(&settings, language, prompt, &CancellationToken::new()).await
                                    }));
                                    Ok(())
                                }
                                _ => Err(LiveVoiceEndReason::InvalidMessage),
                            }
                        } else {
                            match (read_client_message(&message), resampler.as_mut()) {
                                (Some(LiveVoiceClientMessage::Stop), _) => Err(LiveVoiceEndReason::Stopped),
                                (Some(LiveVoiceClientMessage::Audio { pcm }), Some(resampler)) if !finished => {
                                    match decode_audio_base64(&pcm) {
                                        Ok(pcm) if pcm.len() <= room => {
                                            room -= pcm.len();
                                            resampler.push(&pcm, &mut waiting);
                                            Ok(())
                                        }
                                        Ok(_) => Err(LiveVoiceEndReason::Limit),
                                        Err(()) => Err(LiveVoiceEndReason::InvalidMessage),
                                    }
                                }
                                (Some(LiveVoiceClientMessage::AudioEnd), Some(_)) if !finished => {
                                    finished = true;
                                    Ok(())
                                }
                                _ => Err(LiveVoiceEndReason::InvalidMessage),
                            }
                        }
                    }
                }
            },
            message = next_upstream => match message {
                None | Some(Err(_) | Ok(WsMessage::Close(_))) => Err(LiveVoiceEndReason::ProviderDisconnected),
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_))) => Ok(()),
                Some(Ok(WsMessage::Binary(_))) => Err(LiveVoiceEndReason::ProviderError),
                Some(Ok(WsMessage::Text(frame))) => {
                    idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_duration);
                    if !provider_messages.consume(1.0) || !provider_data.consume(frame.len() as f64) {
                        Err(LiveVoiceEndReason::Limit)
                    } else {
                        match serde_json::from_str::<Value>(&frame).as_ref().map(heard) {
                            Ok(Heard::Delta(delta)) => {
                                text.push_str(delta);
                                emit(json!({ "type": "partial", "text": text }))
                            }
                            Ok(Heard::Completed(whole)) if committed => {
                                emit(json!({ "type": "final", "text": whole })).and(Err(LiveVoiceEndReason::Stopped))
                            }
                            Ok(Heard::Completed(_) | Heard::Other) => Ok(()),
                            Ok(Heard::Failed) | Err(_) => Err(LiveVoiceEndReason::ProviderError),
                        }
                    }
                }
            },
        };
        if let Err(reason) = event {
            break 'session reason;
        }

        let Some(writer) = upstream_writer.as_ref() else { continue };
        let now = tokio::time::Instant::now();
        if !waiting.is_empty() && now >= next_append {
            let bytes = waiting.len().min(CHUNK_BYTES);
            if let Err(reason) = writer.try_send_text(append(&waiting[..bytes]).to_string()) {
                break 'session reason;
            }
            waiting.drain(..bytes);
            sent += bytes;
            // A late timer is caught up; a silence earns no burst.
            next_append = next_append.max(now - CHUNK) + CHUNK * bytes as u32 / CHUNK_BYTES as u32;
        }
        if finished && !committed && waiting.is_empty() {
            committed = true;
            // The provider refuses to commit this little: there is nothing to transcribe.
            let done = if sent < CHUNK_BYTES {
                emit(json!({ "type": "final", "text": "" })).and(Err(LiveVoiceEndReason::Stopped))
            } else {
                writer.try_send_text(commit().to_string())
            };
            if let Err(reason) = done {
                break 'session reason;
            }
        }
    };

    drop(pending_connect);
    drop(upstream_stream);
    if let Some(writer) = upstream_writer {
        writer.abort();
    }
    drop(client_stream);
    client_writer.close_or_abort(end_reason, false).await;
}
