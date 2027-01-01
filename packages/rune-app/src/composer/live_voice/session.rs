#[cfg(test)]
use std::rc::Rc;

#[cfg(test)]
use codenomad_client::live_voice::LiveVoiceSocket;
use codenomad_client::live_voice::{LiveVoiceClientMessage, LiveVoiceEngine};
use rune::Tx;

use super::{
    LivePhase, LiveStopReason, Owner,
    availability::{build_context, has_live_consent, live_unavailable_key, record_consent},
    guard::OpenContext,
};
#[cfg(test)]
use crate::platform::speech::live_audio::LiveAudioHandle;
use crate::{State, backend::Backend};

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
                s.composer
                    .live_voice
                    .stop_with_reason(LiveStopReason::Stopped);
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
    if consent_accepted {
        let caps = super::super::speech::loaded_capabilities(s).cloned();
        record_consent(
            Owner::Session,
            &mut s.composer.live_voice,
            &backend,
            caps.as_ref(),
            engine,
        );
    } else if !has_live_consent(s, engine) {
        ask_consent(s, Owner::Session, engine);
        if let Some(tx) = tx {
            let visible = tx.focus_visible();
            tx.focus_when_shown("live-voice-consent-cancel", visible);
        }
        return;
    }

    // What the call sends needs the latest messages, and cannot be said twice.
    if let Some(tx) = tx {
        if s.history_detached {
            crate::latest(s, tx);
        }
        if s.shell.touch() && s.draft.focused {
            rune_theme_codenomad::layout::clear_focus(tx);
        }
    }
    silence_other_voices(s);
    s.direct_call.hang_up();
    let updates =
        super::super::speech::loaded_capabilities(s).is_some_and(|caps| caps.live_voice_updates);
    let memory = updates
        .then(|| {
            s.composer
                .live_voice
                .recall_memory(Owner::Session, &backend)
        })
        .flatten();
    let start = LiveVoiceClientMessage::Start {
        context: build_context(s, updates),
        memory,
    };
    connect(s, Owner::Session, &backend, engine, start);
}

pub(crate) fn ask_consent(s: &mut State, owner: Owner, engine: LiveVoiceEngine) {
    enter(s, owner, LivePhase::Consent(engine), engine);
}

/// Shows a call that could not even start, with its reason.
pub(crate) fn fail(s: &mut State, owner: Owner, reason: LiveStopReason) {
    let engine = LiveVoiceEngine::GeminiLive;
    enter(s, owner, LivePhase::Ended(engine, reason), engine);
}

fn enter(s: &mut State, owner: Owner, phase: LivePhase, engine: LiveVoiceEngine) {
    let context = OpenContext::capture(s, engine);
    let live = owner.live_mut(s);
    live.close_runtime(true);
    live.transcript.clear();
    live.open_context = Some(context);
    live.phase = phase;
}

pub(crate) fn connect(
    s: &mut State,
    owner: Owner,
    backend: &Backend,
    engine: LiveVoiceEngine,
    start: LiveVoiceClientMessage,
) {
    let context = OpenContext::capture(s, engine);
    let memory_scope = super::memory::MemoryScope::for_call(owner, backend);
    let wake = s.wake.clone();
    let live = owner.live_mut(s);
    live.open_context = Some(context);
    live.open_call(backend, engine, start, memory_scope, &wake);
}

/// Stops dictation, spoken replies and a thread's voice before a call claims the microphone and
/// the speaker.
pub(crate) fn silence_other_voices(s: &mut State) {
    s.composer.voice.cancel_dictation();
    crate::chat::speech::stop(s);
    s.stop_talking();
}

#[cfg(test)]
pub(crate) fn start_live_with_test_socket(
    s: &mut State,
    engine: LiveVoiceEngine,
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
) {
    let context = build_context(s, true);
    let start = LiveVoiceClientMessage::Start {
        context,
        memory: None,
    };
    connect_test_socket(s, Owner::Session, engine, socket, audio, start);
}

#[cfg(test)]
pub(crate) fn connect_test_socket(
    s: &mut State,
    owner: Owner,
    engine: LiveVoiceEngine,
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
    start: LiveVoiceClientMessage,
) {
    let context = OpenContext::capture(s, engine);
    let memory_scope = s
        .composer
        .picker
        .backend()
        .and_then(|backend| super::memory::MemoryScope::for_call(owner, backend));
    let live = owner.live_mut(s);
    live.close_runtime(true);
    live.open_context = Some(context);
    live.begin(engine, socket, audio, start, memory_scope);
}

#[cfg(test)]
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

#[cfg(test)]
pub(crate) fn toggle_mute(s: &mut State) {
    s.composer.live_voice.toggle_mute();
}

#[cfg(test)]
pub(crate) fn interrupt(s: &mut State) {
    s.composer.live_voice.interrupt(true);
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
