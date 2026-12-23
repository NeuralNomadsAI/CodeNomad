//! Dictation card rendering and status helpers for Preferences → Voice.
use super::super::{CapState, InfoTip, Speech, TestInputPhase};
#[cfg(not(target_arch = "wasm32"))]
use super::super::{Picker, device::DeviceEngine};
use crate::{
    platform,
    settings::preferences::{Preferences, behavior::GeneralToggle},
    strings::t,
};
use rune::{El, col, text};
use rune_theme_codenomad::{Space, TextRole, info_trigger, layout::Layout, settings as chrome};
#[cfg(not(target_arch = "wasm32"))]
use rune_theme_codenomad::{catalogue, layout};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    /// The engine the next dictation uses: while none is chosen, the system's stands in for a
    /// service the server does not have.
    #[cfg(not(target_arch = "wasm32"))]
    fn shown_engine(&self) -> DeviceEngine {
        let unconfigured = match self.cap_state() {
            CapState::Unsupported => true,
            CapState::Loaded => self
                .loaded_capabilities()
                .is_some_and(|c| !(c.available && c.supports_stt && c.stt_configured)),
            CapState::Idle | CapState::Loading => false,
        };
        if self.device.unchosen
            && !self.device.hex_ready
            && !self.cap_failed()
            && unconfigured
            && platform::speech::system_dictation().is_some()
        {
            DeviceEngine::System
        } else {
            self.device.engine
        }
    }

    pub(super) fn dictation_status(&self, prompt_voice_enabled: bool) -> &'static str {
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
            if self.shown_engine() == DeviceEngine::System {
                return if platform::speech::system_dictation().is_some() {
                    t("settings.voice.ready")
                } else {
                    t("settings.voice.unavailable")
                };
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

    pub(super) fn view_dictation_card<S: 'static>(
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
        let info = info_trigger::tip(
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
        let control = rune_theme_codenomad::selection_controls::Switch::new(title, checked)
            .disabled(config_unavailable)
            .on_toggle(move |_: &mut S| {
                let mut prefs = owner.borrow_mut();
                if let Some(current) = prefs.general_toggle(toggle) {
                    prefs.set_general_toggle(toggle, !current);
                }
            })
            .build()
            .busy(pending)
            .key("behavior-showPromptVoiceInput");

        // Hex runs on computers only; the system's engine shows where the device has one.
        let api_row = || {
            let engine_value = text(t("settings.speech.device.api"))
                .text_role(TextRole::Small)
                .key("speech-device-engine");
            chrome::setting_row(t("settings.speech.device.engine"), engine_value)
        };
        let engine_row = {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let shown = self.shown_engine();
                let system = platform::speech::system_dictation();
                let offers_system = system.is_some() || shown == DeviceEngine::System;
                if cfg!(mobile) && !offers_system {
                    api_row()
                } else {
                    let mut options =
                        vec![(DeviceEngine::Api, t("settings.speech.device.api"), false)];
                    if !cfg!(mobile) {
                        let hex_key = self.device.hex_label_key();
                        let disabled = hex_key != "settings.speech.device.hex";
                        options.push((DeviceEngine::Hex, t(hex_key), disabled));
                    }
                    if offers_system {
                        let label = t("settings.speech.device.system");
                        options.push((DeviceEngine::System, label, system.is_none()));
                    }
                    let engine_options: Vec<&str> = options.iter().map(|option| option.1).collect();
                    let disabled_flags: Vec<bool> = options.iter().map(|option| option.2).collect();
                    let current_label = options
                        .iter()
                        .find(|option| option.0 == shown)
                        .map(|option| option.1);
                    let picker_disabled = !self.device.can_change();
                    let engine_picker = chrome::build_stacked_picker(
                        chrome::picker(
                            "speech-device-engine",
                            t("settings.speech.device.engine"),
                            &engine_options,
                        )
                        .current(current_label)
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
                            if let Some(option) = options.iter().find(|option| option.1 == chosen) {
                                sp.select_device_engine(option.0, &wake);
                            }
                        }),
                        layers,
                    );
                    chrome::picker_row(t("settings.speech.device.engine"), None, engine_picker)
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = layers;
                api_row()
            }
        };

        let (test_input_label, test_input_icon, test_input_disabled, test_input_busy) =
            match &self.test_input {
                TestInputPhase::Idle => (
                    t("settings.speech.testInput.action"),
                    "mic",
                    !self.can_test_input(prefs),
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
            .child(chrome::card_header(
                t("settings.voice.dictation.title"),
                Some(status),
            ))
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
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "settings.speech.device.readFailed",
                    )))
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
                rune_theme_codenomad::feedback::inline_error(t(err_key))
                    .key("speech-device-hex-error"),
            );
        }

        if self.device.save_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.speech.device.failed",
            )));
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
                rune_theme_codenomad::feedback::inline_error(t(err_key))
                    .key("speech-test-input-error"),
            );
        }
        if toggle_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.preferenceSaveFailed",
            )));
        }
        chrome::card(card.child(actions))
    }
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
