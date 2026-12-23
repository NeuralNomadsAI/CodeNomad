//! Playback card rendering and status helpers for Preferences → Voice.
use super::super::{CapState, InfoTip, Picker, Speech, TestPlaybackPhase, TextField};
use crate::{platform, settings::preferences::Preferences, strings::t};
use codenomad_client::settings::speech::{
    DEFAULT_PROVIDER, SpeechPlaybackMode, SpeechPlaybackSupport, SpeechSettings, SpeechTtsFormat,
    speech_playback_support, url_display_host,
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, catalogue, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    fn playback_status(
        &self,
        saved: &SpeechSettings,
        server_loaded: bool,
        server_failed: bool,
    ) -> &'static str {
        if let Some(key) = platform::VOICE_UNAVAILABLE {
            return t(key);
        }
        if server_failed || self.cap_failed() {
            return t("settings.speech.status.error");
        }
        match self.cap_state() {
            CapState::Idle | CapState::Loading => t("settings.speech.status.loading"),
            CapState::Unsupported => t("settings.voice.unavailable"),
            CapState::Loaded => match self.loaded_capabilities() {
                _ if !server_loaded => t("settings.speech.status.loading"),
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

    fn provider_label(&self) -> String {
        let Some(caps) = self.loaded_capabilities().filter(|c| c.available) else {
            return t("settings.voice.unavailable").to_owned();
        };
        let url = if caps.separate_providers {
            caps.tts_base_url.as_deref()
        } else {
            caps.base_url.as_deref()
        };
        if let Some(host) = url.and_then(url_display_host) {
            return host;
        }
        if caps.provider == DEFAULT_PROVIDER || caps.provider.is_empty() {
            t("settings.voice.playback.openaiCompatible").to_owned()
        } else {
            caps.provider.clone()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view_playback_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        saved: &SpeechSettings,
        active: bool,
        saving: bool,
        server_loaded: bool,
        server_failed: bool,
        server_ready: bool,
        fields_disabled: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mode = self.drafts.playback_mode.unwrap_or(saved.playback_mode);
        let format = self.drafts.tts_format.unwrap_or(saved.tts_format);
        let separate_supported = self.separate_supported();
        let separate = separate_supported
            && self
                .drafts
                .separate_providers
                .unwrap_or(saved.separate_providers);
        let dirty = self.pending_patch(saved).is_some();

        let mode_labels = SpeechPlaybackMode::ALL.map(|m| t(m.label_key()));
        let mode_index = SpeechPlaybackMode::ALL
            .iter()
            .position(|&m| m == mode)
            .unwrap_or(0);
        let mode_open = self.open_picker == Some(Picker::PlaybackMode) && !fields_disabled;
        let mode_picker = chrome::build_stacked_picker(
            chrome::wide_picker(
                "speech-playback-mode",
                t("settings.speech.playbackMode.title"),
                &mode_labels,
            )
            .current(Some(mode_labels[mode_index]))
            .disabled(fields_disabled)
            .open(mode_open)
            .on_toggle(move |s: &mut S| {
                access(s).open_picker = (!mode_open).then_some(Picker::PlaybackMode);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose(move |s: &mut S, label, _| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some(pos) = mode_labels.iter().position(|&l| l == label) {
                    sp.drafts.playback_mode = Some(SpeechPlaybackMode::ALL[pos]);
                }
            }),
            layers,
        );
        let mode_info = info_trigger::tip(
            t("settings.speech.playbackMode.title"),
            t("settings.speech.playbackMode.subtitle"),
            self.info_open == Some(InfoTip::PlaybackMode),
            move |s: &mut S| {
                let sp = access(s);
                sp.info_open =
                    (sp.info_open != Some(InfoTip::PlaybackMode)).then_some(InfoTip::PlaybackMode);
            },
        )
        .key("speech-info-playbackMode");

        let voice_field = chrome::tracked_text_field(
            &self.drafts.tts_voice.edit,
            "speech-tts-voice",
            t("settings.speech.ttsVoice.title"),
            None,
            false,
            fields_disabled,
            move |s| &mut access(s).drafts.tts_voice.edit,
            move |s| access(s).drafts.on_text_change(TextField::TtsVoice),
        );

        let fmt_labels: Vec<&str> = SpeechTtsFormat::ALL.iter().map(|f| f.label()).collect();
        let fmt_index = SpeechTtsFormat::ALL
            .iter()
            .position(|&f| f == format)
            .unwrap_or(0);
        let fmt_open = self.open_picker == Some(Picker::TtsFormat) && !fields_disabled;
        let fmt_picker = chrome::build_stacked_picker(
            chrome::wide_picker(
                "speech-tts-format",
                t("settings.speech.ttsFormat.title"),
                &fmt_labels,
            )
            .current(Some(fmt_labels[fmt_index]))
            .disabled(fields_disabled)
            .open(fmt_open)
            .on_toggle(move |s: &mut S| {
                access(s).open_picker = (!fmt_open).then_some(Picker::TtsFormat);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose(move |s: &mut S, label, _| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some(pos) = SpeechTtsFormat::ALL.iter().position(|f| f.label() == label) {
                    sp.drafts.tts_format = Some(SpeechTtsFormat::ALL[pos]);
                }
            }),
            layers,
        );

        let compatibility_warning = self.loaded_capabilities().and_then(|c| {
            if platform::VOICE_UNAVAILABLE.is_some() {
                return None;
            }
            if !c.available || !c.tts_configured || !c.supports_tts {
                return None;
            }
            match speech_playback_support(mode, format, c) {
                SpeechPlaybackSupport::ProviderStreamingUnavailable => {
                    Some(t("settings.speech.compatibility.streamingUnavailable").to_owned())
                }
                SpeechPlaybackSupport::BrowserStreamingUnavailable => {
                    Some(streaming_format_warning(cfg!(mobile)))
                }
                _ => None,
            }
        });

        let credentials_body = self.view_credentials_body(
            saved,
            separate_supported,
            separate,
            fields_disabled,
            access,
        );

        let save_shared = shared.clone();
        let retry_shared = shared.clone();
        let save_label = t(if saving {
            "settings.speech.save.saving"
        } else {
            "settings.speech.save.action"
        });
        let test_playback_info = info_trigger::tip(
            t("settings.speech.testPlayback.action"),
            t("settings.speech.testPlayback.note"),
            self.info_open == Some(InfoTip::TestPlayback),
            move |s: &mut S| {
                let sp = access(s);
                sp.info_open =
                    (sp.info_open != Some(InfoTip::TestPlayback)).then_some(InfoTip::TestPlayback);
            },
        )
        .key("speech-info-testPlayback");
        let can_test_playback = platform::speech::playback_available()
            && self
                .loaded_capabilities()
                .is_some_and(|c| c.available && c.supports_tts && c.tts_configured);
        let (test_pb_label, test_pb_icon, test_pb_disabled, test_pb_busy) =
            match &self.test_playback {
                TestPlaybackPhase::Idle => (
                    t("settings.speech.testPlayback.action"),
                    "volume",
                    !can_test_playback || fields_disabled,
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
        let test_pb_shared = shared.clone();
        let mut playback_actions = chrome::trailing_action_row()
            .child(
                chrome::icon_label_action(
                    test_pb_icon,
                    test_pb_label,
                    test_pb_disabled,
                    move |s: &mut S, _| {
                        let prefs = test_pb_shared.borrow();
                        access(s).toggle_test_playback(&prefs, format);
                    },
                )
                .busy(test_pb_busy)
                .key("speech-test-playback"),
            )
            .child(test_playback_info)
            .child(
                chrome::primary_action(
                    save_label,
                    !active || !dirty || saving || !server_ready,
                    move |s: &mut S| {
                        access(s).save(&mut save_shared.borrow_mut());
                    },
                )
                .busy(saving)
                .key("speech-save"),
            );
        if prefs.speech.failed || server_failed || self.cap_failed() {
            playback_actions = playback_actions.child(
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
                Some(self.playback_status(saved, server_loaded, server_failed)),
            ))
            .child(chrome::divided_rows([
                chrome::setting_row(
                    t("settings.speech.provider.title"),
                    text(self.provider_label()).wrap(),
                ),
                chrome::picker_row(
                    t("settings.speech.playbackMode.title"),
                    Some(mode_info),
                    mode_picker,
                ),
                chrome::field_row(t("settings.speech.ttsVoice.title"), None, voice_field),
                chrome::picker_row(t("settings.speech.ttsFormat.title"), None, fmt_picker),
            ]));

        if let Some(warning) = compatibility_warning {
            card = card.child(text(warning).wrap().role("status"));
        }
        card = card.child(playback_actions);
        if let Some(err_key) = self.test_playback_error {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
        }
        if prefs.speech.failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.speech.save.error",
            )));
        } else if server_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "rune.connect_error",
            )));
        }

        card = card.child(
            chrome::disclosure(
                t("settings.voice.credentials.title"),
                self.credentials_open,
                credentials_body,
                move |s: &mut S| {
                    let sp = access(s);
                    sp.credentials_open = !sp.credentials_open;
                },
            )
            .key("speech-credentials"),
        );

        chrome::card(card)
    }
}

pub(super) fn streaming_format_warning(android: bool) -> String {
    if android {
        catalogue::format(
            crate::strings::locale(),
            "voice.command.unavailable",
            &[
                ("action", t("settings.speech.playbackMode.streaming")),
                ("reason", t("voice.command.unsupportedFormat")),
            ],
        )
    } else {
        t("settings.speech.compatibility.browserStreamingUnavailable").to_owned()
    }
}
