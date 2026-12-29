//! Voice call about the Direct threads and, with a server that reaches them, ordinary
//! conversations. The server runs its tools, so the call needs no open conversation and lasts
//! while the user moves between tabs.
use std::rc::Rc;

use codenomad_client::{
    Receiver, TryRecvError, bounded,
    live_voice::{LiveVoiceClientMessage, LiveVoiceEngine},
    settings::speech::{
        SpeechCapabilities, SpeechCapabilitiesOutcome, read_desktop_voice_conversation_engine,
        read_speech_capabilities,
    },
};
use rune::{El, Tx};
use rune_theme_codenomad::shell::direct as theme;

use super::active_backend;
use crate::{
    State,
    backend::Backend,
    composer::live_voice::{self, LivePhase, LiveStopReason, Owner},
    platform::{
        self,
        speech::live_audio::{live_audio_available, live_audio_supported},
    },
    screen,
    strings::t,
};

type Setup = (Box<SpeechCapabilities>, Option<LiveVoiceEngine>);

#[derive(Default)]
pub(crate) struct Call {
    /// Speech settings of the server, read before each call.
    setup: Option<Receiver<Option<Setup>>>,
    capabilities: Option<Box<SpeechCapabilities>>,
}

fn active(s: &State) -> bool {
    s.shell.direct.call.setup.is_some() || s.direct_call.is_running()
}

pub(super) fn hang_up(s: &mut State) {
    s.shell.direct.call.setup = None;
    s.direct_call.hang_up();
}

fn toggle(s: &mut State, tx: &mut Tx) {
    if active(s) {
        hang_up(s);
        return;
    }
    let Some(backend) = active_backend(s) else {
        return;
    };
    // The button stays while a device is missing: the press asks again.
    platform::speech::recheck_devices();
    if !live_audio_available() {
        live_voice::fail(s, Owner::Direct, missing_device());
        return;
    }
    if s.shell.touch()
        && (s.shell.direct.active_draft().is_some_and(|d| d.focused)
            || s.shell.direct.query.focused)
    {
        rune_theme_codenomad::layout::clear_focus(tx);
    }
    let (tx, rx) = bounded(1);
    // Only one call at a time: the user is leaving the other one for this one.
    s.composer.live_voice.hang_up();
    hang_up(s);
    super::stop_talking(s);
    s.shell.direct.call.setup = Some(rx);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let _ = tx.send(read_setup(&backend).await).await;
        wake();
    });
}

/// The device a press did not find.
pub(super) fn missing_device() -> LiveStopReason {
    if platform::speech::microphone_available() {
        LiveStopReason::Device
    } else {
        LiveStopReason::MicrophoneUnavailable
    }
}

/// The speech settings and the provider to call: the chosen one, else whichever has a key.
async fn read_setup(backend: &Backend) -> Option<Setup> {
    let SpeechCapabilitiesOutcome::Loaded(caps) = read_speech_capabilities(backend).await else {
        return None;
    };
    let on_host = if cfg!(target_arch = "wasm32") {
        None
    } else {
        read_desktop_voice_conversation_engine(backend)
            .await
            .ok()
            .flatten()
    };
    let chosen = on_host.unwrap_or_else(|| {
        let origin = backend.host_base().trim().trim_end_matches('/');
        crate::settings::read_local_conversation_engine(origin)
    });
    let engine = LiveVoiceEngine::from_conversation(chosen)
        .into_iter()
        .chain([LiveVoiceEngine::GeminiLive, LiveVoiceEngine::OpenAiRealtime])
        .find(|engine| {
            caps.voice_conversation
                .is_some_and(|voices| voices.provider(engine.provider()).configured)
        });
    Some((caps, engine))
}

pub(super) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    if s.composer.live_voice.is_running() {
        // The user called a session in the meantime.
        s.shell.direct.call.setup = None;
    }
    if let Some(rx) = &s.shell.direct.call.setup {
        let setup = match rx.try_recv() {
            Ok(setup) => Some(setup),
            Err(TryRecvError::Closed) => Some(None),
            Err(TryRecvError::Empty) => None,
        };
        if let Some(setup) = setup {
            s.shell.direct.call.setup = None;
            ready(s, setup);
            changed = true;
        }
    }
    if !s.shell.direct.opened && matches!(s.direct_call.phase(), LivePhase::Consent(_)) {
        s.direct_call.dismiss();
        changed = true;
    }
    if s.direct_call.is_running()
        && let Some(backend) = active_backend(s)
    {
        let open = open_conversation(s, &backend);
        s.direct_call.follow_conversation(open);
    }
    // The server runs this call's tools: none ever reaches the application.
    changed | s.direct_call.pump().0
}

