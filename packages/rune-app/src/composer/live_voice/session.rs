use std::collections::HashSet;
#[cfg(test)]
use std::rc::Rc;

#[cfg(test)]
use codenomad_client::live_voice::LiveVoiceSocket;
use codenomad_client::{
    live_voice::{LIVE_VOICE_OUTPUT_RATE, LiveVoiceClientMessage, LiveVoiceEngine},
    speech::save_live_voice_consent,
};
use rune::Tx;

use super::{
    ActiveRuntime, LiveActivity, LivePhase, LiveStopReason, TranscriptRole,
    availability::{build_context, has_live_consent, live_unavailable_key},
    guard::{InterruptedResponses, OpenContext},
};
#[cfg(test)]
use crate::platform::speech::live_audio::LiveAudioHandle;
use crate::{
    State,
    platform::{
        self,
        speech::{CaptureError, live_audio::start_live_audio},
    },
};

#[cfg(test)]
pub(crate) fn toggle_conversation(s: &mut State) {
    toggle_conversation_inner(s, None);
}

pub(super) fn toggle_conversation_tx(s: &mut State, tx: &mut Tx) {
    toggle_conversation_inner(s, Some(tx));
}

fn toggle_conversation_inner(s: &mut State, tx: Option<&mut Tx>) {
    if let Some(engine) = LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        match s.composer.live_voice.phase {
            LivePhase::Consent(_) => {
                dismiss_inner(s, tx);
            }
            LivePhase::Starting(_) | LivePhase::Live(_) => {
                stop_live(s);
            }
            LivePhase::Closed | LivePhase::Ended(_, _) => {
                start_live_inner(s, engine, false, tx);
            }
        }
    } else {
        let _ = crate::chat::speech::toggle_conversation_mode(s);
    }
}

fn consent_matches_current(s: &State, engine: LiveVoiceEngine) -> bool {
    let Some(ctx) = &s.composer.live_voice.open_context else {
        return false;
    };
    s.composer.live_voice.phase == LivePhase::Consent(engine)
        && s.composer.live_voice.engine_loaded
        && ctx.engine == engine
        && ctx.origin.is_some()
        && ctx.session_key.is_some()
        && ctx.matches(s)
}

