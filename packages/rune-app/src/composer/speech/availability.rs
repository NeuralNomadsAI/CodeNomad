use codenomad_client::settings::speech::SpeechCapabilities;

use super::CapState;
use crate::{
    State,
    platform::{
        self,
        speech::{DictationRoute, SystemDictation},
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
    if !platform::speech::playback_available() {
        return false;
    }
    let CapState::Loaded(caps) = &s.composer.voice.state else {
        return false;
    };
    if !(caps.available && caps.supports_tts && caps.tts_configured) {
        return false;
    }
    codenomad_client::settings::speech::speech_playback_support(
        crate::settings::speech_playback_mode(s),
        crate::settings::speech_tts_format(s),
        caps,
    ) == codenomad_client::settings::speech::SpeechPlaybackSupport::Available
}

#[cfg(target_arch = "wasm32")]
fn secure_context() -> bool {
    web_sys::window().is_some_and(|w| w.is_secure_context())
}

#[cfg(not(target_arch = "wasm32"))]
fn secure_context() -> bool {
    true
}

/// The device's own speech input, when the next press uses it: the chosen one, or the stand-in
/// for a transcription service the server does not have while no engine was chosen.
pub(super) fn system_engine(s: &State) -> Option<SystemDictation> {
    let used = match platform::speech::dictation_route() {
        DictationRoute::System => true,
        DictationRoute::Unchosen => match &s.composer.voice.state {
            CapState::Unsupported => true,
            CapState::Loaded(caps) => !transcribes(caps),
            CapState::Idle | CapState::Loading | CapState::Error => false,
        },
        _ => false,
    };
    used.then(platform::speech::system_dictation).flatten()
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
    match platform::speech::dictation_route() {
        platform::speech::DictationRoute::HexReady => {
            return if platform::speech::microphone_available() {
                None
            } else {
                Some("voice.command.device")
            };
        }
        platform::speech::DictationRoute::HexNotReady
        | platform::speech::DictationRoute::PreferenceUnavailable => {
            return Some("voice.command.setupDictation");
        }
        DictationRoute::System => {
            return platform::speech::system_dictation()
                .is_none()
                .then_some("voice.command.setupDictation");
        }
        DictationRoute::Unchosen | DictationRoute::Api => {}
    }
    if system_engine(s).is_some() {
        return None;
    }
    match &s.composer.voice.state {
        CapState::Idle | CapState::Loading => Some(if s.composer.picker.backend().is_some() {
            "voice.command.loading"
        } else {
            "voice.command.setupDictation"
        }),
        CapState::Error => Some("voice.command.capabilitiesError"),
        CapState::Unsupported => Some("voice.command.setupDictation"),
        CapState::Loaded(caps) => {
            if !transcribes(caps) {
                Some("voice.command.setupDictation")
            } else if !secure_context() {
                Some("voice.command.secureContext")
            } else if !platform::speech::microphone_available() {
                Some("voice.command.device")
            } else {
                None
            }
        }
    }
}

pub(crate) fn dictation_opens_settings(reason_key: &str) -> bool {
    matches!(
        reason_key,
        "voice.command.off" | "voice.command.setupDictation" | "voice.command.capabilitiesError"
    )
}
