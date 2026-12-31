use std::rc::Rc;

use codenomad_client::{
    TryRecvError, bounded,
    settings::speech::{SpeechCapabilitiesOutcome, read_speech_capabilities},
};
use rune::Tx;

use super::{
    CapState, DictationState, Mode, PendingCap, RecoveredTranscript,
    dictation::drain_capture_events, guard::DictationScope, recovery::try_insert_transcript,
    voice_typing,
};
use crate::{State, platform};

fn backend_identity(s: &State) -> Option<(String, String)> {
    let backend = s.composer.picker.backend()?;
    Some((backend.base.clone(), backend.client_id.clone()))
}

pub(crate) fn sync_persisted_mode(s: &mut State) -> bool {
    if s.composer.voice.is_recording()
        || s.composer.voice.is_transcribing()
        || s.composer.live_voice.is_open()
    {
        return false;
    }
    let Some(raw) = crate::settings::take_saved_composer_voice_mode_change(s) else {
        return false;
    };
    let Some(next) = Mode::from_str(raw) else {
        return false;
    };
    if s.composer.voice.mode == next {
        return false;
    }
    if s.composer.voice.mode == Mode::Conversation && crate::chat::speech::is_conversation_mode(s) {
        s.transcript_display
            .messages
            .speech
            .disable_conversation_mode();
    } else if s.composer.voice.mode == Mode::Dictation {
        s.composer.voice.set_error(None);
    }
    s.composer.voice.mode = next;
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = sync_persisted_mode(s);
    let current = backend_identity(s);
    let epoch = crate::settings::voice_capabilities_change_epoch(s);
    if s.composer.voice.backend_key != current {
        let _ = s.composer.voice.cancel_dictation();
        s.composer.voice.recovered = None;
        s.composer.voice.backend_key = current.clone();
        s.composer.voice.capabilities_epoch = epoch;
        s.composer.voice.read = None;
        s.composer.voice.refresh = false;
        s.composer.voice.state = CapState::Idle;
        s.composer.voice.set_error(None);
        changed = true;
    } else if s.composer.voice.capabilities_epoch != epoch {
        // Keep the current capabilities until the re-read answers, so replies finishing
        // meanwhile are still spoken; a re-read for an unrelated server changes nothing.
        s.composer.voice.capabilities_epoch = epoch;
        s.composer.voice.read = None;
        s.composer.voice.refresh = true;
        changed = true;
    }

    if let Some(pending) = &s.composer.voice.read {
        let outcome = match pending.replies.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Closed) => Some(SpeechCapabilitiesOutcome::Failed),
            Err(TryRecvError::Empty) => None,
        };
        if let Some(outcome) = outcome {
            let matches = s.composer.voice.backend_key.as_ref() == Some(&pending.key);
            s.composer.voice.read = None;
            if matches {
                match outcome {
                    SpeechCapabilitiesOutcome::Loaded(caps) => {
                        s.composer.voice.state = CapState::Loaded(caps);
                    }
                    SpeechCapabilitiesOutcome::Unsupported => {
                        s.composer.voice.state = CapState::Unsupported;
                    }
                    // A failed re-read keeps this server's last valid capabilities, as Settings does.
                    SpeechCapabilitiesOutcome::Failed
                        if matches!(s.composer.voice.state, CapState::Loaded(_)) => {}
                    SpeechCapabilitiesOutcome::Failed => {
                        s.composer.voice.state = CapState::Error;
                    }
                }
            }
            changed = true;
        }
    }

    if (s.composer.voice.refresh || matches!(s.composer.voice.state, CapState::Idle))
        && s.composer.voice.read.is_none()
        && let Some(key) = current
        && let Some(backend) = s.composer.picker.backend().cloned()
    {
        platform::speech::invalidate_dictation_route_cache(Some(s.wake.clone()));
        let (cancel, cancelled) = bounded(1);
        let (done, replies) = bounded(1);
        s.composer.voice.refresh = false;
        if matches!(s.composer.voice.state, CapState::Idle) {
            s.composer.voice.state = CapState::Loading;
        }
        s.composer.voice.read = Some(PendingCap {
            key,
            _cancel: cancel,
            replies,
        });
        let reads = s.reads.clone();
        let wake = s.wake.clone();
        platform::spawn(async move {
            let Some(_slot) = reads.background(&cancelled).await else {
                return;
            };
            let Some(outcome) =
                platform::reads::cancellable(&cancelled, read_speech_capabilities(&backend)).await
            else {
                return;
            };
            platform::speech::probe_engines().await;
            if done.send(outcome).await.is_ok() {
                wake();
            }
        });
        changed = true;
    }

    // Cancel active recording if the composer becomes locked, covered or hidden, shell mode
    // activates, a voice call starts, or the session scope changes.
    // Keep in-flight transcription alive within the same session scope so the completed transcript
    // can be retained in the recovery buffer instead of silently lost.
    let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
    let current_scope = DictationScope::capture(s);
    if s.composer
        .voice
        .recovered
        .as_ref()
        .is_some_and(|saved| !saved.scope.matches(&current_scope))
    {
        s.composer.voice.recovered = None;
        changed = true;
    }
    let covered =
        cfg!(any(target_arch = "wasm32", mobile)) && crate::settings::is_preferences_open(s);
    let composer_blocked = s.screen.is_launcher()
        || s.composer.shell_mode
        || s.composer_editing_locked()
        || s.on_voice_call()
        || covered;
    if composer_blocked && s.composer.voice.is_recording() {
        changed |= s.composer.voice.cancel_dictation();
    }

    changed |= drain_capture_events(s, &current_scope);
    changed |= voice_typing::poll(s, tx);

    let mut completed_transcription: Option<Result<String, &'static str>> = None;
    let mut transcription_stale = false;
    if let DictationState::Transcribing(pending) = &s.composer.voice.dictation {
        if !pending.scope.matches(&current_scope) || s.composer.voice.mode != Mode::Dictation {
            transcription_stale = true;
        } else {
            match pending.replies.try_recv() {
                Ok(result) => completed_transcription = Some(result),
                Err(TryRecvError::Closed) => transcription_stale = true,
                Err(TryRecvError::Empty) => {}
            }
        }
    }
    if transcription_stale {
        changed |= s.composer.voice.cancel_dictation();
    } else if let Some(result) = completed_transcription
        && let DictationState::Transcribing(pending) =
            std::mem::take(&mut s.composer.voice.dictation)
    {
        match result {
            Ok(text) => {
                s.composer.voice.set_error(None);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    if !pending.draft_snapshot.matches(s, draft_epoch)
                        || !try_insert_transcript(s, trimmed, tx)
                    {
                        s.composer.voice.recovered = Some(RecoveredTranscript {
                            occurrence: Rc::new(()),
                            scope: pending.scope,
                            text: trimmed.to_owned(),
                        });
                    } else if let Some(alternate) = pending.send {
                        crate::composer::send(s, tx, alternate);
                    }
                }
            }
            Err(err_key) => {
                s.composer.voice.set_error(Some(err_key));
            }
        }
        changed = true;
    }

    changed
}
