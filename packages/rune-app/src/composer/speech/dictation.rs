use std::rc::Rc;

use codenomad_client::{
    TryRecvError, bounded,
    speech::{SpeechApiError, TranscribeAudioRequest, transcribe_audio},
};
use rune::Tx;
use rune_theme_codenomad::composer as theme_composer;

use super::{
    DictationState, Mode, PendingTranscription, VoiceHold,
    availability::system_engine,
    guard::{DictationScope, DraftSnapshot},
    partial::Partial,
    unavailable_reason, voice_typing,
};
use crate::{
    State,
    platform::{
        self,
        speech::{CaptureError, CaptureEvent, RecordedAudio, SystemDictation, Tail},
    },
};

fn begin_transcription(
    s: &mut State,
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    audio: RecordedAudio,
    use_hex: bool,
) {
    let backend = s.composer.picker.backend().cloned();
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
    });
    let wake = s.wake.clone();

    platform::spawn(async move {
        let result: Result<String, &'static str> = if use_hex {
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
    });
    (s.wake)();
}

fn start_recording(s: &mut State) -> bool {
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
    let capture = if !use_hex && system_engine(s) == Some(SystemDictation::Recognizer) {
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
            // Only Hex previews its own audio: the API receives nothing before the release.
            s.composer.voice.partial = if use_hex {
                Partial::local(tail, s.wake.clone())
            } else {
                Partial::default()
            };
            s.composer.voice.dictation = DictationState::Recording {
                occurrence: Rc::new(()),
                scope,
                draft_snapshot,
                started: false,
                finishing: false,
                use_hex,
                handle,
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
            use_hex,
            ..
        } = std::mem::take(&mut s.composer.voice.dictation)
    {
        s.composer.voice.hold = None;
        s.composer.voice.partial.stop_local();
        match result {
            Ok(audio) => begin_transcription(s, occurrence, scope, draft_snapshot, audio, use_hex),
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
            ..
        } = std::mem::take(&mut s.composer.voice.dictation)
    {
        s.composer.voice.hold = None;
        answer_transcription(s, occurrence, scope, draft_snapshot, text);
        changed = true;
    }
    changed
}

fn finish_recording(s: &mut State) {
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

pub(super) fn handle_hold(
    s: &mut State,
    event: theme_composer::VoiceHoldEvent,
    bound: &std::cell::RefCell<Option<Rc<()>>>,
    recording_button: bool,
) -> bool {
    if !recording_button && !s.composer.voice.is_recording() {
        let typing = system_engine(s) == Some(SystemDictation::VoiceTyping);
        // The engine may change while the button is down: that press still ends here.
        let pressed =
            s.composer.voice.hold.is_some() && s.composer.voice.dictation_occurrence().is_none();
        if typing || pressed {
            let handled = voice_typing::handle_hold(s, event);
            if !typing {
                s.composer.voice.typing = None;
            }
            return handled;
        }
    }
    let matches_bound = |s: &State| {
        bound
            .borrow()
            .as_ref()
            .is_some_and(|occ| s.composer.voice.is_dictation_occurrence(occ))
    };
    match event {
        theme_composer::VoiceHoldEvent::PointerDown => {
            if recording_button || s.composer.voice.hold.is_some() {
                return false;
            }
            if start_recording(s) {
                s.composer.voice.hold = Some(VoiceHold::Pointer);
                *bound.borrow_mut() = s.composer.voice.dictation_occurrence();
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::PointerUp { cancelled } => {
            if !matches_bound(s) || s.composer.voice.hold != Some(VoiceHold::Pointer) {
                return false;
            }
            *bound.borrow_mut() = None;
            s.composer.voice.hold = None;
            if !s.composer.voice.is_recording() {
                return false;
            }
            if cancelled {
                s.composer.voice.cancel_dictation();
            } else {
                finish_recording(s);
            }
            true
        }
        theme_composer::VoiceHoldEvent::KeyDown(key) => {
            if recording_button || s.composer.voice.hold.is_some() {
                return false;
            }
            if start_recording(s) {
                s.composer.voice.hold = Some(VoiceHold::Key(key));
                *bound.borrow_mut() = s.composer.voice.dictation_occurrence();
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::KeyUp(key) => {
            if !matches_bound(s) || s.composer.voice.hold != Some(VoiceHold::Key(key)) {
                return false;
            }
            *bound.borrow_mut() = None;
            s.composer.voice.hold = None;
            if !s.composer.voice.is_recording() {
                return false;
            }
            finish_recording(s);
            true
        }
        theme_composer::VoiceHoldEvent::Blur => {
            if matches_bound(s) && matches!(s.composer.voice.hold, Some(VoiceHold::Key(_))) {
                *bound.borrow_mut() = None;
                s.composer.voice.hold = None;
                if s.composer.voice.is_recording() {
                    s.composer.voice.cancel_dictation();
                }
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::Escape => {
            if matches_bound(s) && s.composer.voice.is_recording() {
                *bound.borrow_mut() = None;
                s.composer.voice.cancel_dictation();
                return true;
            }
            false
        }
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
