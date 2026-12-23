use std::rc::Rc;

use codenomad_client::{
    TryRecvError, bounded,
    speech::{SpeechApiError, TranscribeAudioRequest, transcribe_audio},
};
use rune::Tx;

use super::{
    DictationState, Engine, Mode, PendingTranscription,
    availability::{loaded_capabilities, system_engine},
    guard::{DictationScope, DraftSnapshot},
    partial::Partial,
    unavailable_reason,
};
use crate::{
    State,
    platform::{
        self,
        speech::{
            CaptureError, CaptureEvent, LiveTranscription, RecordedAudio, SystemDictation, Tail,
        },
    },
};

fn begin_transcription(
    s: &mut State,
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    audio: RecordedAudio,
    engine: Engine,
    send: Option<bool>,
) {
    let backend = s.composer.picker.backend().cloned();
    let use_hex = matches!(engine, Engine::Hex);
    if use_hex && !audio.canonical_wav {
        s.composer
            .voice
            .set_error(Some("promptInput.voiceInput.error.transcribe"));
        return;
    }
    if !use_hex && backend.is_none() {
        s.composer
            .voice
            .set_error(Some("promptInput.voiceInput.error.transcribe"));
        return;
    }
    let (cancel, cancelled) = bounded(1);
    let (done, replies) = bounded(1);
    s.composer.voice.dictation = DictationState::Transcribing(PendingTranscription {
        occurrence,
        scope,
        draft_snapshot,
        cancel,
        replies,
        send,
    });
    let wake = s.wake.clone();

    platform::spawn(async move {
        let streamed = match engine {
            Engine::Api(Some(live)) => {
                let Some(text) =
                    platform::reads::cancellable(&cancelled, live.finish(&audio.bytes)).await
                else {
                    return;
                };
                text
            }
            Engine::Api(None) | Engine::Hex => None,
        };
        // The recording is uploaded only when the live transcription gave no text.
        let result: Result<String, &'static str> = if let Some(text) = streamed {
            Ok(text)
        } else if use_hex {
            #[cfg(not(target_arch = "wasm32"))]
            {
                match platform::speech::hex::transcribe_wav(audio.bytes, &cancelled).await {
                    Ok(text) => Ok(text),
                    Err(platform::speech::hex::HexError::Cancelled) => return,
                    Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                Err("promptInput.voiceInput.error.transcribe")
            }
        } else {
            // Re-verify fresh desktop choice.json right before uploading audio to the cloud API.
            if !platform::speech::authorize_api_upload() {
                Err("promptInput.voiceInput.error.transcribe")
            } else {
                let backend = backend.expect("checked above");
                let req = TranscribeAudioRequest {
                    audio: audio.bytes,
                    mime_type: audio.mime_type,
                    filename: Some(audio.filename),
                    language: None,
                    prompt: None,
                };
                let Some(outcome) =
                    platform::reads::cancellable(&cancelled, transcribe_audio(&backend, req)).await
                else {
                    return;
                };
                match outcome {
                    Ok(resp) => Ok(resp.text),
                    Err(SpeechApiError::NotConfigured | SpeechApiError::Unsupported) => {
                        Err("voice.command.setupDictation")
                    }
                    Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                }
            }
        };
        if done.send(result).await.is_ok() {
            wake();
        }
    });
}

/// Words the device recognized follow a transcription's answer to the draft.
fn answer_transcription(
    s: &mut State,
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    text: String,
    send: Option<bool>,
) {
    let (cancel, _) = bounded(1);
    let (done, replies) = bounded(1);
    let _ = done.try_send(Ok(text));
    s.composer.voice.dictation = DictationState::Transcribing(PendingTranscription {
        occurrence,
        scope,
        draft_snapshot,
        cancel,
        replies,
        send,
    });
    (s.wake)();
}

/// The words shown while recording, and who then turns the recording into text.
fn transcriber(s: &State, use_hex: bool, recognizer: bool, tail: Tail) -> (Partial, Engine) {
    if use_hex {
        return (Partial::local(tail, s.wake.clone()), Engine::Hex);
    }
    // The recognizer keeps the microphone and its audio to itself.
    let live = !recognizer && loaded_capabilities(s).is_some_and(|caps| caps.supports_live_stt);
    let live = live
        .then(|| s.composer.picker.backend().cloned())
        .flatten()
        .and_then(|backend| {
            let (heard, words) = bounded(1);
            let live = LiveTranscription::start(backend, tail, heard, s.wake.clone())?;
            Some((Partial::reading(words), Engine::Api(Some(live))))
        });
    live.unwrap_or_else(|| (Partial::default(), Engine::Api(None)))
}