fn ready(s: &mut State, setup: Option<Setup>) {
    let Some((caps, engine)) = setup else {
        live_voice::fail(s, Owner::Direct, LiveStopReason::Connection);
        return;
    };
    let (Some(engine), Some(backend)) = (engine, active_backend(s)) else {
        crate::settings::open_voice(s);
        return;
    };
    let agreed =
        live_voice::consent_given(Owner::Direct, &s.direct_call, &backend, Some(&caps), engine);
    s.shell.direct.call.capabilities = Some(caps);
    if agreed {
        start(s, &backend, engine);
    } else {
        live_voice::ask_consent(s, Owner::Direct, engine);
    }
}

fn agree(s: &mut State, engine: LiveVoiceEngine) {
    let Some(backend) = active_backend(s) else {
        hang_up(s);
        return;
    };
    live_voice::record_consent(
        Owner::Direct,
        &mut s.direct_call,
        &backend,
        s.shell.direct.call.capabilities.as_deref(),
        engine,
    );
    start(s, &backend, engine);
}

/// The conversation on screen, when it belongs to the server of the call.
fn open_conversation(s: &State, call: &Backend) -> Option<String> {
    if s.screen.is_launcher() {
        return None;
    }
    s.composer
        .picker
        .backend()
        .filter(|open| open.client.same_connection(&call.client) && !open.session.is_empty())
        .map(|open| open.session.clone())
}

fn start(s: &mut State, backend: &Backend, engine: LiveVoiceEngine) {
    live_voice::silence_other_voices(s);
    let caps = s.shell.direct.call.capabilities.as_deref();
    let conversation = caps
        .is_some_and(|caps| caps.direct_call_conversations)
        .then(|| open_conversation(s, backend));
    let memory = caps
        .is_some_and(|caps| caps.live_voice_updates)
        .then(|| s.direct_call.recall_memory(Owner::Direct, backend))
        .flatten();
    live_voice::connect(
        s,
        Owner::Direct,
        backend,
        engine,
        LiveVoiceClientMessage::StartDirect {
            conversation,
            memory,
        },
    );
}

pub(super) fn button(s: &State, scope: &Rc<()>) -> Option<El> {
    if active_backend(s).is_none() || !live_audio_supported() {
        return None;
    }
    let active = active(s);
    let label = t(if active {
        "direct.call.end"
    } else {
        "direct.call.start"
    });
    Some(theme::call_button(
        label,
        active,
        screen::action_tx(scope, toggle),
    ))
}

/// The call inside Direct: consent, then status and controls.
pub(super) fn strip(s: &State, scope: &Rc<()>) -> Option<El> {
    let live = &s.direct_call;
    match live.phase() {
        LivePhase::Closed => None,
        LivePhase::Consent(engine) => {
            let (title, audio, billing) = live_voice::consent_text(engine);
            Some(theme::call_consent(
                &title,
                [&audio, t("direct.call.consent"), &billing],
                t("alertDialog.actions.cancel"),
                t("voice.live.consent.start"),
                screen::action_tx(scope, |s, _| hang_up(s)),
                screen::action_tx(scope, move |s, _| agree(s, engine)),
            ))
        }
        LivePhase::Starting(engine) | LivePhase::Live(engine) | LivePhase::Ended(engine, _) => {
            Some(theme::call_bar(
                theme::CallBar {
                    label: t("direct.call.start"),
                    status: live_voice::status(live),
                    mute_label: t("voice.live.mute"),
                    interrupt_label: live_voice::interrupt_label(engine),
                    hang_up_label: t(if live.is_running() {
                        "direct.call.end"
                    } else {
                        "toastHistory.close"
                    }),
                    can_interrupt: live_voice::can_interrupt(live),
                },
                screen::action_tx(scope, |s, _| s.direct_call.toggle_mute()),
                screen::action_tx(scope, |s, _| s.direct_call.interrupt(true)),
                screen::action_tx(scope, |s, _| hang_up(s)),
            ))
        }
    }
}

/// The same call while Direct is closed.
pub(super) fn dock(s: &State, output: &mut Vec<El>) {
    live_voice::dock(
        s,
        Owner::Direct,
        ("", t("direct.title")),
        |s, _| hang_up(s),
        output,
    );
}
