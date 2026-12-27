use codenomad_client::settings::speech::SpeechCapabilities;

use super::CapState;
use crate::{
    State,
    platform::{
        self,
        speech::{
            DictationRoute, SystemDictation,
            choice::{self, Listener, Voice},
        },
    },
};

pub(in crate::composer) fn capabilities_failed(s: &State) -> bool {
    matches!(
        s.composer.voice.state,
        CapState::Error | CapState::Unsupported
    )
}

pub(crate) fn loaded_capabilities(s: &State) -> Option<&SpeechCapabilities> {
    match &s.composer.voice.state {
        CapState::Loaded(caps) => Some(caps),
        _ => None,
    }
}

pub(super) fn tts_available(s: &State) -> bool {
    reading_voice(s).is_some()
}

/// `None` also while the server's capabilities are not known, unless this device chose its own
/// voice.
pub(super) fn reading_voice(s: &State) -> Option<Voice> {
    if !platform::speech::playback_available() {
        return None;
    }
    let caps = match &s.composer.voice.state {
        CapState::Unsupported => None,
        CapState::Loaded(caps) => Some(caps.as_ref()),
        _ if platform::speech::system_voice::chosen() => None,
        CapState::Idle | CapState::Loading | CapState::Error => return None,
    };
    choice::voice(
        caps,
        crate::settings::speech_playback_mode(s),
        crate::settings::speech_tts_format(s),
    )
}

#[cfg(target_arch = "wasm32")]
fn secure_context() -> bool {
    web_sys::window().is_some_and(|w| w.is_secure_context())
}

#[cfg(not(target_arch = "wasm32"))]
fn secure_context() -> bool {
    true
}

/// Who takes the next dictation; `None` also while the server's capabilities are needed and not
/// known.
pub(super) fn listener(s: &State) -> Option<Listener> {
    let server = match &s.composer.voice.state {
        CapState::Unsupported => Some(false),
        CapState::Loaded(caps) => Some(transcribes(caps)),
        CapState::Idle | CapState::Loading | CapState::Error => None,
    };
    choice::listener(
        platform::speech::dictation_route(),
        server,
        platform::speech::system_dictation(),
    )
}

/// The device's own speech input, when the next press uses it.
pub(super) fn system_engine(s: &State) -> Option<SystemDictation> {
    match listener(s) {
        Some(Listener::System(engine)) => Some(engine),
        _ => None,
    }
}

/// The server has a transcription service.
pub(crate) fn transcribes(caps: &SpeechCapabilities) -> bool {
    caps.available && caps.stt_configured && caps.supports_stt
}

/// Honest unavailability reason matching `usePromptVoiceInput.ts` order.
/// Returns `None` when dictation is ready to start (or already active).
/// When local Hex is selected (or the preference file cannot be read), this NEVER
/// falls through to the cloud API route.
pub(crate) fn unavailable_reason(s: &State) -> Option<&'static str> {
    if !crate::settings::show_prompt_voice_input(s) {
        return Some("voice.command.off");
    }
    if super::recovered_transcript(s).is_some() {
        return Some("voice.command.pendingTranscription");
    }
    if s.composer.shell_mode || s.composer_editing_locked() {
        return Some("voice.command.composerUnavailable");
    }
    if s.no_session_composer_active() {
        return Some("voice.command.noSession");
    }
    if s.on_voice_call() {
        return Some("voice.microphone.conversation");
    }
    match listener(s) {
        Some(Listener::Hex) => {
            (!platform::speech::microphone_available()).then_some("voice.command.device")
        }
        Some(Listener::Server) => {
            if !secure_context() {
                Some("voice.command.secureContext")
            } else if !platform::speech::microphone_available() {
                Some("voice.command.device")
            } else {
                None
            }
        }
        // A browser's recognition needs a secure context too.
        Some(Listener::System(_)) => (!secure_context()).then_some("voice.command.secureContext"),
        None => Some(nobody_listens(s)),
    }
}

/// Why nothing listens: an engine to set up, or the server's capabilities still unknown.
fn nobody_listens(s: &State) -> &'static str {
    let server_decides = matches!(
        platform::speech::dictation_route(),
        DictationRoute::Unchosen | DictationRoute::Api
    );
    match &s.composer.voice.state {
        CapState::Idle | CapState::Loading
            if server_decides && s.composer.picker.backend().is_some() =>
        {
            "voice.command.loading"
        }
        CapState::Error if server_decides => "voice.command.capabilitiesError",
        _ => "voice.command.setupDictation",
    }
}

pub(crate) fn dictation_opens_settings(reason_key: &str) -> bool {
    matches!(
        reason_key,
        "voice.command.off" | "voice.command.setupDictation" | "voice.command.capabilitiesError"
    )
}