pub(super) fn start_live_inner(
    s: &mut State,
    engine: LiveVoiceEngine,
    consent_accepted: bool,
    tx: Option<&mut Tx>,
) {
    if consent_accepted && !consent_matches_current(s, engine) {
        dismiss_inner(s, tx);
        return;
    }
    if live_unavailable_key(s, engine).is_some() {
        if consent_accepted {
            dismiss_inner(s, tx);
        }
        return;
    }
    let Some(backend) = s.composer.picker.backend().cloned() else {
        if consent_accepted {
            dismiss_inner(s, tx);
        }
        return;
    };
    let origin = backend.base.trim().trim_end_matches('/').to_owned();
    if consent_accepted {
        s.composer
            .live_voice
            .consent_acknowledged_origins
            .insert((origin.clone(), engine.as_conversation()));
        let use_desktop = !backend.client.relayed()
            && super::super::speech::loaded_capabilities(s).is_some_and(|c| {
                !cfg!(target_arch = "wasm32") && c.desktop_voice_conversation_engine
            });
        if use_desktop {
            let b = backend.clone();
            let conv_engine = engine.as_conversation();
            platform::spawn(async move {
                let _ = save_live_voice_consent(&b, conv_engine).await;
            });
        } else {
            crate::settings::remember_local_live_voice_consent(&origin, engine.as_conversation());
        }
    } else if !has_live_consent(s, engine) {
        s.composer.live_voice.close_runtime(true);
        s.composer.live_voice.transcript.clear();
        s.composer.live_voice.open_context = Some(OpenContext::capture(s, engine));
        s.composer.live_voice.phase = LivePhase::Consent(engine);
        if let Some(tx) = tx {
            let visible = tx.focus_visible();
            tx.focus_when_shown("live-voice-consent-cancel", visible);
        }
        return;
    }

    // Stop dictation, classic TTS, and any prior live runtime before claiming full-duplex audio.
    s.composer.voice.cancel_dictation();
    crate::chat::speech::stop(s);
    s.composer.live_voice.close_runtime(true);
    s.composer.live_voice.open_context = Some(OpenContext::capture(s, engine));

    let send_silence_when_muted = engine == LiveVoiceEngine::OpenAiRealtime;
    let audio = match start_live_audio(
        engine.input_rate(),
        LIVE_VOICE_OUTPUT_RATE,
        send_silence_when_muted,
        s.wake.clone(),
    ) {
        Ok(handle) => handle,
        Err(CaptureError::PermissionDenied) => {
            s.composer.live_voice.phase = LivePhase::Ended(engine, LiveStopReason::Permission);
            return;
        }
        Err(CaptureError::Unavailable) => {
            s.composer.live_voice.phase =
                LivePhase::Ended(engine, LiveStopReason::MicrophoneUnavailable);
            return;
        }
        Err(_) => {
            s.composer.live_voice.phase = LivePhase::Ended(engine, LiveStopReason::Device);
            return;
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    let socket = {
        let (sock, task) =
            codenomad_client::live_voice::connect_native(&backend, engine, s.wake.clone());
        platform::spawn(task);
        sock
    };
    #[cfg(target_arch = "wasm32")]
    let socket = codenomad_client::live_voice::connect(&backend, engine, s.wake.clone());

    let context = build_context(s);
    s.composer.live_voice.transcript.clear();
    s.composer.live_voice.phase = LivePhase::Starting(engine);
    s.composer.live_voice.runtime = Some(ActiveRuntime {
        engine,
        socket,
        audio,
        context,
        connected: false,
        ready: false,
        muted: false,
        playing: false,
        response_open: false,
        response_spoken: false,
        active_response_id: None,
        active_item_id: None,
        item_open: false,
        active_content_index: 0,
        item_start_bytes: 0,
        queued_bytes: 0,
        discard_response: false,
        silence_gemini_reply: false,
        gemini_thinking: false,
        activity: LiveActivity::Listening,
        interrupted_responses: InterruptedResponses::default(),
        seen_calls: HashSet::new(),
        item_order: Vec::new(),
    });
}

#[cfg(test)]
pub(crate) fn start_live_with_test_socket(
    s: &mut State,
    engine: LiveVoiceEngine,
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
) {
    let context = build_context(s);
    s.composer.live_voice.close_runtime(true);
    s.composer.live_voice.transcript.clear();
    s.composer.live_voice.open_context = Some(OpenContext::capture(s, engine));
    s.composer.live_voice.phase = LivePhase::Starting(engine);
    s.composer.live_voice.runtime = Some(ActiveRuntime {
        engine,
        socket,
        audio,
        context,
        connected: false,
        ready: false,
        muted: false,
        playing: false,
        response_open: false,
        response_spoken: false,
        active_response_id: None,
        active_item_id: None,
        item_open: false,
        active_content_index: 0,
        item_start_bytes: 0,
        queued_bytes: 0,
        discard_response: false,
        silence_gemini_reply: false,
        gemini_thinking: false,
        activity: LiveActivity::Listening,
        interrupted_responses: InterruptedResponses::default(),
        seen_calls: HashSet::new(),
        item_order: Vec::new(),
    });
}

pub(crate) fn stop_live(s: &mut State) {
    s.composer
        .live_voice
        .stop_with_reason(LiveStopReason::Stopped);
}

pub(crate) fn dismiss(s: &mut State) -> bool {
    s.composer.live_voice.dismiss()
}

pub(super) fn dismiss_inner(s: &mut State, tx: Option<&mut Tx>) -> bool {
    let restore = tx.as_deref().is_some_and(|tx| {
        s.composer_active()
            && (tx.focused().is_none()
                || tx.focus_within("live-voice-consent")
                || tx.focus_within("live-voice-conversation"))
    });
    let had = s.composer.live_voice.dismiss();
    if restore && let Some(tx) = tx {
        let visible = tx.focus_visible();
        let target = if s.composer.voice.mode == super::super::speech::Mode::Conversation {
            "composer-conversation"
        } else {
            "composer-more:trigger"
        };
        tx.focus_when_shown(target, visible);
    }
    had
}

pub(crate) fn toggle_mute(s: &mut State) {
    let Some(rt) = s.composer.live_voice.runtime.as_mut() else {
        return;
    };
    if !rt.ready {
        return;
    }
    rt.muted = !rt.muted;
    rt.audio.set_muted(rt.muted);
    if rt.muted && rt.engine == LiveVoiceEngine::GeminiLive {
        let _ = rt.socket.send(&LiveVoiceClientMessage::AudioEnd);
    }
}

pub(crate) fn interrupt(s: &mut State) {
    interrupt_inner(s, true);
}

pub(super) fn interrupt_inner(s: &mut State, client_initiated: bool) {
    let mut record_interrupted = false;
    if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
        let was_speaking = rt.playing || rt.response_spoken || rt.response_open;
        if rt.engine == LiveVoiceEngine::OpenAiRealtime && !was_speaking {
            // OpenAI reports speech start as an interruption hint, including when idle.
            return;
        }
        rt.audio.flush_playback();
        rt.playing = false;
        rt.response_spoken = false;

        if rt.engine == LiveVoiceEngine::GeminiLive {
            if client_initiated && was_speaking {
                rt.silence_gemini_reply = true;
            }
            if !client_initiated {
                rt.response_open = false;
            }
        } else {
            rt.discard_response = true;
            if let Some(rid) = rt.active_response_id.take() {
                rt.interrupted_responses.insert(rid.clone());
                if client_initiated {
                    let _ = rt
                        .socket
                        .send(&LiveVoiceClientMessage::Interrupt { response_id: rid });
                }
            }
            let played = rt.audio.played_bytes().min(rt.queued_bytes);
            // An open item can receive more audio even when the device drained every chunk.
            if let Some(item_id) = rt.active_item_id.take()
                && rt.active_content_index == 0
                && (rt.item_open || played < rt.queued_bytes)
            {
                let bytes_per_ms = ((2 * LIVE_VOICE_OUTPUT_RATE) / 1000).max(1) as u64;
                let audio_end_ms = played.saturating_sub(rt.item_start_bytes) / bytes_per_ms;
                let _ = rt.socket.send(&LiveVoiceClientMessage::Truncate {
                    item_id,
                    content_index: rt.active_content_index,
                    audio_end_ms,
                });
            }
            rt.queued_bytes = 0;
            rt.response_open = false;
        }
        rt.activity = LiveActivity::Listening;
        record_interrupted = was_speaking;
    }
    if record_interrupted {
        s.composer
            .live_voice
            .append_row(TranscriptRole::Interrupted, String::new(), true, None);
    }
}

#[cfg(test)]
pub(crate) fn stop_live_for(s: &mut State, occurrence: &Rc<()>) -> bool {
    if s.composer.live_voice.same_occurrence(occurrence)
        && matches!(
            s.composer.live_voice.phase,
            LivePhase::Starting(_) | LivePhase::Live(_)
        )
    {
        stop_live(s);
        true
    } else {
        false
    }
}

#[cfg(test)]
pub(crate) fn dismiss_for(s: &mut State, occurrence: &Rc<()>) -> bool {
    s.composer.live_voice.same_occurrence(occurrence) && dismiss(s)
}

#[cfg(test)]
pub(crate) fn confirm_consent_for(
    s: &mut State,
    engine: LiveVoiceEngine,
    occurrence: &Rc<()>,
) -> bool {
    if !s.composer.live_voice.same_occurrence(occurrence) {
        return false;
    }
    start_live_inner(s, engine, true, None);
    true
}
