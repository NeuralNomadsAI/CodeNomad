//! View rendering for Preferences → Voice (Dictation, Playback & API credentials, Conversation).
#[cfg(not(target_arch = "wasm32"))]
use super::device::DeviceEngine;
use super::{
    CapState, Direction, InfoTip, Picker, Speech, TestInputPhase, TestPlaybackPhase, TextField,
};
use crate::{
    platform,
    settings::preferences::{Owner, Preferences, behavior::GeneralToggle},
    strings::t,
};
use codenomad_client::settings::speech::{
    DEFAULT_PROVIDER, SpeechPlaybackMode, SpeechPlaybackSupport, SpeechSettings, SpeechTtsFormat,
    js_trim, normalize_speech_settings, speech_playback_support, url_display_host,
};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, field_kit,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let saving = prefs.speech.saving();
        let server_loaded = prefs.saved(Owner::Server).is_some();
        let server_failed = prefs.speech_server_failed();
        let server_ready = prefs.speech_server_ready();
        let config_unavailable = !active || !prefs.locale_ready() || !prefs.can_retry();
        let fields_disabled = !active || saving || !server_ready;

        let dictation_card =
            self.view_dictation_card(shared, &prefs, config_unavailable, layers, access);
        let playback_card = self.view_playback_card(
            shared,
            &prefs,
            &saved,
            active,
            saving,
            server_loaded,
            server_failed,
            server_ready,
            fields_disabled,
            layers,
            access,
        );
        let conversation_card = self
            .conversation
            .view(self, shared, &prefs, active, layers, access);

        col()
            .full_width()
            .separate(Space::Sm)
            .child(dictation_card)
            .child(playback_card)
            .child(conversation_card)
    }

    fn dictation_status(&self, prompt_voice_enabled: bool) -> &'static str {
        if cfg!(mobile) {
            return t(if cfg!(target_os = "android") {
                "settings.voice.android.unavailable"
            } else {
                "settings.voice.unavailable"
            });
        }
        if !prompt_voice_enabled {
            return t("settings.voice.dictation.off");
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.device.read_failed {
                return t("settings.voice.unavailable");
            }
            if !self.device.loaded {
                return t("settings.speech.status.loading");
            }
            if self.device.engine == DeviceEngine::Hex {
                let key = self.device.hex_label_key();
                return if key == "settings.speech.device.hex" {
                    t("settings.voice.ready")
                } else {
                    t(key)
                };
            }
        }
        if self.cap_failed() {
            return t("settings.speech.status.error");
        }
        match self.cap_state() {
            CapState::Idle | CapState::Loading => t("settings.speech.status.loading"),
            CapState::Unsupported => t("settings.voice.unavailable"),
            CapState::Loaded => match self.loaded_capabilities() {
                Some(caps) if !caps.available || !caps.supports_stt => {
                    t("settings.voice.unavailable")
                }
                Some(caps) if !caps.stt_configured => t("settings.voice.notConfigured"),
                Some(_) => {
                    if platform::speech::microphone_available() {
                        t("settings.voice.ready")
                    } else {
                        t("settings.voice.unavailable")
                    }
                }
                None => t("settings.speech.status.loading"),
            },
        }
    }

    fn playback_status(
        &self,
        saved: &SpeechSettings,
        server_loaded: bool,
        server_failed: bool,
    ) -> &'static str {
        if cfg!(mobile) {
            return t(if cfg!(target_os = "android") {
                "settings.voice.android.unavailable"
            } else {
                "settings.voice.unavailable"
            });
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

    fn view_dictation_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        config_unavailable: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let toggle = GeneralToggle::PromptVoiceInput;
        let checked = prefs
            .general_toggle(toggle)
            .unwrap_or_else(|| toggle.default_value());
        let pending = prefs.general_toggle_pending(toggle);
        let toggle_failed = prefs.general_toggle_failed(toggle);
        let status = self.dictation_status(checked);
        let title = t(toggle.title_key());
        let info_text = t("settings.behavior.promptVoiceInput.subtitle");
        let info = chrome::info_tip(
            title,
            info_text,
            self.info_open == Some(InfoTip::PromptVoiceInput),
            move |s: &mut S| {
                let sp = access(s);
                sp.info_open = (sp.info_open != Some(InfoTip::PromptVoiceInput))
                    .then_some(InfoTip::PromptVoiceInput);
            },
        )
        .key("speech-info-promptVoiceInput");
        let owner = shared.clone();
        let control =
            chrome::setting_switch(title, checked, config_unavailable, move |_: &mut S| {
                let mut prefs = owner.borrow_mut();
                if let Some(current) = prefs.general_toggle(toggle) {
                    prefs.set_general_toggle(toggle, !current);
                }
            })
            .busy(pending)
            .key("behavior-showPromptVoiceInput");

        let engine_row = {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let api_label = t("settings.speech.device.api");
                let hex_key = self.device.hex_label_key();
                let hex_label = t(hex_key);
                let hex_selectable = hex_key == "settings.speech.device.hex";
                let engine_options = [api_label, hex_label];
                let current_label = match self.device.engine {
                    DeviceEngine::Api => api_label,
                    DeviceEngine::Hex => hex_label,
                };
                let disabled_flags = [false, !hex_selectable];
                let picker_disabled = !self.device.can_change();
                let engine_picker = chrome::build_stacked_picker(
                    chrome::picker(
                        "speech-device-engine",
                        t("settings.speech.device.engine"),
                        &engine_options,
                    )
                    .current(Some(current_label))
                    .disabled(picker_disabled)
                    .disabled_options(&disabled_flags)
                    .open(self.open_picker == Some(Picker::DeviceEngine) && !picker_disabled)
                    .on_toggle(move |s: &mut S| {
                        let sp = access(s);
                        sp.open_picker = (sp.open_picker != Some(Picker::DeviceEngine))
                            .then_some(Picker::DeviceEngine);
                    })
                    .on_close(move |s: &mut S| access(s).open_picker = None)
                    .on_choose(move |s: &mut S, chosen, _| {
                        let sp = access(s);
                        sp.open_picker = None;
                        let Some(wake) = sp.wake.clone() else {
                            return;
                        };
                        if chosen == api_label {
                            sp.device.select(DeviceEngine::Api, &wake);
                        } else if chosen == hex_label {
                            sp.device.select(DeviceEngine::Hex, &wake);
                        }
                    }),
                    layers,
                );
                chrome::picker_row(t("settings.speech.device.engine"), None, engine_picker)
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = layers;
                let engine_value = text(t("settings.speech.device.api"))
                    .text_role(TextRole::Small)
                    .key("speech-device-engine");
                chrome::setting_row(t("settings.speech.device.engine"), engine_value)
            }
        };

        let can_test_input = {
            let mic_ok = platform::speech::microphone_available();
            #[cfg(not(target_arch = "wasm32"))]
            let engine_ok = if self.device.engine == DeviceEngine::Hex {
                self.device.hex_ready
            } else {
                self.loaded_capabilities()
                    .is_some_and(|c| c.available && c.supports_stt && c.stt_configured)
            };
            #[cfg(target_arch = "wasm32")]
            let engine_ok = self
                .loaded_capabilities()
                .is_some_and(|c| c.available && c.supports_stt && c.stt_configured);
            mic_ok && engine_ok
        };
        let (test_input_label, test_input_icon, test_input_disabled, test_input_busy) =
            match &self.test_input {
                TestInputPhase::Idle => (
                    t("settings.speech.testInput.action"),
                    "mic",
                    !can_test_input,
                    false,
                ),
                TestInputPhase::Recording { started: false, .. } => {
                    (t("settings.speech.testInput.requesting"), "mic", true, true)
                }
                TestInputPhase::Recording { started: true, .. } => {
                    (t("settings.speech.testInput.stop"), "stop", false, false)
                }
                TestInputPhase::Transcribing { .. } => (
                    t("settings.speech.testInput.transcribing"),
                    "mic",
                    true,
                    true,
                ),
            };
        let test_input_shared = shared.clone();
        let mut actions = chrome::trailing_action_row()
            .child(
                chrome::text_link_button(
                    t("settings.voice.credentials.title"),
                    false,
                    move |s: &mut S, tx| {
                        let sp = access(s);
                        sp.credentials_open = true;
                        let target = if sp.separate_supported() {
                            "speech-separate-providers"
                        } else {
                            "speech-shared-api-key"
                        };
                        tx.scroll_into_view("speech-credentials");
                        if tx.focus_visible() {
                            tx.focus(target, true);
                        }
                    },
                )
                .key("speech-open-credentials"),
            )
            .child(
                chrome::icon_label_action(
                    test_input_icon,
                    test_input_label,
                    test_input_disabled,
                    move |s: &mut S, _| {
                        let prefs = test_input_shared.borrow();
                        access(s).toggle_test_input(&prefs);
                    },
                )
                .busy(test_input_busy)
                .key("speech-test-input"),
            );
        if toggle_failed {
            let retry_owner = shared.clone();
            actions = actions.child(
                chrome::secondary_action(
                    t("settings.voice.retry"),
                    !prefs.can_retry() || pending,
                    move |_: &mut S| {
                        retry_owner.borrow_mut().retry_general_toggle(toggle);
                    },
                )
                .key("speech-dictation-retry"),
            );
        }

        let mut card = col()
            .role("region")
            .label(t("settings.voice.dictation.title"))
            .full_width()
            .separate(Space::Sm)
            .child(card_header(t("settings.voice.dictation.title"), status))
            .child(chrome::divided_rows([
                chrome::setting_row_with_info(title, Some(info), control),
                engine_row,
            ]));

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(plan) = self
            .device
            .hex_plan()
            .filter(|_| platform::speech::microphone_available())
        {
            let locale = crate::strings::locale();
            let total_size = format_download_size(plan.total_bytes());
            let download_title = catalogue::format(
                locale,
                "settings.speech.device.download",
                &[("size", total_size.as_str())],
            );
            let phase = self.device.prepare_phase;
            let action_label = if phase.is_some() {
                t("settings.speech.device.cancel")
            } else if self.device.resume_prepare {
                t("settings.speech.device.resume")
            } else {
                t("settings.speech.device.activate")
            };
            let action_disabled = phase
                == Some(platform::speech::hex::prepare::HexPreparePhase::Stopping)
                || (phase.is_none() && !self.device.can_change());
            let action_btn = if phase.is_some() {
                chrome::secondary_action(action_label, action_disabled, move |s: &mut S| {
                    access(s).device.cancel_prepare();
                })
            } else {
                chrome::primary_action(action_label, action_disabled, move |s: &mut S| {
                    let sp = access(s);
                    if let Some(wake) = sp.wake.clone() {
                        sp.device.start_prepare(&wake);
                    }
                })
            }
            .key("speech-device-hex-prepare");

            let mut plan_col = col().full_width().separate(Space::Xs);
            plan_col = plan_col.child(chrome::setting_row(&download_title, action_btn));
            for part in &plan.missing {
                let part_size = format_download_size(part.download_bytes);
                let line = format!("{} · {part_size}", t(part.component.label_key()));
                plan_col = plan_col.child(text(line).text_role(TextRole::Small).wrap());
            }
            if let Some(phase) = phase {
                let phase_line = match phase {
                    platform::speech::hex::prepare::HexPreparePhase::Starting => {
                        t("settings.speech.device.starting").to_owned()
                    }
                    platform::speech::hex::prepare::HexPreparePhase::Verifying => {
                        t("settings.speech.device.verifying").to_owned()
                    }
                    platform::speech::hex::prepare::HexPreparePhase::Stopping => {
                        t("settings.speech.device.stopping").to_owned()
                    }
                    platform::speech::hex::prepare::HexPreparePhase::Downloading {
                        downloaded_bytes,
                        total_bytes,
                    } => {
                        let done = format_download_size(downloaded_bytes.min(total_bytes));
                        let total = format_download_size(total_bytes);
                        let progress = catalogue::format(
                            locale,
                            "settings.speech.device.downloading",
                            &[("done", done.as_str()), ("total", total.as_str())],
                        );
                        format!("{} · {progress}", t("settings.speech.device.progress"))
                    }
                };
                plan_col = plan_col.child(
                    text(phase_line)
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap()
                        .key("speech-device-hex-status"),
                );
            }
            card = card.child(plan_col);
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.device.read_failed {
            card = card.child(
                layout::action_row()
                    .child(
                        text(t("settings.speech.device.readFailed"))
                            .text_role(TextRole::Small)
                            .role("alert")
                            .wrap(),
                    )
                    .child(
                        chrome::secondary_action(
                            t("settings.speech.device.retry"),
                            self.device.reading,
                            move |s: &mut S| {
                                let sp = access(s);
                                if let Some(wake) = sp.wake.clone() {
                                    sp.device.refresh(&wake);
                                }
                            },
                        )
                        .key("speech-device-retry"),
                    ),
            );
        } else if let Some(err) = self.device.prepare_error {
            let err_key = match err {
                platform::speech::hex::prepare::HexPrepareError::PlanChanged => {
                    "settings.speech.device.planChanged"
                }
                platform::speech::hex::prepare::HexPrepareError::Busy => {
                    "settings.speech.device.busy"
                }
                platform::speech::hex::prepare::HexPrepareError::Failed => {
                    "settings.speech.device.failed"
                }
            };
            card = card.child(
                text(t(err_key))
                    .text_role(TextRole::Small)
                    .wrap()
                    .role("alert")
                    .key("speech-device-hex-error"),
            );
        }

        if self.device.save_failed {
            card = card.child(
                text(t("settings.speech.device.failed"))
                    .text_role(TextRole::Small)
                    .wrap()
                    .role("alert"),
            );
        }
        if let Some(result) = self.test_input_result.as_deref() {
            card = card.child(
                text(result)
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap()
                    .key("speech-test-input-result"),
            );
        } else if let Some(err_key) = self.test_input_error {
            card = card.child(
                text(t(err_key))
                    .text_role(TextRole::Small)
                    .role("alert")
                    .wrap()
                    .key("speech-test-input-error"),
            );
        }
        if toggle_failed {
            card = card.child(
                text(t("settings.preferenceSaveFailed"))
                    .wrap()
                    .role("alert"),
            );
        }
        chrome::card(card.child(actions))
    }

    #[allow(clippy::too_many_arguments)]
    fn view_playback_card<S: 'static>(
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
        let mode_info = chrome::info_tip(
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

        let voice_field = text_field(
            &self.drafts.tts_voice.edit,
            t("settings.speech.ttsVoice.title"),
            None,
            false,
            fields_disabled,
            "speech-tts-voice",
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
            if cfg!(mobile) {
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
        let test_playback_info = chrome::info_tip(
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
            .child(card_header(
                t("settings.voice.playback.title"),
                self.playback_status(saved, server_loaded, server_failed),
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
            card = card.child(
                text(t(err_key))
                    .text_role(TextRole::Small)
                    .role("alert")
                    .wrap(),
            );
        }
        if prefs.speech.failed {
            card = card.child(text(t("settings.speech.save.error")).wrap().role("alert"));
        } else if server_failed {
            card = card.child(text(t("rune.connect_error")).wrap().role("alert"));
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

    fn view_credentials_body<S: 'static>(
        &self,
        saved: &SpeechSettings,
        separate_supported: bool,
        separate: bool,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut body = col().full_width().separate(Space::Xs);
        if separate_supported {
            let label = t("settings.speech.separateProviders.title");
            body = body.child(chrome::setting_row(
                label,
                chrome::setting_switch(label, separate, disabled, move |s: &mut S| {
                    access(s).drafts.separate_providers = Some(!separate);
                })
                .key("speech-separate-providers"),
            ));
        }

        body = self.append_direction_fields(
            body,
            DirectionSpec {
                key_prefix: "speech-shared",
                section_title: None,
                api_key_label: t("settings.speech.apiKey.title"),
                stored_note: t("settings.speech.apiKey.storedNote"),
                clear_action: t("settings.speech.apiKey.clearAction"),
                clear_pending: t("settings.speech.apiKey.clearPending"),
                base_url_label: t("settings.speech.baseUrl.title"),
                base_url_info: t("settings.speech.baseUrl.subtitle"),
                base_url_placeholder: t("settings.speech.baseUrl.placeholder"),
                model_label: t("settings.speech.sttModel.title"),
                key_tip: InfoTip::SharedApiKey,
                url_tip: InfoTip::SharedBaseUrl,
                has_api_key: saved.has_api_key,
                clear_key: self.drafts.shared_key.clear_key,
                api_key_edit: &self.drafts.shared_key.edit,
                base_url_edit: &self.drafts.shared_base_url.edit,
                model_edit: &self.drafts.stt_model.edit,
            },
            disabled,
            move |s| &mut access(s).drafts.shared_key.edit,
            move |s| access(s).drafts.on_key_change(Direction::Shared),
            move |s| access(s).drafts.shared_key.clear_key = true,
            move |s| &mut access(s).drafts.shared_base_url.edit,
            move |s| access(s).drafts.on_text_change(TextField::SharedBaseUrl),
            move |s| &mut access(s).drafts.stt_model.edit,
            move |s| access(s).drafts.on_text_change(TextField::SttModel),
            access,
        );

        let shared_tts_model = text_field(
            &self.drafts.tts_model.edit,
            t("settings.speech.ttsModel.title"),
            None,
            false,
            disabled,
            "speech-shared-tts-model",
            move |s| &mut access(s).drafts.tts_model.edit,
            move |s| access(s).drafts.on_text_change(TextField::TtsModel),
        );
        body = body.child(chrome::field_row(
            t("settings.speech.ttsModel.title"),
            None,
            shared_tts_model,
        ));

        if separate {
            body = self.append_direction_fields(
                body,
                DirectionSpec {
                    key_prefix: "speech-stt",
                    section_title: Some(t("settings.speech.stt.section.title")),
                    api_key_label: t("settings.speech.stt.apiKey.title"),
                    stored_note: t("settings.speech.stt.apiKey.storedNote"),
                    clear_action: t("settings.speech.stt.apiKey.clearAction"),
                    clear_pending: t("settings.speech.stt.apiKey.clearPending"),
                    base_url_label: t("settings.speech.stt.baseUrl.title"),
                    base_url_info: t("settings.speech.stt.baseUrl.subtitle"),
                    base_url_placeholder: t("settings.speech.stt.baseUrl.placeholder"),
                    model_label: t("settings.speech.stt.model.title"),
                    key_tip: InfoTip::SttApiKey,
                    url_tip: InfoTip::SttBaseUrl,
                    has_api_key: saved.stt.has_api_key,
                    clear_key: self.drafts.stt_key.clear_key,
                    api_key_edit: &self.drafts.stt_key.edit,
                    base_url_edit: &self.drafts.stt_base_url.edit,
                    model_edit: &self.drafts.stt_model_dir.edit,
                },
                disabled,
                move |s| &mut access(s).drafts.stt_key.edit,
                move |s| access(s).drafts.on_key_change(Direction::Stt),
                move |s| access(s).drafts.stt_key.clear_key = true,
                move |s| &mut access(s).drafts.stt_base_url.edit,
                move |s| access(s).drafts.on_text_change(TextField::SttBaseUrl),
                move |s| &mut access(s).drafts.stt_model_dir.edit,
                move |s| access(s).drafts.on_text_change(TextField::SttModelDir),
                access,
            );

            body = self.append_direction_fields(
                body,
                DirectionSpec {
                    key_prefix: "speech-tts",
                    section_title: Some(t("settings.speech.tts.section.title")),
                    api_key_label: t("settings.speech.tts.apiKey.title"),
                    stored_note: t("settings.speech.tts.apiKey.storedNote"),
                    clear_action: t("settings.speech.tts.apiKey.clearAction"),
                    clear_pending: t("settings.speech.tts.apiKey.clearPending"),
                    base_url_label: t("settings.speech.tts.baseUrl.title"),
                    base_url_info: t("settings.speech.tts.baseUrl.subtitle"),
                    base_url_placeholder: t("settings.speech.tts.baseUrl.placeholder"),
                    model_label: t("settings.speech.tts.model.title"),
                    key_tip: InfoTip::TtsApiKey,
                    url_tip: InfoTip::TtsBaseUrl,
                    has_api_key: saved.tts.has_api_key,
                    clear_key: self.drafts.tts_key.clear_key,
                    api_key_edit: &self.drafts.tts_key.edit,
                    base_url_edit: &self.drafts.tts_base_url.edit,
                    model_edit: &self.drafts.tts_model_dir.edit,
                },
                disabled,
                move |s| &mut access(s).drafts.tts_key.edit,
                move |s| access(s).drafts.on_key_change(Direction::Tts),
                move |s| access(s).drafts.tts_key.clear_key = true,
                move |s| &mut access(s).drafts.tts_base_url.edit,
                move |s| access(s).drafts.on_text_change(TextField::TtsBaseUrl),
                move |s| &mut access(s).drafts.tts_model_dir.edit,
                move |s| access(s).drafts.on_text_change(TextField::TtsModelDir),
                access,
            );
        }

        body
    }

    #[allow(clippy::too_many_arguments)]
    fn append_direction_fields<S: 'static>(
        &self,
        mut body: El,
        spec: DirectionSpec<'_>,
        disabled: bool,
        edit_key: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_key: impl Fn(&mut S) + 'static,
        clear_key_action: impl Fn(&mut S) + 'static,
        edit_url: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_url: impl Fn(&mut S) + 'static,
        edit_model: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_model: impl Fn(&mut S) + 'static,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        if let Some(title) = spec.section_title {
            body = body.child(text(title).text_role(TextRole::Title).role("heading"));
        }
        let key_typed = !js_trim(&spec.api_key_edit.text).is_empty();
        let show_saved = spec.has_api_key && !spec.clear_key;
        let key_info = show_saved.then(|| {
            let tip = spec.key_tip;
            chrome::info_tip(
                spec.api_key_label,
                spec.stored_note,
                self.info_open == Some(tip),
                move |s: &mut S| {
                    let sp = access(s);
                    sp.info_open = (sp.info_open != Some(tip)).then_some(tip);
                },
            )
            .key(format!("{}-key-info", spec.key_prefix))
        });
        let key_placeholder = show_saved.then(|| t("settings.voice.conversation.keySaved"));
        let key_field = text_field(
            spec.api_key_edit,
            spec.api_key_label,
            key_placeholder,
            true,
            disabled,
            &format!("{}-api-key", spec.key_prefix),
            edit_key,
            change_key,
        );
        body = body.child(chrome::field_row(spec.api_key_label, key_info, key_field));

        if spec.has_api_key && !key_typed {
            if spec.clear_key {
                body = body.child(text(spec.clear_pending).wrap().role("status"));
            } else {
                body = body.child(
                    layout::action_row().child(
                        layout::button(spec.clear_action, disabled, clear_key_action)
                            .key(format!("{}-clear-key", spec.key_prefix)),
                    ),
                );
            }
        }

        let url_tip = spec.url_tip;
        let url_info = chrome::info_tip(
            spec.base_url_label,
            spec.base_url_info,
            self.info_open == Some(url_tip),
            move |s: &mut S| {
                let sp = access(s);
                sp.info_open = (sp.info_open != Some(url_tip)).then_some(url_tip);
            },
        )
        .key(format!("{}-url-info", spec.key_prefix));
        let url_field = text_field(
            spec.base_url_edit,
            spec.base_url_label,
            Some(spec.base_url_placeholder),
            false,
            disabled,
            &format!("{}-base-url", spec.key_prefix),
            edit_url,
            change_url,
        );
        body = body.child(chrome::field_row(
            spec.base_url_label,
            Some(url_info),
            url_field,
        ));

        let model_field = text_field(
            spec.model_edit,
            spec.model_label,
            None,
            false,
            disabled,
            &format!("{}-model", spec.key_prefix),
            edit_model,
            change_model,
        );
        body.child(chrome::field_row(spec.model_label, None, model_field))
    }
}

struct DirectionSpec<'a> {
    key_prefix: &'static str,
    section_title: Option<&'static str>,
    api_key_label: &'static str,
    stored_note: &'static str,
    clear_action: &'static str,
    clear_pending: &'static str,
    base_url_label: &'static str,
    base_url_info: &'static str,
    base_url_placeholder: &'static str,
    model_label: &'static str,
    key_tip: InfoTip,
    url_tip: InfoTip,
    has_api_key: bool,
    clear_key: bool,
    api_key_edit: &'a TextEdit,
    base_url_edit: &'a TextEdit,
    model_edit: &'a TextEdit,
}

#[cfg(not(target_arch = "wasm32"))]
fn format_download_size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!(
            "{:.2} MB",
            (bytes as f64 / 1_000_000.0 * 100.0).ceil() / 100.0
        )
    } else if bytes >= 1_000 {
        format!("{:.2} KB", (bytes as f64 / 1_000.0 * 100.0).ceil() / 100.0)
    } else {
        format!("{bytes} B")
    }
}

