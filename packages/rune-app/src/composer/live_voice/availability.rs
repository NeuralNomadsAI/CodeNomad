use codenomad_client::{
    live_voice::{LiveVoiceContext, LiveVoiceEngine},
    settings::speech::SpeechCapabilities,
    speech::save_live_voice_consent,
};

use super::{LiveVoice, Owner};
use crate::{
    State,
    backend::Backend,
    platform::{self, speech::live_audio::live_audio_available},
    strings::t,
};

pub(super) fn backend_origin(s: &State) -> Option<String> {
    let backend = s.composer.picker.backend()?;
    let trimmed = backend.base.trim().trim_end_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// A saved server's session: its socket and providers are that server's, while the conversation
/// engine is this app's own choice and consent is remembered here for that server.
pub(super) fn relayed(s: &State) -> bool {
    s.composer
        .picker
        .backend()
        .is_some_and(|backend| backend.client.relayed())
}

/// The origin this app's conversation engine choice is kept under.
pub(super) fn engine_origin(s: &State) -> Option<String> {
    let backend = s.composer.picker.backend()?;
    let trimmed = backend.host_base().trim().trim_end_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn has_live_consent(s: &State, engine: LiveVoiceEngine) -> bool {
    s.composer.picker.backend().is_some_and(|backend| {
        let caps = super::super::speech::loaded_capabilities(s);
        consent_given(
            Owner::Session,
            &s.composer.live_voice,
            backend,
            caps,
            engine,
        )
    })
}

fn stores_consent_on_host(backend: &Backend, caps: Option<&SpeechCapabilities>) -> bool {
    !cfg!(target_arch = "wasm32")
        && !backend.client.relayed()
        && caps.is_some_and(|caps| caps.desktop_voice_conversation_engine)
}

/// Where this app remembers the user's agreement: each owner shares different things, and a
/// Direct call more on a server whose call reaches ordinary conversations.
fn consent_origin(owner: Owner, backend: &Backend, caps: Option<&SpeechCapabilities>) -> String {
    let origin = backend.base.trim().trim_end_matches('/');
    match owner {
        Owner::Session => origin.to_owned(),
        Owner::Direct if caps.is_some_and(|caps| caps.direct_call_conversations) => {
            format!("{origin}#direct-conversations")
        }
        Owner::Direct => format!("{origin}#direct"),
    }
}

pub(crate) fn consent_given(
    owner: Owner,
    live: &LiveVoice,
    backend: &Backend,
    caps: Option<&SpeechCapabilities>,
    engine: LiveVoiceEngine,
) -> bool {
    let engine = engine.as_conversation();
    let origin = consent_origin(owner, backend, caps);
    if live
        .consent_acknowledged_origins
        .contains(&(origin.clone(), engine))
    {
        return true;
    }
    if stores_consent_on_host(backend, caps) {
        return caps.is_some_and(|caps| {
            caps.has_desktop_live_voice_consent(engine, owner == Owner::Direct)
        });
    }
    !origin.is_empty() && crate::settings::has_local_live_voice_consent(&origin, engine)
}

pub(crate) fn record_consent(
    owner: Owner,
    live: &mut LiveVoice,
    backend: &Backend,
    caps: Option<&SpeechCapabilities>,
    engine: LiveVoiceEngine,
) {
    let engine = engine.as_conversation();
    let origin = consent_origin(owner, backend, caps);
    if stores_consent_on_host(backend, caps) {
        let backend = backend.clone();
        let conversations = caps.is_some_and(|caps| caps.direct_call_conversations);
        platform::spawn(async move {
            let direct = owner == Owner::Direct;
            let _ = save_live_voice_consent(&backend, engine, direct, conversations).await;
        });
    } else {
        crate::settings::remember_local_live_voice_consent(&origin, engine);
    }
    live.consent_acknowledged_origins.insert((origin, engine));
}

fn classic_unavailable_key(s: &State) -> Option<(&'static str, bool)> {
    let voice = s.composer.voice.tts_available(s);
    if s.composer.live_voice.engine_read_failed
        || !voice && super::super::speech::capabilities_failed(s)
    {
        return Some(("voice.command.capabilitiesError", true));
    }
    if !s.composer.live_voice.engine_loaded {
        return Some(("voice.command.loading", true));
    }
    if voice {
        return None;
    }
    let Some(caps) = super::super::speech::loaded_capabilities(s) else {
        return Some(("voice.command.loading", true));
    };
    if !caps.available
        || !caps.tts_configured
        || !caps.supports_tts
        || !platform::speech::playback_available()
    {
        return Some(("voice.command.setupPlayback", true));
    }
    // A configured server that cannot give the chosen mode or format.
    Some(("voice.command.unsupportedFormat", true))
}

pub(super) fn live_unavailable_key(
    s: &State,
    engine: LiveVoiceEngine,
) -> Option<(&'static str, bool)> {
    if s.composer.shell_mode || s.composer_editing_locked() {
        return Some(("voice.command.composerUnavailable", false));
    }
    if s.no_session_composer_active() || s.composer.picker.backend().is_none() {
        return Some(("voice.command.noSession", false));
    }
    if s.composer.live_voice.engine_read_failed || super::super::speech::capabilities_failed(s) {
        return Some(("voice.command.capabilitiesError", true));
    }
    if !s.composer.live_voice.engine_loaded {
        return Some(("voice.command.loading", true));
    }
    let Some(caps) = super::super::speech::loaded_capabilities(s) else {
        return Some(("voice.command.loading", true));
    };
    let configured = caps
        .voice_conversation
        .is_some_and(|vc| vc.provider(engine.provider()).configured);
    if !configured {
        let key = match engine {
            LiveVoiceEngine::GeminiLive => "voice.command.setupGemini",
            LiveVoiceEngine::OpenAiRealtime => "voice.command.setupOpenAI",
        };
        return Some((key, true));
    }
    if !live_audio_available() {
        return Some(("voice.command.device", false));
    }
    if s.composer.voice.is_recording() {
        return Some(("voice.microphone.dictation", false));
    }
    None
}

pub(crate) fn conversation_unavailable_reason(s: &State) -> Option<(&'static str, bool)> {
    match LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        Some(engine) => live_unavailable_key(s, engine),
        None => classic_unavailable_key(s),
    }
}

pub(crate) fn is_conversation_running(s: &State) -> bool {
    match LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        Some(_) => s.composer.live_voice.is_running(),
        None => crate::chat::speech::is_conversation_mode(s),
    }
}

