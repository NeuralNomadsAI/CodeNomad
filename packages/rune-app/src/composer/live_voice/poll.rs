use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    TryRecvError, bounded,
    live_voice::{
        LIVE_VOICE_MAX_CALLS, LiveVoiceClientMessage, LiveVoiceCloseReason, LiveVoiceEngine,
        LiveVoiceEvent, LiveVoiceServerMessage, LiveVoiceTool,
    },
    settings::speech::{
        SpeechCapabilities, VoiceConversationEngine, read_desktop_voice_conversation_engine,
    },
};
use rune::Tx;
use serde_json::json;

use super::{
    LiveActivity, LivePhase, LiveStopReason, TranscriptRole,
    availability::{current_session_status, current_session_title, engine_origin, relayed},
    session::{dismiss_inner, interrupt_inner},
};
use crate::{
    State,
    platform::{
        self,
        speech::{CaptureError, live_audio::LiveAudioEvent},
    },
};

#[cfg(test)]
pub(crate) fn last_reply_tool_for_test(s: &mut State) -> String {
    execute_tool(s, LiveVoiceTool::GetLastReply, &mut Tx::default()).0
}

fn execute_tool(s: &mut State, tool: LiveVoiceTool, tx: &mut Tx) -> (String, Option<String>) {
    match tool {
        LiveVoiceTool::GetSessionStatus => (
            json!({
                "title": current_session_title(s),
                "status": current_session_status(s),
            })
            .to_string(),
            None,
        ),
        LiveVoiceTool::GetLastReply => {
            let reply = s
                .messages
                .iter()
                .rev()
                .find(|row| row.role == "assistant" && row.completed)
                .map(|row| {
                    let text = row
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            codenomad_client::content::Part::Text(t)
                                if !t.text.trim().is_empty() =>
                            {
                                Some(t.text.as_str())
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let body = if text.is_empty() {
                        row.body.as_str()
                    } else {
                        text.as_str()
                    };
                    body.chars().take(2000).collect::<String>()
                })
                .unwrap_or_default();
            (json!({ "text": reply }).to_string(), None)
        }
        LiveVoiceTool::GetRecentErrors => {
            // Match Legacy `live-voice-agent.ts`: active session retry message plus recent
            // assistant/compaction/idle message-level errors (never tool-part or UI errors).
            let recent_ids: Vec<&str> = s
                .messages
                .iter()
                .rev()
                .filter(|row| matches!(row.role.as_str(), "assistant" | "compaction" | "idle"))
                .take(30)
                .map(|row| row.id.as_str())
                .collect();
            let errors = s
                .composer
                .picker
                .backend()
                .map(|backend| backend.recent_session_errors(&recent_ids))
                .unwrap_or_default();
            (json!({ "errors": errors }).to_string(), None)
        }
        LiveVoiceTool::SendToAgent { text } => {
            match super::super::actions::send_voice_prompt(s, &text) {
                Ok(delivery) => {
                    crate::chat::reader::follow_sent(s, tx);
                    (json!({ "delivery": delivery }).to_string(), Some(text))
                }
                Err(msg) => (json!({ "error": msg }).to_string(), None),
            }
        }
    }
}

fn poll_engine_selection(s: &mut State, caps: Option<&SpeechCapabilities>) -> bool {
    let mut changed = false;
    let key = s
        .composer
        .picker
        .backend()
        .map(|b| (b.base.clone(), b.client_id.clone()));
    let epoch = crate::settings::voice_engine_change_epoch();
    if key != s.composer.live_voice.engine_backend_key
        || epoch != s.composer.live_voice.engine_epoch
    {
        s.composer.live_voice.engine_backend_key = key;
        s.composer.live_voice.engine_epoch = epoch;
        s.composer.live_voice.engine_loaded = false;
        s.composer.live_voice.engine_read_failed = false;
        s.composer.live_voice.engine_flight = None;
        changed = true;
    }

    if let Some(rx) = &s.composer.live_voice.engine_flight {
        match rx.try_recv() {
            Ok(Ok(Some(engine))) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine = engine;
                s.composer.live_voice.engine_loaded = true;
                s.composer.live_voice.engine_read_failed = false;
                changed = true;
            }
            // A local host without a desktop engine setting keeps this app's choice locally.
            Ok(Ok(None)) if relayed(s) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine = engine_origin(s)
                    .map_or(VoiceConversationEngine::Classic, |origin| {
                        crate::settings::read_local_conversation_engine(&origin)
                    });
                s.composer.live_voice.engine_loaded = true;
                s.composer.live_voice.engine_read_failed = false;
                changed = true;
            }
            Ok(_) | Err(TryRecvError::Closed) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine_read_failed = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    let Some(caps) = caps else {
        return changed;
    };
    // A saved server's session follows this app's own engine choice, kept by the local host.
    let desktop =
        !cfg!(target_arch = "wasm32") && (caps.desktop_voice_conversation_engine || relayed(s));
    if !desktop {
        if !s.composer.live_voice.engine_loaded {
            if let Some(origin) = engine_origin(s) {
                s.composer.live_voice.engine =
                    crate::settings::read_local_conversation_engine(&origin);
            } else {
                s.composer.live_voice.engine = VoiceConversationEngine::Classic;
            }
            s.composer.live_voice.engine_loaded = true;
            changed = true;
        }
        return changed;
    }

    if !s.composer.live_voice.engine_loaded
        && !s.composer.live_voice.engine_read_failed
        && s.composer.live_voice.engine_flight.is_none()
        && let Some(backend) = s.composer.picker.backend().cloned()
    {
        let (tx, rx) = bounded(1);
        s.composer.live_voice.engine_flight = Some(rx);
        let wake = s.wake.clone();
        platform::spawn(async move {
            let engine = read_desktop_voice_conversation_engine(&backend).await;
            let _ = tx.send(engine).await;
            wake();
        });
        changed = true;
    }

    changed
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let caps = super::super::speech::loaded_capabilities(s).cloned();
    let mut changed = poll_engine_selection(s, caps.as_ref());

    // If user switched away from Classic engine, disable classic conversation mode.
    if s.composer.live_voice.engine_loaded
        && s.composer.live_voice.engine != VoiceConversationEngine::Classic
        && crate::chat::speech::is_conversation_mode(s)
    {
        changed |= s
            .transcript_display
            .messages
            .speech
            .disable_conversation_mode();
    }

    // Dismiss live voice (Consent, Starting, Live, or Ended) if target session, binding, engine, or launcher state changed.
    if s.composer.live_voice.phase != LivePhase::Closed
        && s.composer
            .live_voice
            .open_context
            .as_ref()
            .is_none_or(|ctx| !ctx.matches(s))
    {
        dismiss_inner(s, Some(tx));
        return true;
    }

    // Drain audio events.
    let mut audio_events = Vec::new();
    if let Some(rt) = &s.composer.live_voice.runtime {
        while let Ok(ev) = rt.audio.events.try_recv() {
            audio_events.push(ev);
        }
    }
    for ev in audio_events {
        changed = true;
        match ev {
            LiveAudioEvent::InputPcm { mut pcm_base64, .. } => {
                let Some(rt) = s.composer.live_voice.runtime.as_ref() else {
                    continue;
                };
                if !rt.ready || (rt.muted && rt.engine == LiveVoiceEngine::GeminiLive) {
                    continue;
                }
                if rt.muted {
                    // A frame captured before mute may still be queued. Zero every base64
                    // sextet, keeping the padding and thus the exact duration of the silence.
                    let len = pcm_base64.trim_end_matches('=').len();
                    pcm_base64 = "A".repeat(len) + &pcm_base64[len..];
                }
                let _ = rt
                    .socket
                    .send(&LiveVoiceClientMessage::Audio { pcm: pcm_base64 });
            }
            LiveAudioEvent::PlaybackChanged(playing) => {
                if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                    rt.playing = playing;
                    if !playing {
                        // This stop can precede playback of a chunk already queued by the UI.
                        rt.response_spoken = rt.engine == LiveVoiceEngine::OpenAiRealtime
                            && rt.audio.played_bytes() < rt.queued_bytes;
                        if !rt.response_open && !rt.response_spoken {
                            rt.activity = if rt.gemini_thinking {
                                LiveActivity::Thinking
                            } else {
                                LiveActivity::Listening
                            };
                        }
                    } else {
                        rt.activity = LiveActivity::Speaking;
                    }
                }
            }
            LiveAudioEvent::Error(err) => {
                let reason = match err {
                    CaptureError::PermissionDenied => LiveStopReason::Permission,
                    CaptureError::Unavailable => LiveStopReason::MicrophoneUnavailable,
                    _ => LiveStopReason::Device,
                };
                s.composer.live_voice.stop_with_reason(reason);
                return true;
            }
        }
    }

    // Apply queued cancellations and interruptions before any tool can send to the agent.
    let mut calls = Vec::new();
    while let Some(rt) = &s.composer.live_voice.runtime {
        let ev = match rt.socket.events.try_recv() {
            Ok(ev) => ev,
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Closed) => LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection),
        };
        changed = true;
        match ev {
            LiveVoiceEvent::Connected => {
                if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                    rt.connected = true;
                    let context = rt.context.clone();
                    let _ = rt.socket.send(&LiveVoiceClientMessage::Start { context });
                }
            }
            LiveVoiceEvent::Closed(reason) => {
                s.composer
                    .live_voice
                    .stop_with_reason(LiveStopReason::from_close(reason));
                return true;
            }
            LiveVoiceEvent::Message(msg @ LiveVoiceServerMessage::ToolCall { .. }) => {
                if calls.len() < LIVE_VOICE_MAX_CALLS {
                    calls.push(msg);
                }
            }
            LiveVoiceEvent::Message(msg) => handle_server_message(s, msg, tx),
        }
    }
    for call in calls {
        handle_server_message(s, call, tx);
    }

    changed
}

