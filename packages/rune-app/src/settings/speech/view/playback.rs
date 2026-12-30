//! Playback card: who reads aloud, the voice name, the playback test and how it plays.
use super::super::{CapState, Card, Picker, Speech, TestPlaybackPhase};
use super::{provider_choices, voice_field};
use crate::{platform, settings::preferences::Preferences, strings::t};
use codenomad_client::settings::{Owner, speech::SoundProvider};
use rune::{El, col};
use rune_theme_codenomad::{feedback::inline_error, layout::Layout, settings as chrome};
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

    /// Why the chosen voice cannot read. Mode and format show their own.
    fn playback_problem(&self, prefs: Option<&Preferences>) -> Option<&'static str> {
        if self.reads_with_system() {
            return (!platform::speech::system_voice::available())
                .then_some("settings.voice.unavailable");
        }
        let prefs = prefs?;
        // The page's retry row covers a server that cannot be read.
        if self.cap_failed() || prefs.speech_server_failed() {
            return None;
        }
        match self.cap_state() {
            CapState::Idle | CapState::Loading => None,
            CapState::Unsupported => Some("settings.voice.unavailable"),
            CapState::Loaded => match self.loaded_capabilities()? {
                _ if prefs.saved(Owner::Server).is_none() => None,
                caps if !caps.available || !caps.supports_tts => Some("settings.voice.unavailable"),
                caps if !caps.tts_configured => Some("settings.voice.notConfigured"),
                _ => None,
            },
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn view_playback_card<S: 'static>(
        &self,
        shared: Option<&Rc<RefCell<Preferences>>>,
        device: &Rc<RefCell<Preferences>>,
        prefs: Option<&Preferences>,
        active: bool,
        add: Option<El>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let saving = prefs.is_some_and(|p| p.speech.saving());
        let server_ready = active && prefs.is_some_and(|p| p.speech_server_ready());
        let caps = prefs.and_then(|_| self.loaded_capabilities());
        let server_unavailable =
            prefs.is_none() || self.cap_failed() || prefs.is_some_and(|p| p.speech_server_failed());

        let chosen = caps.and_then(|caps| caps.tts_provider.clone());
        let system_label = t("settings.speech.device.system");
        // The device's voices stand for no provider, so nothing is missing while they read.
        let mut choices = caps.map_or_else(Vec::new, |caps| {
            let picked = chosen.as_deref();
            provider_choices(caps, SoundProvider::reads_aloud, picked, &[system_label])
        });
        choices.retain(|choice| !self.reads_with_system() || !choice.2);
        // The device's voices are asked before rendering (`poll_capabilities` or `DeviceSpeech::refresh`).
        let system = self.reads_with_system()
            || (caps.is_some() || self.device.loaded)
                && platform::speech::system_voice::available();
        if system {
            choices.push((SYSTEM.to_owned(), system_label.to_owned(), false));
        }
        let labels: Vec<&str> = choices.iter().map(|choice| choice.1.as_str()).collect();
        let flags: Vec<bool> = choices
            .iter()
            .map(|choice| choice.2 || (!server_ready && choice.0 != SYSTEM))
            .collect();
        let shown = if self.reads_with_system() {
            SYSTEM
        } else {
            chosen.as_deref().unwrap_or_default()
        };
        let current = choices.iter().position(|choice| choice.0 == shown);
        let disabled = !active
            || saving
            || choices.is_empty()
            || (!server_ready && !(server_unavailable && system));
        let open = self.open_picker == Some(Picker::PlaybackProvider) && !disabled;
        let owner = shared.cloned();
        let options = choices.clone();
        let provider_picker = chrome::build_stacked_picker(
            chrome::wide_picker(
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
                } else if let Some(owner) = &owner {
                    let patch = json!({"speech": {"ttsProvider": id}});
                    let started = sp.save(&mut owner.borrow_mut(), Card::Playback, patch);
                    sp.device_follows_save = started.then_some(Card::Playback);
                }
            }),
            layers,
        );

        let named = !self.reads_with_system()
            && caps.is_some_and(|caps| {
                caps.tts_provider
                    .as_deref()
                    .and_then(|id| caps.sound_provider(id))
                    .is_some()
            });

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
                !active || !can_test || (!self.reads_with_system() && !server_ready),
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
        let (test_shared, test_device) = (shared.cloned(), device.clone());
        let test =
            chrome::tool_icon_button(test_icon, test_label, test_disabled, move |s: &mut S, _| {
                let prefs = test_shared.as_ref().map(|owner| owner.borrow());
                access(s).toggle_test_playback(prefs.as_deref(), &test_device.borrow());
            })
            .busy(test_busy)
            .key("speech-test-playback");

        let mut notes = Vec::new();
        notes.extend(self.playback_problem(prefs).map(|key| inline_error(t(key))));
        notes.extend(self.test_playback_error.map(|key| inline_error(t(key))));
        if prefs.is_some_and(|p| self.save_failed(p, Card::Playback)) {
            notes.push(inline_error(t("settings.speech.save.error")));
        }
        let provider_row = chrome::aligned_picker_row(
            t("settings.voice.playback.title"),
            provider_picker,
            [add, Some(test)].into_iter().flatten(),
        );
        let mut rows = vec![chrome::row_with_notes(provider_row, notes)];
        if named && let (Some(save_shared), Some(prefs)) = (shared, prefs) {
            let save_shared = save_shared.clone();
            let voice = voice_field(
                &self.voice,
                "speech-tts-voice",
                "speech-save",
                t("settings.voice.conversation.voice"),
                !server_ready,
                saving,
                move |s: &mut S| &mut access(s).voice.edit,
                move |s: &mut S| {
                    let sp = access(s);
                    if let Some(patch) = sp.voice.patch("ttsVoice") {
                        sp.save(&mut save_shared.borrow_mut(), Card::PlaybackVoice, patch);
                    }
                },
            );
            let failed = self
                .save_failed(prefs, Card::PlaybackVoice)
                .then(|| inline_error(t("settings.speech.save.error")));
            rows.push(chrome::row_with_notes(voice, failed));
        }
        // The device's voices take neither.
        if !self.reads_with_system() && shared.is_some() {
            let own = device.borrow();
            rows.extend(self.playback_option_rows(device, &own, active, layers, access));
        }

        let card = col()
            .role("region")
            .label(t("settings.voice.playback.title"))
            .full_width()
            .child(chrome::divided_rows(rows));
        chrome::card(card)
    }
}