pub(super) fn current_session_status(s: &State) -> &'static str {
    if s.agent
        .as_ref()
        .is_some_and(crate::agent::Ui::has_own_permissions)
    {
        "waiting_permission"
    } else if s
        .agent
        .as_ref()
        .is_some_and(crate::agent::Ui::has_own_forms)
    {
        "waiting_question"
    } else if s.phase.running() {
        "running"
    } else {
        "idle"
    }
}

pub(super) fn current_session_title(s: &State) -> String {
    let title = s.chat_title.trim();
    if title.is_empty() {
        t("voice.command.activeSession").to_owned()
    } else {
        title.to_owned()
    }
}

pub(super) fn build_context(s: &State, include_session_id: bool) -> LiveVoiceContext {
    let backend = s.composer.picker.backend();
    let project = backend.map(|b| b.workspace.clone()).unwrap_or_default();
    let branch = crate::git::current_branch(s).unwrap_or_default();
    let worktree = crate::git::placement(s).unwrap_or_default().to_owned();
    let session_id = include_session_id
        .then(|| backend.map(|b| b.session.clone()))
        .flatten()
        .filter(|id| !id.is_empty());
    LiveVoiceContext {
        project,
        branch,
        worktree,
        title: current_session_title(s),
        status: current_session_status(s),
        session_id,
    }
}