fn handle_server_message(s: &mut State, msg: LiveVoiceServerMessage, tx: &mut Tx) {
    match msg {
        LiveVoiceServerMessage::Ready { .. } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.ready = true;
                rt.activity = LiveActivity::Listening;
                let engine = rt.engine;
                s.composer.live_voice.phase = LivePhase::Live(engine);
            }
        }
        LiveVoiceServerMessage::Activity => {}
        LiveVoiceServerMessage::SpeechStart => {
            let flush_trailing_playback = s
                .composer
                .live_voice
                .runtime
                .as_ref()
                .is_some_and(|rt| (rt.playing || rt.response_spoken) && !rt.response_open);
            if flush_trailing_playback {
                interrupt_inner(s, false);
            }
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.silence_gemini_reply = false;
                rt.gemini_thinking = false;
                rt.activity = LiveActivity::Listening;
            }
        }
        LiveVoiceServerMessage::Thinking { response_id } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.item_open = false;
                rt.discard_response = false;
                rt.silence_gemini_reply = false;
                rt.response_open = true;
                rt.active_response_id = response_id;
                rt.activity = LiveActivity::Thinking;
            }
        }
        LiveVoiceServerMessage::Audio {
            pcm,
            item_id,
            content_index,
        } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                if rt.discard_response || rt.silence_gemini_reply {
                    return;
                }
                if let Ok(decoded) = STANDARD.decode(&pcm) {
                    let len = decoded.len() as u64;
                    if item_id.is_some() && rt.queued_bytes == 0 {
                        // A flush can still report completed buffers before the next enqueue.
                        rt.audio.reset_played_bytes();
                    }
                    let queued = rt.audio.play_pcm(decoded);
                    if let Some(iid) = item_id {
                        if !queued {
                            return;
                        }
                        if rt.active_item_id.as_deref() != Some(iid.as_str()) {
                            rt.active_item_id = Some(iid);
                            // The device completes FIFO buffers asynchronously across item boundaries.
                            rt.item_start_bytes = rt.queued_bytes;
                        }
                        rt.item_open = true;
                        rt.active_content_index = content_index.unwrap_or(0);
                        rt.queued_bytes = rt.queued_bytes.saturating_add(len);
                    }
                    rt.response_open = true;
                    rt.response_spoken = true;
                    rt.activity = LiveActivity::Speaking;
                }
            }
        }
        LiveVoiceServerMessage::Transcript {
            role,
            text,
            finalized,
            item_id,
            replace,
        } => {
            s.composer
                .live_voice
                .apply_transcript(role, text, finalized, item_id, replace);
        }
        LiveVoiceServerMessage::ItemOrder {
            item_id,
            previous_item_id,
        } => s.composer.live_voice.order_item(item_id, previous_item_id),
        LiveVoiceServerMessage::TurnComplete { thinking } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.response_open = false;
                rt.item_open = false;
                rt.silence_gemini_reply = false;
                rt.gemini_thinking = thinking;
                // Turn completion ends generation; playback may still be queued on the device.
                if !rt.playing && !rt.response_spoken {
                    rt.activity = if thinking {
                        LiveActivity::Thinking
                    } else {
                        LiveActivity::Listening
                    };
                }
            }
        }
        LiveVoiceServerMessage::Interrupted => {
            interrupt_inner(s, false);
        }
        LiveVoiceServerMessage::ToolCancel { id } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut()
                && rt.seen_calls.len() < LIVE_VOICE_MAX_CALLS
            {
                rt.seen_calls.insert(id);
            }
        }
        LiveVoiceServerMessage::ToolCall {
            id,
            response_id,
            tool,
        } => {
            let Some(rt) = s.composer.live_voice.runtime.as_mut() else {
                return;
            };
            if rt.seen_calls.len() >= LIVE_VOICE_MAX_CALLS
                || !rt.seen_calls.insert(id.clone())
                || response_id
                    .as_deref()
                    .is_some_and(|rid| rt.interrupted_responses.contains(rid))
            {
                return;
            }
            let (output, sent_text) = execute_tool(s, tool, tx);
            if let Some(text) = sent_text {
                s.composer
                    .live_voice
                    .append_row(TranscriptRole::Sent, text, true, None);
            }
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                let _ = rt
                    .socket
                    .send(&LiveVoiceClientMessage::ToolResult { id, output });
            }
        }
    }
}
