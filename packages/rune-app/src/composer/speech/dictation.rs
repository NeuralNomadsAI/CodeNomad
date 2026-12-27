use std::rc::Rc;

use codenomad_client::{TryRecvError, bounded};
use rune::Tx;

use super::{
    DictationState, Engine, Mode, PendingTranscription, RecoveredTranscript, Transcriber,
    availability::{listener, loaded_capabilities},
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
            choice::Listener,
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
    let (transcriber, live) = match engine {
        Engine::Hex => (audio.canonical_wav.then_some(Transcriber::Hex), None),
        Engine::Server(live) => {
            let backend = s.composer.picker.backend().cloned();
            (backend.map(Transcriber::Server), live)
        }
    };
    let Some(transcriber) = transcriber else {
        s.composer
            .voice
            .set_error(Some("promptInput.voiceInput.error.transcribe"));
        return;
    };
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
        let mut text = None;
        if let Some(live) = live {
            let finish = live.finish(&audio.bytes);
            let Some(whole) = platform::reads::cancellable(&cancelled, finish).await else {
                return;
            };
            text = whole;
        }
        // The recording is uploaded only when the live transcription gave no text.
        let result = match text {
            Some(text) => Ok(text),
            None => match transcriber.transcribe(audio, &cancelled).await {
                Some(result) => result,
                None => return,
            },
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

/// The server's live transcription of what `tail` reads, and the words it hears.
fn live_transcription(s: &State, tail: &Tail) -> Option<(Partial, LiveTranscription)> {
    if !loaded_capabilities(s)?.supports_live_stt {
        return None;
    }
    let backend = s.composer.picker.backend()?.clone();
    let (heard, words) = bounded(1);
    let live = LiveTranscription::start(backend, tail.clone(), heard, s.wake.clone())?;
    Some((Partial::reading(words), live))
}

pub(super) fn start_recording(s: &mut State) -> bool {
    if s.composer.voice.is_recording()
        || s.composer.voice.is_transcribing()
        || unavailable_reason(s).is_some()
    {
        return false;
    }
    let Some(listener) = listener(s) else {
        return false;
    };
    let use_hex = listener == Listener::Hex;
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
    let capture = if listener == Listener::System(SystemDictation::Recognizer) {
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
            let live = match listener {
                Listener::Server => live_transcription(s, &tail),
                // The recognizer keeps the microphone and its audio to itself.
                Listener::Hex | Listener::System(_) => None,
            };
            let (partial, engine) = match live {
                Some((words, live)) => (words, Engine::Server(Some(live))),
                None if use_hex => (Partial::local(tail, s.wake.clone()), Engine::Hex),
                None => (Partial::default(), Engine::Server(None)),
            };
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
                .set_error(Some(crate::platform::speech::permission_error_key()));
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
        // A recognizer or the server can fail mid-way: what was heard stays available. Hex's
        // preview holds the last seconds only.
        if matches!(result, Err(error) if error != CaptureError::Empty)
            && !matches!(engine, Engine::Hex)
            && let Some(text) = s.composer.voice.partial.of(&occurrence)
        {
            s.composer.voice.recovered = Some(RecoveredTranscript {
                occurrence: Rc::new(()),
                scope: scope.clone(),
                text: text.to_owned(),
            });
        }
        match result {
            Ok(audio) => {
                begin_transcription(s, occurrence, scope, draft_snapshot, audio, engine, send)
            }
            Err(CaptureError::PermissionDenied) => {
                s.composer
                    .voice
                    .set_error(Some(crate::platform::speech::permission_error_key()));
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
