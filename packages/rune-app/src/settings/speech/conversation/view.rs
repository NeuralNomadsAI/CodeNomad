//! Conversation card rendering for Preferences → Voice.
use super::super::{CapState, Card, Picker, Speech};
use super::{
    VoiceConversation,
    storage::{current_origin, has_local_live_voice_consent},
};
use crate::{
    platform,
    settings::preferences::{Owner, Preferences},
    strings::t,
};
use codenomad_client::settings::speech::{
    SoundKey, SpeechPlaybackSupport, VoiceConversationEngine, normalize_speech_settings,
    speech_playback_support,
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl VoiceConversation {
    pub(in crate::settings::speech) fn view<S: 'static>(
        &self,
        speech: &Speech,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Speech,
    ) -> El {
        let caps = speech.loaded_capabilities();
        let supported = caps.is_some_and(|c| c.voice_conversation.is_some());
        let server_loaded = prefs.saved(Owner::Server).is_some();
        let server_failed = prefs.speech_server_failed();
        let unavailable = self.engine_read_failed || speech.cap_failed() || server_failed;
        let saving = prefs.speech.saving();
        let entry = self
            .engine
            .provider()
            .and_then(|engine| caps?.sound_provider(engine.sound_provider()));

        let speech_saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let status = if speech.cap_state() == CapState::Unsupported {
            t("settings.voice.unavailable")
        } else if unavailable {
            t("settings.voice.conversation.loadError")
        } else if !self.engine_loaded || speech.cap_state() == CapState::Loading {
            t("settings.speech.status.loading")
        } else if let Some(provider) = self.engine.provider() {
            if !supported {
                t("settings.voice.conversation.unsupported")
            } else if !server_loaded {
                t("settings.speech.status.loading")
            } else {
                if entry.is_none_or(|entry| entry.key == SoundKey::Missing) {
                    t("settings.voice.conversation.keyMissing")
                } else if entry.is_some_and(|entry| entry.live_model.is_none()) {
                    t("settings.voice.conversation.modelMissing")
                } else if !caps
                    .and_then(|c| c.voice_conversation)
                    .is_some_and(|vc| vc.provider(provider).configured)
                {
                    t("settings.voice.notConfigured")
                } else if !platform::speech::live_audio::live_audio_available() {
                    t("voice.command.device")
                } else {
                    let has_consent = caps.is_some_and(|c| {
                        if !cfg!(target_arch = "wasm32") && c.desktop_voice_conversation_engine {
                            c.has_desktop_live_voice_consent(self.engine, false)
                        } else {
                            current_origin(prefs).is_some_and(|origin| {
                                has_local_live_voice_consent(&origin, self.engine)
                            })
                        }
                    });
                    if has_consent {
                        t("settings.voice.ready")
                    } else {
                        t("settings.voice.conversation.confirmationRequired")
                    }
                }
            }
        } else {
            match caps {
                None => t("settings.speech.status.loading"),
                Some(c)
                    if !c.available
                        || !c.tts_configured
                        || !c.supports_tts
                        || !platform::speech::playback_available() =>
                {
                    t("voice.command.setupPlayback")
                }
                Some(c) => {
                    if speech_playback_support(
                        speech_saved.playback_mode,
                        speech_saved.tts_format,
                        c,
                    ) == SpeechPlaybackSupport::Available
                    {
                        t("settings.voice.ready")
                    } else {
                        t("voice.command.unsupportedFormat")
                    }
                }
            }
        };

        let engine_labels = VoiceConversationEngine::ALL.map(|e| t(e.label_key()));
        let disabled_opts = [false, !supported, !supported];
        let engine_idx = VoiceConversationEngine::ALL
            .iter()
            .position(|e| *e == self.engine)
            .unwrap_or(0);
        let engine_disabled = !active
            || caps.is_none()
            || !self.engine_loaded
            || unavailable
            || self.changing_engine
            || saving;
        let engine_shared = shared.clone();
        let engine_picker = chrome::build_stacked_picker(
            chrome::picker(
                "speech-conversation-engine",
                t("settings.voice.conversation.engine"),
                &engine_labels,
            )
            .current(Some(engine_labels[engine_idx]))
            .disabled(engine_disabled)
            .disabled_options(&disabled_opts)
            .open(speech.open_picker == Some(Picker::ConversationEngine) && !engine_disabled)
            .on_toggle(move |s: &mut S| {
                let sp = access(s);
                sp.open_picker = (sp.open_picker != Some(Picker::ConversationEngine))
                    .then_some(Picker::ConversationEngine);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose(move |s: &mut S, chosen, _| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some(idx) = engine_labels.iter().position(|lbl| *lbl == chosen) {
                    let next = VoiceConversationEngine::ALL[idx];
                    let wake = sp.wake.clone();
                    let caps_clone = sp.cached_caps.clone();
                    sp.conversation.change_engine(
                        next,
                        &engine_shared.borrow(),
                        caps_clone.as_ref(),
                        wake.as_ref(),
                    );
                }
            }),
            layers,
        );

        let mut card = col()
            .key("voice-conversation")
            .role("region")
            .label(t("settings.voice.conversation.title"))
            .full_width()
            .separate(Space::Sm)
            .child(chrome::card_header(
                t("settings.voice.conversation.title"),
                Some(status),
            ))
            .child(chrome::picker_row(
                t("settings.voice.conversation.engine"),
                None,
                engine_picker,
            ));

        if unavailable {
            let retry_shared = shared.clone();
            card = card.child(
                layout::action_row().child(
                    chrome::secondary_action(
                        t("settings.voice.retry"),
                        !active || !prefs.can_retry(),
                        move |s: &mut S| {
                            let sp = access(s);
                            sp.conversation.retry();
                            sp.request_retry(&mut retry_shared.borrow_mut());
                        },
                    )
                    .key("speech-conversation-retry"),
                ),
            );
        } else if self.engine_save_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.voice.conversation.saveError",
            )));
        }

        if entry.is_some() && supported {
            let edit_disabled =
                !active || saving || self.changing_engine || !server_loaded || unavailable;
            let voice = form_controls::build_text_input(
                layout::literal_field(&self.voice.edit)
                    .label(t("settings.voice.conversation.voice"))
                    .disabled(edit_disabled)
                    .on_edit(move |s: &mut S| &mut access(s).conversation.voice.edit),
            )
            .key("speech-conversation-voice");
            card = card.child(chrome::field_row(
                t("settings.voice.conversation.voice"),
                None,
                voice,
            ));
            if speech.save_failed(prefs, Card::Conversation) {
                card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                    "settings.speech.save.error",
                )));
            }
            let save_shared = shared.clone();
            card = card.child(
                chrome::trailing_action_row().child(
                    chrome::primary_action(
                        t("settings.speech.save.action"),
                        !self.voice.dirty() || edit_disabled,
                        move |s: &mut S| {
                            let sp = access(s);
                            if let Some(patch) = sp.conversation.voice.patch("liveVoice") {
                                sp.save(&mut save_shared.borrow_mut(), Card::Conversation, patch);
                            }
                        },
                    )
                    .key("speech-conversation-save"),
                ),
            );
        }

        chrome::card(card)
    }
}