fn streaming_format_warning(android: bool) -> String {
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

fn card_header(title: &'static str, status: &'static str) -> El {
    chrome::card_header(title, Some(status))
}

#[allow(clippy::too_many_arguments)]
fn text_field<S: 'static>(
    edit: &TextEdit,
    label: &str,
    placeholder: Option<&str>,
    secret: bool,
    disabled: bool,
    key: &str,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_change: impl Fn(&mut S) + 'static,
) -> El {
    let input = match placeholder {
        Some(hint) => layout::hinted_field(edit, hint),
        None => layout::field(edit),
    }
    .label(label)
    .disabled(disabled)
    .on_edit(on_edit)
    .on_change(move |s, _| on_change(s));
    let input = if secret {
        input.secure().revealed(false)
    } else {
        input
    };
    input.build(&field_kit(layout::dark())).key(key)
}

#[cfg(test)]
#[test]
fn dictation_card_renders_device_engine_and_honest_microphone_status() {
    struct Harness {
        dark: bool,
        shared: Rc<RefCell<Preferences>>,
        speech: Speech,
    }
    for dark in [false, true] {
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let shared = Rc::new(RefCell::new(prefs));
        let mut speech = Speech::default();
        speech.cap_state = CapState::Loaded;
        speech.cached_caps = Some(codenomad_client::settings::speech::SpeechCapabilities {
            available: true,
            configured: true,
            provider: "openai-compatible".into(),
            supports_stt: true,
            supports_tts: true,
            supports_streaming_tts: false,
            base_url: None,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: vec![],
            supports_separate_providers: false,
            separate_providers: false,
            stt_configured: true,
            tts_configured: true,
            stt_base_url: None,
            tts_base_url: None,
            voice_conversation: Some(
                codenomad_client::settings::speech::VoiceConversationCapabilities {
                    gemini_live:
                        codenomad_client::settings::speech::VoiceConversationProviderCapabilities {
                            configured: true,
                        },
                    openai_realtime:
                        codenomad_client::settings::speech::VoiceConversationProviderCapabilities {
                            configured: false,
                        },
                },
            ),
            desktop_voice_conversation_engine: true,
            desktop_live_voice_consent_gemini: None,
            desktop_live_voice_consent_openai: None,
        });
        speech.device.loaded = true;
        {
            let _mic = platform::speech::capture::mock_capture(false, None);
            assert_eq!(
                crate::strings::with_locale("en", || speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.unavailable")),
                "dictation status must report Unavailable when microphone is unavailable"
            );
        }
        {
            let _mic = platform::speech::capture::mock_capture(true, None);
            assert_eq!(
                crate::strings::with_locale("en", || speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.ready")),
                "dictation status must report Ready when microphone and API STT are configured"
            );
            let mut hex_speech = Speech::default();
            hex_speech.device.fixture_hex_ready();
            assert_eq!(
                crate::strings::with_locale("en", || hex_speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.ready")),
                "Hex dictation status must report Ready when microphone and Hex are ready"
            );
        }
        let _mic_absent = platform::speech::capture::mock_capture(false, None);
        let mut hex_missing = Speech::default();
        hex_missing.device.fixture_hex_ready();
        hex_missing.device.hex_ready = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            hex_missing.device.hex_state =
                Some(platform::speech::hex::prepare::HexCapabilitiesState::Unavailable);
        }
        assert_eq!(
            crate::strings::with_locale("en", || hex_missing.dictation_status(true)),
            crate::strings::with_locale("en", || t("settings.speech.device.hexUnavailable")),
            "Hex without ready receipt must report Hex unavailable"
        );
        let mut unconfigured = Speech::default();
        unconfigured.device.loaded = true;
        unconfigured.cap_state = CapState::Loaded;
        unconfigured.cached_caps = speech.cached_caps.as_ref().map(|caps| {
            let mut next = caps.clone();
            next.stt_configured = false;
            next
        });
        assert_eq!(
            crate::strings::with_locale("en", || unconfigured.dictation_status(true)),
            crate::strings::with_locale("en", || t("settings.voice.notConfigured"))
        );
        let mut rt = rune::Runtime::new(
            Harness {
                dark,
                shared,
                speech,
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                    crate::strings::with_locale("en", || {
                        let mut layers = Vec::new();
                        let body =
                            s.speech
                                .view(&s.shared, true, &mut layers, |h: &mut Harness| {
                                    &mut h.speech
                                });
                        layout::with_overlays(body, layers)
                    })
                })
            },
            (760.0, 640.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.02);
        assert!(
            rt.find("speech-device-engine-trigger").is_some()
                || rt.find("speech-device-engine").is_some(),
            "dark={dark}"
        );
        assert!(rt.find("speech-test-input").is_some(), "dark={dark}");
        assert!(rt.find("speech-test-playback").is_some(), "dark={dark}");
        assert!(rt.find("voice-conversation").is_some(), "dark={dark}");
        assert!(
            rt.find("speech-microphone-status").is_none(),
            "must not render extra inline microphone warning banner (dark={dark})"
        );
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("Dictation engine on this device"),
            "dark={dark}"
        );
        assert!(tree.contains("API provider"), "dark={dark}");
        assert!(tree.contains("Test API input"), "dark={dark}");
        assert!(tree.contains("Test playback"), "dark={dark}");
        assert!(tree.contains("Conversation"), "dark={dark}");
        assert!(
            !tree.contains("The microphone is unavailable in this window."),
            "dark={dark}"
        );
        assert!(!tree.contains("\"Ready\""), "dark={dark}");
        assert!(tree.contains("\"Unavailable\""), "dark={dark}");
        assert!(
            !tree.contains("Hex unavailable on this device"),
            "dark={dark}"
        );
    }
}

#[cfg(test)]
#[test]
fn streaming_format_warning_identifies_streaming_without_browser_wording_on_android() {
    for locale in ["en", "fr"] {
        crate::strings::with_locale(locale, || {
            let android = streaming_format_warning(true);
            assert!(android.contains(t("settings.speech.playbackMode.streaming")));
            assert!(android.contains(t("voice.command.unsupportedFormat")));
            assert_eq!(
                streaming_format_warning(false),
                t("settings.speech.compatibility.browserStreamingUnavailable")
            );
        });
    }
}
