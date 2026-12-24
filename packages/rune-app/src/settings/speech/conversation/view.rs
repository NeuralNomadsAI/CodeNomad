//! Conversation card of Preferences → Voice.
use super::super::{CapState, Card, Picker, Speech, view::voice_field};
use super::VoiceConversation;
use crate::{
    platform::{self, speech::choice},
    settings::preferences::{Owner, Preferences},
    strings::t,
};
use codenomad_client::settings::speech::{
    SoundKey, VoiceConversationEngine, normalize_speech_settings,
};
use rune::{El, col};
use rune_theme_codenomad::{
    feedback::{inline_error, retry_row},
    layout::Layout,
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl VoiceConversation {
    /// Why the chosen engine cannot talk. The page's retry row covers a server that cannot be read.
    fn problem(&self, speech: &Speech, prefs: &Preferences) -> Option<&'static str> {
        if speech.cap_state() == CapState::Unsupported {
            return Some("settings.voice.unavailable");
        }
        if speech.cap_failed()
            || prefs.speech_server_failed()
            || !self.engine_loaded
            || speech.cap_state() == CapState::Loading
        {
            return None;
        }
        let caps = speech.loaded_capabilities()?;
        let Some(provider) = self.engine.provider() else {
            let saved = normalize_speech_settings(prefs.saved(Owner::Server));
            let playing = platform::speech::playback_available();
            let voice = choice::voice(Some(caps), saved.playback_mode, saved.tts_format);
            return if playing && voice.is_some() {
                None
            } else if !playing || !caps.available || !caps.tts_configured || !caps.supports_tts {
                Some("voice.command.setupPlayback")
            } else {
                Some("voice.command.unsupportedFormat")
            };
        };
        let Some(live) = caps.voice_conversation else {
            return Some("settings.voice.conversation.unsupported");
        };
        prefs.saved(Owner::Server)?;
        let entry = caps.sound_provider(provider.sound_provider());
        if entry.is_none_or(|entry| entry.key == SoundKey::Missing) {
            Some("settings.voice.conversation.keyMissing")
        } else if entry.is_some_and(|entry| entry.live_model.is_none()) {
            Some("settings.voice.conversation.modelMissing")
        } else if !live.provider(provider).configured {
            Some("settings.voice.notConfigured")
        } else {
            (!platform::speech::live_audio::live_audio_available())
                .then_some("voice.command.device")
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::settings::speech) fn view<S: 'static>(
        &self,
        speech: &Speech,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        active: bool,
        add: El,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Speech,
    ) -> El {
        let caps = speech.loaded_capabilities();
        let supported = caps.is_some_and(|c| c.voice_conversation.is_some());
        let server_loaded = prefs.saved(Owner::Server).is_some();
        let unavailable =
            self.engine_read_failed || speech.cap_failed() || prefs.speech_server_failed();
        let saving = prefs.speech.saving();
        let entry = self
            .engine
            .provider()
            .and_then(|engine| caps?.sound_provider(engine.sound_provider()));

        // Only the engines that work are offered, and the current one.
        let audio = platform::speech::live_audio::live_audio_available();
        let live = caps.and_then(|c| c.voice_conversation);
        let engines: Vec<VoiceConversationEngine> = VoiceConversationEngine::ALL
            .into_iter()
            .filter(|&engine| {
                engine == self.engine
                    || engine.provider().is_none_or(|provider| {
                        audio && live.is_some_and(|live| live.provider(provider).configured)
                    })
            })
            .collect();
        let engine_labels: Vec<&str> = engines.iter().map(|e| t(e.label_key())).collect();
        let engine_index = engines.iter().position(|e| *e == self.engine);
        let engine_disabled = !active
            || caps.is_none()
            || !self.engine_loaded
            || unavailable
            || self.changing_engine
            || saving;
        let engine_shared = shared.clone();
        let engine_picker = chrome::build_stacked_picker(
            chrome::wide_picker(
                "speech-conversation-engine",
                t("settings.voice.conversation.engine"),
                &engine_labels,
            )
            .selected_index(engine_index)
            .disabled(engine_disabled)
            .open(speech.open_picker == Some(Picker::ConversationEngine) && !engine_disabled)
            .on_toggle(move |s: &mut S| {
                let sp = access(s);
                sp.open_picker = (sp.open_picker != Some(Picker::ConversationEngine))
                    .then_some(Picker::ConversationEngine);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose_index(move |s: &mut S, index, _, _| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some(&next) = engines.get(index) {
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

        let mut notes = Vec::new();
        notes.extend(self.problem(speech, prefs).map(|key| inline_error(t(key))));
        if self.engine_read_failed {
            let retry_shared = shared.clone();
            notes.push(retry_row(
                t("settings.voice.conversation.loadError"),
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
            ));
        } else if self.engine_save_failed {
            notes.push(inline_error(t("settings.voice.conversation.saveError")));
        }
        let engine_row = chrome::account_picker_row(
            t("settings.voice.conversation.title"),
            engine_picker,
            [add],
        );
        let mut rows = vec![chrome::row_with_notes(engine_row, notes)];

        if entry.is_some() && supported {
            let edit_disabled =
                !active || saving || self.changing_engine || !server_loaded || unavailable;
            let save_shared = shared.clone();
            let voice = voice_field(
                &self.voice,
                "speech-conversation-voice",
                "speech-conversation-save",
                t("settings.voice.conversation.voice"),
                edit_disabled,
                saving,
                move |s: &mut S| &mut access(s).conversation.voice.edit,
                move |s: &mut S| {
                    let sp = access(s);
                    if let Some(patch) = sp.conversation.voice.patch("liveVoice") {
                        sp.save(&mut save_shared.borrow_mut(), Card::Conversation, patch);
                    }
                },
            );
            let failed = speech
                .save_failed(prefs, Card::Conversation)
                .then(|| inline_error(t("settings.speech.save.error")));
            rows.push(chrome::row_with_notes(voice, failed));
        }

        let card = col()
            .key("voice-conversation")
            .role("region")
            .label(t("settings.voice.conversation.title"))
            .full_width()
            .child(chrome::divided_rows(rows));
        chrome::card(card)
    }
}
