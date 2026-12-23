//! Playback card: who reads aloud, the voice name and the playback test.
use super::super::{CapState, Card, Picker, Speech, TestPlaybackPhase};
use super::provider_choices;
use crate::{platform, settings::preferences::Preferences, strings::t};
use codenomad_client::settings::{
    Owner,
    speech::{
        SoundProvider, SpeechPlaybackSupport, normalize_speech_settings, speech_playback_support,
    },
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

/// The picker's entry for the device's own voices; no provider takes this id.
const SYSTEM: &str = "system";

impl Speech {
    /// Whether the device's voices are the ones shown: chosen here, or no provider can read.
    pub(in crate::settings::speech) fn reads_with_system(&self) -> bool {
        platform::speech::system_voice::chosen()
            || self.loaded_capabilities().is_some_and(|caps| {
                !caps.tts_configured
                    && !caps.sound_providers.iter().any(SoundProvider::reads_aloud)
                    && platform::speech::system_voice::available()
            })
    }

    fn playback_status(&self, prefs: &Preferences) -> &'static str {
        if prefs.speech_server_failed() || self.cap_failed() {
            return t("settings.speech.status.error");
        }
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        match self.cap_state() {
            CapState::Idle | CapState::Loading => t("settings.speech.status.loading"),
            CapState::Unsupported => t("settings.voice.unavailable"),
            CapState::Loaded => match self.loaded_capabilities() {
                _ if prefs.saved(Owner::Server).is_none() => t("settings.speech.status.loading"),
                _ if self.reads_with_system() => {
                    if platform::speech::system_voice::available() {
                        t("settings.voice.ready")
                    } else {
                        t("settings.voice.unavailable")
                    }
                }
                Some(caps) if !caps.available || !caps.supports_tts => {
                    t("settings.voice.unavailable")
                }
                Some(caps) if !caps.tts_configured => t("settings.voice.notConfigured"),
                Some(caps) => {
                    match speech_playback_support(saved.playback_mode, saved.tts_format, caps) {
                        SpeechPlaybackSupport::Available => t("settings.speech.status.configured"),
                        _ => t("voice.command.unsupportedFormat"),
                    }
                }
                None => t("settings.speech.status.loading"),
            },
        }
    }

    pub(super) fn view_playback_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let saving = prefs.speech.saving();
        let ready = active && prefs.speech_server_ready();
        let caps = self.loaded_capabilities();

        let chosen = caps.and_then(|caps| caps.tts_provider.clone());
        let system_label = t("settings.speech.device.system");
        // The device's voices stand for no provider, so nothing is missing while they read.
        let mut choices = caps.map_or_else(Vec::new, |caps| {
            let picked = chosen.as_deref();
            provider_choices(caps, SoundProvider::reads_aloud, picked, &[system_label])
        });
        choices.retain(|choice| !self.reads_with_system() || !choice.2);
        // The device's voices are asked once the server has answered (`poll_capabilities`).
        let system = self.reads_with_system()
            || caps.is_some() && platform::speech::system_voice::available();
        if system {
            choices.push((SYSTEM.to_owned(), system_label.to_owned(), false));
        }
        let labels: Vec<&str> = choices.iter().map(|choice| choice.1.as_str()).collect();
        let flags: Vec<bool> = choices.iter().map(|choice| choice.2).collect();
        let shown = if self.reads_with_system() {
            SYSTEM
        } else {
            chosen.as_deref().unwrap_or_default()
        };
        let current = choices.iter().position(|choice| choice.0 == shown);
        let disabled = !ready || choices.is_empty();
        let open = self.open_picker == Some(Picker::PlaybackProvider) && !disabled;
        let owner = shared.clone();
        let options = choices.clone();
        let provider_picker = chrome::build_stacked_picker(
            chrome::picker(
                "speech-playback-provider",
                t("settings.speech.provider.title"),
                &labels,
            )
            .selected_index(current)
            .disabled(disabled)
            .disabled_options(&flags)
            .open(open)
            .on_toggle(move |s: &mut S| {
                access(s).open_picker = (!open).then_some(Picker::PlaybackProvider);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose_index(move |s: &mut S, index, _, _| {
                let sp = access(s);
                sp.open_picker = None;
                let Some((id, ..)) = options.get(index) else {
                    return;
                };
                // The device's own voices are this device's choice; the server keeps its provider.
                sp.device_follows_save = None;
                if id == SYSTEM {
                    platform::speech::system_voice::choose(true);
                } else if chosen.as_ref() == Some(id) {
                    platform::speech::system_voice::choose(false);
                } else {
                    let patch = json!({"speech": {"ttsProvider": id}});
                    let started = sp.save(&mut owner.borrow_mut(), Card::Playback, patch);
                    sp.device_follows_save = started.then_some(Card::Playback);
                }
            }),
            layers,
        );

        let mut rows = vec![chrome::picker_row(
            t("settings.speech.provider.title"),
            None,
            provider_picker,
        )];
        let named = !self.reads_with_system()
            && caps.is_some_and(|caps| {
                caps.tts_provider
                    .as_deref()
                    .and_then(|id| caps.sound_provider(id))
                    .is_some()
            });
        if named {
            let field = form_controls::build_text_input(
                layout::literal_field(&self.voice.edit)
                    .label(t("settings.speech.ttsVoice.title"))
                    .disabled(!ready)
                    .on_edit(move |s: &mut S| &mut access(s).voice.edit),
            )
            .key("speech-tts-voice");
            rows.push(chrome::field_row(
                t("settings.speech.ttsVoice.title"),
                None,
                field,
            ));
        }

        // A typed voice is heard once saved.
        let can_test = platform::speech::playback_available()
            && !self.voice.dirty()
            && if self.reads_with_system() {
                platform::speech::system_voice::available()
            } else {
                caps.is_some_and(|c| c.available && c.supports_tts && c.tts_configured)
            };
        let (test_label, test_icon, test_disabled, test_busy) = match &self.test_playback {
            TestPlaybackPhase::Idle => (
                t("settings.speech.testPlayback.action"),
                "volume",
                !can_test || !ready,
                false,
            ),
            TestPlaybackPhase::Generating { .. } => (
                t("settings.speech.testPlayback.generating"),
                "volume",
                false,
                true,
            ),
            TestPlaybackPhase::Playing(_) => {
                (t("settings.speech.testPlayback.stop"), "stop", false, false)
            }
        };
        let test_shared = shared.clone();
        let save_shared = shared.clone();
        let mut actions = chrome::trailing_action_row().child(
            chrome::icon_label_action(test_icon, test_label, test_disabled, move |s: &mut S, _| {
                let prefs = test_shared.borrow();
                access(s).toggle_test_playback(&prefs);
            })
            .busy(test_busy)
            .key("speech-test-playback"),
        );
        if named {
            actions = actions.child(
                chrome::primary_action(
                    t(if saving {
                        "settings.speech.save.saving"
                    } else {
                        "settings.speech.save.action"
                    }),
                    !ready || !self.voice.dirty(),
                    move |s: &mut S| {
                        let sp = access(s);
                        if let Some(patch) = sp.voice.patch("ttsVoice") {
                            sp.save(&mut save_shared.borrow_mut(), Card::Playback, patch);
                        }
                    },
                )
                .busy(saving)
                .key("speech-save"),
            );
        }
        let server_failed = prefs.speech_server_failed();
        if prefs.speech.failed || server_failed || self.cap_failed() {
            let retry_shared = shared.clone();
            actions = actions.child(
                layout::button(
                    t("settings.voice.retry"),
                    !active || saving || !prefs.can_retry(),
                    move |s: &mut S| {
                        access(s).request_retry(&mut retry_shared.borrow_mut());
                    },
                )
                .key("speech-retry"),
            );
        }

        let mut card = col()
            .role("region")
            .label(t("settings.voice.playback.title"))
            .full_width()
            .separate(Space::Sm)
            .child(chrome::card_header(
                t("settings.voice.playback.title"),
                Some(self.playback_status(prefs)),
            ))
            .child(chrome::divided_rows(rows));

        let streaming_missing = !self.reads_with_system()
            && caps.is_some_and(|c| {
                c.available
                    && c.tts_configured
                    && c.supports_tts
                    && speech_playback_support(saved.playback_mode, saved.tts_format, c)
                        == SpeechPlaybackSupport::ProviderStreamingUnavailable
            });
        if streaming_missing {
            card = card.child(
                text(t("settings.speech.compatibility.streamingUnavailable"))
                    .wrap()
                    .role("status"),
            );
        }
        card = card.child(actions);
        if let Some(err_key) = self.test_playback_error {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
        }
        if self.save_failed(prefs, Card::Playback) {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.speech.save.error",
            )));
        } else if server_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "rune.connect_error",
            )));
        }

        chrome::card(card)
    }
}
