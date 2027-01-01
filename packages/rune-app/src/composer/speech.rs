//! Composer dictation / voice input driven by `/api/speech/capabilities`,
//! real microphone capture, and API or local Hex transcription.
mod availability;
mod dictation;
mod gesture;
mod guard;
mod partial;
mod poll;
mod recovery;
mod transcribe;
mod view;
mod voice_typing;

pub(super) use availability::capabilities_failed;
pub(crate) use availability::{
    dictation_opens_settings, loaded_capabilities, transcribes, unavailable_reason,
};
pub(crate) use dictation::handle_escape;
pub(crate) use gesture::{
    awaits_words, send_after_words, shortcut_held, shortcut_pressed, shortcut_released,
};
pub(crate) use partial::heard_line;
pub(crate) use poll::{poll, sync_persisted_mode};
pub(crate) use recovery::{
    discard_recovered_transcript_for, insert_recovered_transcript_for, recovered_transcript,
};
pub(crate) use transcribe::Transcriber;
pub(crate) use view::{button, error_notice, mode_items, recovery_banner};
pub(crate) use voice_typing::{Shortcut, try_shortcut};

use std::rc::Rc;

#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    runtime::Instant,
    settings::speech::{SpeechCapabilities, SpeechCapabilitiesOutcome},
};
use guard::{DictationScope, DraftSnapshot};
use rune_theme_codenomad::composer as theme_composer;

use crate::{
    State,
    platform::speech::{CaptureHandle, LiveTranscription, choice::Voice as ReadingVoice},
};

enum CapState {
    Idle,
    Loading,
    Loaded(Box<SpeechCapabilities>),
    Unsupported,
    Error,
}

impl Default for CapState {
    fn default() -> Self {
        Self::Idle
    }
}

struct PendingCap {
    key: (String, String),
    _cancel: Sender<()>,
    replies: Receiver<SpeechCapabilitiesOutcome>,
}

struct RecoveredTranscript {
    occurrence: Rc<()>,
    scope: DictationScope,
    text: String,
}

/// Who turns a recording into text.
enum Engine {
    Hex,
    /// The server, live while recording when it offers it.
    Server(Option<LiveTranscription>),
}

struct PendingTranscription {
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    cancel: Sender<()>,
    replies: Receiver<Result<String, &'static str>>,
    send: Option<bool>,
}

enum DictationState {
    Idle,
    Recording {
        occurrence: Rc<()>,
        scope: DictationScope,
        draft_snapshot: DraftSnapshot,
        started: bool,
        finishing: bool,
        engine: Engine,
        handle: CaptureHandle,
        /// Send was asked: whether with the alternate delivery.
        send: Option<bool>,
    },
    Transcribing(PendingTranscription),
}

impl Default for DictationState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Dictation,
    Conversation,
}

impl Default for Mode {
    fn default() -> Self {
        Self::Off
    }
}

