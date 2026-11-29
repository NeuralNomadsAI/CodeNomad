//! Single-active TTS read-aloud playback for completed assistant messages.
//! Streams audio from `POST /api/speech/synthesize/stream` and plays through `platform::speech`.
use std::rc::{Rc, Weak};

use codenomad_client::{
    Receiver, Sender, bounded,
    settings::speech::SpeechTtsFormat,
    speech::{SpeechApiError, SynthesizeSpeechRequest, SynthesizedAudio, synthesize_speech},
};

use crate::{
    State,
    platform::{
        self,
        speech::{PlaybackHandle, PlaybackOutcome},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MessagePlaybackState {
    Idle,
    Loading,
    Playing,
}

struct PendingSynthesis {
    message_id: String,
    scope: Weak<()>,
    cancel: Sender<()>,
    replies: Receiver<Result<SynthesizedAudio, SpeechApiError>>,
}

struct ActivePlayback {
    message_id: String,
    scope: Weak<()>,
    handle: PlaybackHandle,
}

#[derive(Default)]
pub(crate) struct Playback {
    synthesizing: Option<PendingSynthesis>,
    playing: Option<ActivePlayback>,
}

impl Playback {
    pub(crate) fn state_for(&self, message_id: &str) -> MessagePlaybackState {
        if self
            .synthesizing
            .as_ref()
            .is_some_and(|p| p.message_id == message_id)
        {
            return MessagePlaybackState::Loading;
        }
        if self
            .playing
            .as_ref()
            .is_some_and(|p| p.message_id == message_id)
        {
            return MessagePlaybackState::Playing;
        }
        MessagePlaybackState::Idle
    }

    pub(crate) fn stop(&mut self) -> bool {
        let mut changed = false;
        if let Some(pending) = self.synthesizing.take() {
            pending.cancel.close();
            changed = true;
        }
        if let Some(mut active) = self.playing.take() {
            active.handle.stop();
            changed = true;
        }
        changed
    }
}

pub(crate) fn stop(s: &mut State) -> bool {
    s.transcript_display.messages.speech.stop()
}

pub(crate) fn toggle(s: &mut State, message_id: String, text: String) {
    let current = s.transcript_display.messages.speech.state_for(&message_id);
    s.transcript_display.messages.error = None;
    if current != MessagePlaybackState::Idle {
        s.transcript_display.messages.speech.stop();
        return;
    }
    let trimmed = text.trim();
    if trimmed.is_empty()
        || s.composer.voice.is_recording()
        || !crate::composer::speech::tts_available(s)
    {
        return;
    }
    let Some(backend) = s.composer.picker.backend().cloned() else {
        return;
    };

    s.transcript_display.messages.speech.stop();
    let saved_format = crate::settings::speech_tts_format(s);
    // On native desktop, request universally playable formats:
    // - Unix (`afplay`, `pw-play`, `paplay`, `aplay`, `ffplay`) all play WAV natively.
    // - Windows plays WAV (`waveOut`) and MP3 (MCI) natively; map Opus/AAC to WAV.
    let format = if cfg!(all(unix, not(target_arch = "wasm32"))) {
        SpeechTtsFormat::Wav
    } else if cfg!(target_os = "windows")
        && matches!(saved_format, SpeechTtsFormat::Opus | SpeechTtsFormat::Aac)
    {
        SpeechTtsFormat::Wav
    } else {
        saved_format
    };

    let (cancel, cancelled) = bounded(1);
    let (done, replies) = bounded(1);
    let scope = Rc::downgrade(&s.input_scope);
    s.transcript_display.messages.speech.synthesizing = Some(PendingSynthesis {
        message_id,
        scope,
        cancel,
        replies,
    });

    let wake = s.wake.clone();
    let request = SynthesizeSpeechRequest {
        text: trimmed.to_owned(),
        format: Some(format),
    };
    platform::spawn(async move {
        let Some(result) =
            platform::reads::cancellable(&cancelled, synthesize_speech(&backend, request)).await
        else {
            return;
        };
        if done.send(result).await.is_ok() {
            wake();
        }
    });
}

pub(crate) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    let current_scope = Rc::downgrade(&s.input_scope);
    let in_launcher = s.screen.is_launcher();

    if let Some(pending) = &s.transcript_display.messages.speech.synthesizing {
        if in_launcher || !pending.scope.ptr_eq(&current_scope) {
            s.transcript_display.messages.speech.stop();
            return true;
        }
        if let Ok(result) = pending.replies.try_recv() {
            let pending = s
                .transcript_display
                .messages
                .speech
                .synthesizing
                .take()
                .unwrap();
            match result {
                Ok(audio) => {
                    match platform::speech::play_audio(audio.bytes, audio.mime_type, s.wake.clone())
                    {
                        Ok(handle) => {
                            s.transcript_display.messages.speech.playing = Some(ActivePlayback {
                                message_id: pending.message_id,
                                scope: pending.scope,
                                handle,
                            });
                        }
                        Err(()) => {
                            s.transcript_display.messages.error =
                                Some("messageItem.actions.speak.error.generate");
                        }
                    }
                }
                Err(SpeechApiError::NotConfigured | SpeechApiError::Unsupported) => {
                    s.transcript_display.messages.error =
                        Some("messageItem.actions.speak.error.unavailable");
                }
                Err(_) => {
                    s.transcript_display.messages.error =
                        Some("messageItem.actions.speak.error.generate");
                }
            }
            changed = true;
        } else if pending.replies.is_closed() {
            s.transcript_display.messages.speech.synthesizing = None;
            changed = true;
        }
    }

    if let Some(active) = &s.transcript_display.messages.speech.playing {
        if in_launcher || !active.scope.ptr_eq(&current_scope) {
            s.transcript_display.messages.speech.stop();
            return true;
        }
        if let Ok(outcome) = active.handle.done.try_recv() {
            s.transcript_display.messages.speech.playing = None;
            if outcome == PlaybackOutcome::Failed {
                s.transcript_display.messages.error =
                    Some("messageItem.actions.speak.error.generate");
            }
            changed = true;
        } else if active.handle.done.is_closed() {
            s.transcript_display.messages.speech.playing = None;
            changed = true;
        }
    }

    changed
}
