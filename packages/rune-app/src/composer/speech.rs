//! Composer dictation / voice button state driven by real `/api/speech/capabilities` reads
//! and honest platform audio-capture capability checks (never simulating recording).
use crate::{State, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::speech::{SpeechCapabilities, SpeechCapabilitiesOutcome, read_speech_capabilities},
};
use rune::El;
use rune_theme_codenomad::{
    action_menu::Item, catalogue, composer as theme_composer, workspace_tree,
};
use std::rc::Rc;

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

#[derive(Default)]
pub(crate) struct Voice {
    backend_key: Option<(String, String)>,
    state: CapState,
    read: Option<PendingCap>,
    #[cfg(test)]
    footer_active: bool,
}

impl Voice {
    pub(crate) fn reset(&mut self) {
        self.backend_key = None;
        self.state = CapState::Idle;
        self.read = None;
        #[cfg(test)]
        {
            self.footer_active = false;
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_capabilities(&mut self, caps: SpeechCapabilities) {
        self.read = None;
        self.state = CapState::Loaded(Box::new(caps));
    }

    #[cfg(test)]
    pub(crate) fn fixture_footer_active(&mut self, active: bool) {
        self.footer_active = active;
    }
}

/// Match Solid `prompt-input.tsx` (`<Show when={dictationMode()}>`): the footer microphone
/// control only mounts when dictation mode is explicitly active, never cluttering the bar
/// while idle or unavailable (dictation setup/status lives in the `…` overflow menu).
pub(crate) fn show_footer_button(s: &State) -> bool {
    #[cfg(test)]
    {
        s.composer.voice.footer_active
    }
    #[cfg(not(test))]
    {
        let _ = s;
        false
    }
}

fn backend_identity(s: &State) -> Option<(String, String)> {
    let backend = s.composer.picker.backend()?;
    Some((backend.base.clone(), backend.client_id.clone()))
}

pub(crate) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    let current = backend_identity(s);
    if s.composer.voice.backend_key != current {
        s.composer.voice.backend_key = current.clone();
        s.composer.voice.read = None;
        s.composer.voice.state = CapState::Idle;
        changed = true;
    }

    if let Some(pending) = &s.composer.voice.read {
        if let Ok(outcome) = pending.replies.try_recv() {
            let matches = s.composer.voice.backend_key.as_ref() == Some(&pending.key);
            s.composer.voice.read = None;
            if matches {
                s.composer.voice.state = match outcome {
                    SpeechCapabilitiesOutcome::Loaded(caps) => CapState::Loaded(caps),
                    SpeechCapabilitiesOutcome::Unsupported => CapState::Unsupported,
                    SpeechCapabilitiesOutcome::Failed => CapState::Error,
                };
            }
            changed = true;
        } else if pending.replies.is_closed() {
            s.composer.voice.read = None;
            changed = true;
        }
    }

    if matches!(s.composer.voice.state, CapState::Idle)
        && s.composer.voice.read.is_none()
        && let Some(key) = current
        && let Some(backend) = s.composer.picker.backend().cloned()
    {
        let (cancel, cancelled) = bounded(1);
        let (done, replies) = bounded(1);
        s.composer.voice.state = CapState::Loading;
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
            if done.send(outcome).await.is_ok() {
                wake();
            }
        });
        changed = true;
    }

    changed
}

#[cfg(target_arch = "wasm32")]
fn secure_context() -> bool {
    web_sys::window().is_some_and(|w| w.is_secure_context())
}

#[cfg(not(target_arch = "wasm32"))]
fn secure_context() -> bool {
    true
}

/// Honest unavailability reason matching `usePromptVoiceInput.ts` order.
/// Rune does not currently expose native/browser microphone capture, so once STT is configured
/// on the server this reports `voice.command.device` (or `voice.command.secureContext` on HTTP).
pub(crate) fn unavailable_reason_key(s: &State) -> &'static str {
    if s.composer.shell_mode || s.composer_editing_locked() {
        return "voice.command.composerUnavailable";
    }
    if s.no_session_composer_active() {
        return "voice.command.noSession";
    }
    match &s.composer.voice.state {
        CapState::Idle | CapState::Loading => {
            if s.composer.picker.backend().is_some() {
                "voice.command.loading"
            } else {
                "voice.command.setupDictation"
            }
        }
        CapState::Error => "voice.command.capabilitiesError",
        CapState::Unsupported => "voice.command.setupDictation",
        CapState::Loaded(caps) => {
            if !caps.available || !caps.stt_configured || !caps.supports_stt {
                "voice.command.setupDictation"
            } else if !secure_context() {
                "voice.command.secureContext"
            } else {
                "voice.command.device"
            }
        }
    }
}

pub(crate) fn button(s: &State) -> El {
    let locale = crate::strings::locale();
    let label = t("promptInput.voiceInput.dictate");
    let reason = t(unavailable_reason_key(s));
    let help = catalogue::format(
        locale,
        "voice.command.unavailable",
        &[("action", label), ("reason", reason)],
    );
    theme_composer::voice_button(label, help, true, false, |_: &mut State, _| {})
}

pub(crate) fn menu_item(s: &State) -> Rc<Item<State>> {
    let locale = crate::strings::locale();
    let reason_key = unavailable_reason_key(s);
    let label = catalogue::format(
        locale,
        "voice.command.unavailable",
        &[
            ("action", t("voice.command.dictation")),
            ("reason", t(reason_key)),
        ],
    );
    let can_open_setup = reason_key == "voice.command.setupDictation";
    let mut item = Item::new(
        "voice",
        &label,
        screen::action_tx(&s.input_scope, move |s, _| {
            if can_open_setup {
                crate::settings::open_preferences(s);
            }
        }),
    );
    item.icon = Some(Rc::new(|| {
        workspace_tree::action_glyph(&theme_composer::icons::MIC)
    }));
    item.disabled = !can_open_setup;
    Rc::new(item)
}