pub(super) fn start_recording(s: &mut State) -> bool {
    if s.composer.voice.is_recording()
        || s.composer.voice.is_transcribing()
        || unavailable_reason(s).is_some()
    {
        return false;
    }
    let use_hex = match platform::speech::dictation_route() {
        platform::speech::DictationRoute::HexReady => true,
        platform::speech::DictationRoute::Unchosen
        | platform::speech::DictationRoute::Api
        | platform::speech::DictationRoute::System => false,
        platform::speech::DictationRoute::HexNotReady
        | platform::speech::DictationRoute::PreferenceUnavailable => return false,
    };
    s.composer.voice.set_error(None);
    // Mirror Legacy `microphoneBlocksPlayback`: stop any active TTS before claiming the mic.
    crate::chat::speech::stop(s);
    let (sample_rate, max_pcm_bytes) = if use_hex {
        (
            platform::speech::HEX_PCM_RATE,
            platform::speech::HEX_MAX_PCM_BYTES,
        )
    } else {
        (
            platform::speech::API_PCM_RATE,
            platform::speech::API_MAX_PCM_BYTES,
        )
    };
    let tail = Tail::default();
    let recognizer = !use_hex && system_engine(s) == Some(SystemDictation::Recognizer);
    let capture = if recognizer {
        let language = crate::settings::selected_locale(s);
        platform::speech::start_recognition(language, s.wake.clone())
    } else {
        platform::speech::start_tailed_capture(
            sample_rate,
            max_pcm_bytes,
            tail.clone(),
            s.wake.clone(),
        )
    };
    match capture {
        Ok(handle) => {
            let scope = DictationScope::capture(s);
            let draft_snapshot = DraftSnapshot::capture(s);
            let (partial, engine) = transcriber(s, use_hex, recognizer, tail);
            s.composer.voice.partial = partial;
            s.composer.voice.dictation = DictationState::Recording {
                occurrence: Rc::new(()),
                scope,
                draft_snapshot,
                started: false,
                finishing: false,
                engine,
                handle,
                send: None,
            };
            true
        }
        Err(CaptureError::PermissionDenied) => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.permission"));
            false
        }
        Err(_) => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.transcribe"));
            false
        }
    }
}

pub(super) fn drain_capture_events(s: &mut State, current_scope: &DictationScope) -> bool {
    let mut changed = false;
    let mut finished_capture = None;
    let mut heard = None;
    let mut recording_closed = false;
    let dictation_mode = s.composer.voice.mode == Mode::Dictation;
    if let DictationState::Recording {
        occurrence,
        scope,
        started,
        handle,
        ..
    } = &mut s.composer.voice.dictation
    {
        if !scope.matches(current_scope) || !dictation_mode {
            recording_closed = true;
        } else {
            if let Some(words) = s.composer.voice.partial.next_local() {
                s.composer.voice.partial.hear(occurrence, &words);
                changed = true;
            }
            loop {
                match handle.events.try_recv() {
                    Ok(CaptureEvent::Started) => {
                        *started = true;
                        changed = true;
                    }
                    Ok(CaptureEvent::Finished(res)) => {
                        finished_capture = Some(res);
                        break;
                    }
                    Ok(CaptureEvent::Heard(text)) => {
                        heard = Some(text);
                        break;
                    }
                    Ok(CaptureEvent::Partial(words)) => {
                        s.composer.voice.partial.hear(occurrence, &words);
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Closed) => {
                        recording_closed = true;
                        break;
                    }
                }
            }
        }
    }
    if recording_closed {
        changed |= s.composer.voice.cancel_dictation();
    } else if let Some(result) = finished_capture
        && let DictationState::Recording {
            occurrence,
            scope,
            draft_snapshot,
            engine,
            send,
            ..
        } = std::mem::take(&mut s.composer.voice.dictation)
    {
        s.composer.voice.hold = None;
        s.composer.voice.partial.stop_local();
        match result {
            Ok(audio) => {
                begin_transcription(s, occurrence, scope, draft_snapshot, audio, engine, send)
            }
            Err(CaptureError::PermissionDenied) => {
                s.composer
                    .voice
                    .set_error(Some("promptInput.voiceInput.error.permission"));
            }
            Err(CaptureError::Empty) => {}
            Err(_) => {
                s.composer
                    .voice
                    .set_error(Some("promptInput.voiceInput.error.transcribe"));
            }
        }
        changed = true;
    } else if let Some(text) = heard
        && let DictationState::Recording {
            occurrence,
            scope,
            draft_snapshot,
            send,
            ..
        } = std::mem::take(&mut s.composer.voice.dictation)
    {
        s.composer.voice.hold = None;
        answer_transcription(s, occurrence, scope, draft_snapshot, text, send);
        changed = true;
    }
    changed
}

pub(super) fn finish_recording(s: &mut State) {
    let current_scope = DictationScope::capture(s);
    drain_capture_events(s, &current_scope);
    let cancel_before_start = match &mut s.composer.voice.dictation {
        DictationState::Recording {
            started: true,
            finishing,
            handle,
            ..
        } => {
            *finishing = true;
            handle.finish();
            // No preview may start now and hold up the final transcription.
            s.composer.voice.partial.stop_local();
            false
        }
        DictationState::Recording { started: false, .. } => true,
        DictationState::Idle | DictationState::Transcribing(_) => false,
    };
    if cancel_before_start {
        s.composer.voice.cancel_dictation();
    }
}

pub(crate) fn handle_escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == rune::Mods::default()
        && event.key == rune::Key::Escape
        && (s.composer.voice.is_recording() || s.composer.voice.is_transcribing())
    {
        if !tx.key_repeat() {
            s.composer.voice.cancel_dictation();
        }
        return true;
    }
    false
}