impl Mode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Dictation => "dictation",
            Self::Conversation => "conversation",
        }
    }

    pub(super) fn from_str(raw: &str) -> Option<Self> {
        match raw {
            "off" => Some(Self::Off),
            "dictation" => Some(Self::Dictation),
            "conversation" => Some(Self::Conversation),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceHold {
    Pointer,
    Key(theme_composer::VoiceHoldKey),
    Shortcut,
}

#[derive(Default)]
pub(crate) struct Voice {
    pub(crate) mode: Mode,
    backend_key: Option<(String, String)>,
    capabilities_epoch: u64,
    state: CapState,
    read: Option<PendingCap>,
    /// Settings changed the capabilities: re-read them while the current ones stay usable.
    refresh: bool,
    dictation: DictationState,
    partial: partial::Partial,
    hold: Option<VoiceHold>,
    /// When the press that started the recording went down: released late, it stops it.
    pressed_at: Option<Instant>,
    shortcut: Option<gesture::ShortcutKey>,
    typing: Option<voice_typing::Request>,
    recovered: Option<RecoveredTranscript>,
    error_key: Option<&'static str>,
    error_occurrence: Rc<()>,
}

impl Voice {
    fn set_error(&mut self, key: Option<&'static str>) {
        self.error_key = key;
        self.error_occurrence = Rc::new(());
    }

    fn clear_error_for(&mut self, occurrence: &Rc<()>) -> bool {
        Rc::ptr_eq(&self.error_occurrence, occurrence) && self.error_key.take().is_some()
    }

    pub(crate) fn dictation_occurrence(&self) -> Option<Rc<()>> {
        match &self.dictation {
            DictationState::Idle => None,
            DictationState::Recording { occurrence, .. } => Some(Rc::clone(occurrence)),
            DictationState::Transcribing(pending) => Some(Rc::clone(&pending.occurrence)),
        }
    }

    pub(crate) fn is_dictation_occurrence(&self, occurrence: &Rc<()>) -> bool {
        self.dictation_occurrence()
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, occurrence))
    }

    pub(crate) fn cancel_dictation_for(&mut self, occurrence: &Rc<()>) -> bool {
        self.is_dictation_occurrence(occurrence) && self.cancel_dictation()
    }

    pub(crate) fn reset(&mut self) {
        self.cancel_dictation();
        self.recovered = None;
        self.backend_key = None;
        self.capabilities_epoch = 0;
        self.state = CapState::Idle;
        self.read = None;
        self.refresh = false;
        self.set_error(None);
    }

    #[cfg(test)]
    pub(crate) fn capabilities_read_pending(&self) -> bool {
        self.read.is_some()
    }

    pub(crate) fn cancel_dictation(&mut self) -> bool {
        self.hold = None;
        self.typing = None;
        self.partial = Default::default();
        match std::mem::replace(&mut self.dictation, DictationState::Idle) {
            DictationState::Idle => false,
            DictationState::Recording { mut handle, .. } => {
                handle.cancel();
                true
            }
            DictationState::Transcribing(pending) => {
                pending.cancel.close();
                true
            }
        }
    }

    pub(crate) fn is_recording(&self) -> bool {
        matches!(
            self.dictation,
            DictationState::Recording {
                finishing: false,
                ..
            }
        )
    }

    pub(crate) fn is_transcribing(&self) -> bool {
        matches!(
            self.dictation,
            DictationState::Recording {
                finishing: true,
                ..
            } | DictationState::Transcribing(_)
        )
    }

    pub(crate) fn tts_available(&self, s: &State) -> bool {
        availability::tts_available(s)
    }

    /// Who would read a message aloud now.
    pub(crate) fn reading_voice(&self, s: &State) -> Option<ReadingVoice> {
        availability::reading_voice(s)
    }

    #[cfg(test)]
    pub(crate) fn fixture_capabilities(&mut self, caps: SpeechCapabilities) {
        self.read = None;
        self.state = CapState::Loaded(Box::new(caps));
    }

    #[cfg(test)]
    pub(crate) fn fixture_capabilities_for_backend(
        &mut self,
        backend: &crate::backend::Backend,
        caps: SpeechCapabilities,
    ) {
        self.backend_key = Some((backend.base.clone(), backend.client_id.clone()));
        self.capabilities_epoch = 0;
        self.fixture_capabilities(caps);
    }
}

#[cfg(test)]
pub(crate) fn fixture_transcribing(
    s: &mut State,
    replies: Receiver<Result<String, &'static str>>,
) -> Receiver<()> {
    let (cancel, cancelled) = bounded(1);
    let scope = DictationScope::capture(s);
    let draft_snapshot = DraftSnapshot::capture(s);
    s.composer.voice.dictation = DictationState::Transcribing(PendingTranscription {
        occurrence: Rc::new(()),
        scope,
        draft_snapshot,
        cancel,
        replies,
        send: None,
    });
    cancelled
}

#[cfg(test)]
pub(crate) fn unavailable_reason_key(s: &State) -> &'static str {
    unavailable_reason(s).unwrap_or("")
}

#[cfg(test)]
pub(crate) fn recovered_occurrence(s: &State) -> Option<Rc<()>> {
    let current = DictationScope::capture(s);
    s.composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())
        .map(|saved| Rc::clone(&saved.occurrence))
}

#[cfg(test)]
pub(crate) fn hold_event_for_test(
    s: &mut State,
    event: theme_composer::VoiceHoldEvent,
    bound: &std::cell::RefCell<Option<Rc<()>>>,
    recording_button: bool,
) -> bool {
    gesture::handle_hold(s, event, bound, recording_button)
}

/// Makes the press that started the recording old enough to be a hold.
#[cfg(test)]
pub(crate) fn age_hold_for_test(s: &mut State) {
    let at = s.composer.voice.pressed_at;
    s.composer.voice.pressed_at = at.and_then(|at| at.checked_sub(gesture::TAP));
}

pub(super) fn set_mode(s: &mut State, mode: Mode) {
    s.composer.voice.mode = mode;
    crate::settings::set_composer_voice_mode(s, mode.as_str());
}

pub(super) fn select_mode(s: &mut State, requested: Mode) {
    let current = s.composer.voice.mode;
    match current {
        Mode::Conversation => {
            s.composer.live_voice.dismiss();
            if crate::chat::speech::is_conversation_mode(s) {
                s.transcript_display
                    .messages
                    .speech
                    .disable_conversation_mode();
            }
        }
        Mode::Dictation => {
            s.composer.voice.cancel_dictation();
            s.composer.voice.set_error(None);
        }
        Mode::Off => {}
    }
    let next = if current == requested {
        Mode::Off
    } else {
        requested
    };
    set_mode(s, next);
}
