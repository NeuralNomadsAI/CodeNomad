//! Dictation card of Preferences → Voice.
use super::super::device::DeviceEngine;
use super::super::{CapState, Card, InfoTip, Picker, Speech, TestInputPhase};
use super::provider_choices;
use crate::{
    platform,
    settings::preferences::{Preferences, behavior::GeneralToggle},
    strings::t,
};
use codenomad_client::settings::speech::SoundProvider;
use rune::{El, col, text};
#[cfg(not(target_arch = "wasm32"))]
use rune_theme_codenomad::{Space, catalogue};
use rune_theme_codenomad::{
    TextRole,
    feedback::{inline_error, retry_row},
    info_trigger,
    layout::Layout,
    settings as chrome,
};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

impl Speech {
    /// The engine the next dictation uses: while none is chosen, the system's stands in for a
    /// service the server does not have.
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

    /// Why the chosen engine cannot dictate. Hex's list entry and download row say what it needs.
    pub(super) fn dictation_problem(&self, server_connected: bool) -> Option<&'static str> {
        let microphone = || {
            (!platform::speech::microphone_available()).then_some("voice.microphone.unavailable")
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.device.must_choose() {
                return Some("settings.speech.device.choose");
            }
            // A failed read has its own row, and nothing is known before the read ends.
            if self.device.read_failed || !self.device.loaded {
                return None;
            }
        }
        match self.shown_engine() {
            DeviceEngine::System => {
                if !platform::speech::secure_context() {
                    return Some("voice.command.secureContext");
                }
                return platform::speech::system_dictation()
                    .is_none()
                    .then_some("settings.voice.unavailable");
            }
            DeviceEngine::Hex => return microphone(),
            DeviceEngine::Api => {}
        }
        // The page's retry row or server status card covers an unreachable server.
        if !server_connected || self.cap_failed() {
            return None;
        }
        match self.cap_state() {
            CapState::Idle | CapState::Loading => None,
            CapState::Unsupported => Some("settings.voice.unavailable"),
            CapState::Loaded => match self.loaded_capabilities()? {
                caps if !caps.available || !caps.supports_stt => Some("settings.voice.unavailable"),
                caps if !caps.stt_configured => Some("settings.voice.notConfigured"),
                _ => microphone(),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view_dictation_card<S: 'static>(
        &self,
        shared: Option<&Rc<RefCell<Preferences>>>,
        device: &Rc<RefCell<Preferences>>,
        prefs: Option<&Preferences>,
        active: bool,
        add: Option<El>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        // The composer's microphone button is this device's choice.
        let own = device.borrow();
        let config_unavailable = !active || !own.locale_ready() || !own.can_retry();
        let toggle = GeneralToggle::PromptVoiceInput;
        let checked = own
            .general_toggle(toggle)
            .unwrap_or_else(|| toggle.default_value());
        let pending = own.general_toggle_pending(toggle);
        let toggle_failed = own.general_toggle_failed(toggle);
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
        let owner = device.clone();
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

        let engine_picker = self.engine_picker(shared, prefs, active, layers, access);
        let through_server = self.shown_engine() == DeviceEngine::Api;
        // The test records for the server's transcription only; a running one keeps its Stop.
        let testing = !matches!(self.test_input, TestInputPhase::Idle);
        let test = (shared.is_some() && (through_server || testing)).then(|| {
            let (label, icon, disabled, busy) = match &self.test_input {
                TestInputPhase::Idle => (
                    t("settings.speech.testInput.action"),
                    "mic",
                    !prefs.is_some_and(|p| self.can_test_input(p)),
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
            let owner = shared.cloned();
            chrome::tool_icon_button(icon, label, disabled, move |s: &mut S, _| {
                if let Some(owner) = &owner {
                    let prefs = owner.borrow();
                    access(s).toggle_test_input(&prefs);
                }
            })
            .busy(busy)
            .key("speech-test-input")
        });

        let mut notes = Vec::new();
        notes.extend(
            self.dictation_problem(prefs.is_some())
                .map(|key| inline_error(t(key))),
        );
        #[cfg(not(target_arch = "wasm32"))]
        if self.device.read_failed && !self.device.must_choose() {
            notes.push(retry_row(
                t("settings.speech.device.readFailed"),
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
            ));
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
            notes.push(inline_error(t(err_key)).key("speech-device-hex-error"));
        }
        if prefs.is_some_and(|p| self.save_failed(p, Card::Dictation)) {
            notes.push(inline_error(t("settings.speech.save.error")));
        }
        if self.device.save_failed {
            notes.push(inline_error(t("settings.speech.device.failed")));
        }
        if let Some(result) = self.test_input_result.as_deref() {
            notes.push(
                text(result)
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap()
                    .key("speech-test-input-result"),
            );
        } else if let Some(err_key) = self.test_input_error {
            notes.push(inline_error(t(err_key)).key("speech-test-input-error"));
        }
        let toggle_retry = toggle_failed.then(|| {
            let owner = device.clone();
            retry_row(
                t("settings.preferenceSaveFailed"),
                chrome::secondary_action(
                    t("settings.voice.retry"),
                    !own.can_retry() || pending,
                    move |_: &mut S| {
                        owner.borrow_mut().retry_general_toggle(toggle);
                    },
                )
                .key("speech-dictation-retry"),
            )
        });

        let engine_row = chrome::aligned_picker_row(
            t("settings.voice.dictation.title"),
            engine_picker,
            [add, test].into_iter().flatten(),
        );
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut rows = vec![
            chrome::row_with_notes(engine_row, notes),
            chrome::row_with_notes(
                chrome::setting_row_with_info(title, Some(info), control),
                toggle_retry,
            ),
        ];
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
            rows.push(plan_col);
        }

        let card = col()
            .role("region")
            .label(t("settings.voice.dictation.title"))
            .full_width()
            .child(chrome::divided_rows(rows));
        chrome::card(card)
    }

    /// One choice for this device: a provider that transcribes, Hex on computers, or the
    /// system's or browser's engine where there is one.
    fn engine_picker<S: 'static>(
        &self,
        shared: Option<&Rc<RefCell<Preferences>>>,
        prefs: Option<&Preferences>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        #[derive(Clone, PartialEq)]
        enum Choice {
            Provider(String),
            /// A server without a provider list.
            Api,
            Device(DeviceEngine),
        }
        let caps = prefs.and_then(|_| self.loaded_capabilities());
        let chosen = caps.and_then(|caps| caps.stt_provider.clone());
        let system_label = t(if cfg!(windows) {
            "settings.speech.device.windowsDictation"
        } else {
            "settings.speech.device.system"
        });
        let mut options: Vec<(Choice, String, bool)> = match caps {
            Some(caps) if !caps.sound_providers.is_empty() => {
                let reserved = [system_label, t("settings.speech.device.hex")];
                provider_choices(
                    caps,
                    SoundProvider::transcribes,
                    chosen.as_deref(),
                    &reserved,
                )
                .into_iter()
                .map(|(id, label, unavailable)| (Choice::Provider(id), label, unavailable))
                .collect()
            }
            _ => vec![(
                Choice::Api,
                t("settings.speech.device.api").to_owned(),
                prefs.is_none(),
            )],
        };
        let api = match &chosen {
            Some(id) if caps.is_some_and(|c| !c.sound_providers.is_empty()) => {
                Choice::Provider(id.clone())
            }
            None if caps.is_some_and(|c| !c.sound_providers.is_empty()) => {
                Choice::Provider(String::new())
            }
            _ => Choice::Api,
        };
        let shown = self.shown_engine();
        let system = platform::speech::system_dictation();
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(mobile) {
            let key = self.device.hex_label_key();
            let disabled = key != "settings.speech.device.hex";
            let choice = Choice::Device(DeviceEngine::Hex);
            options.push((choice, t(key).to_owned(), disabled));
        }
        if system.is_some() || shown == DeviceEngine::System {
            let choice = Choice::Device(DeviceEngine::System);
            options.push((choice, system_label.to_owned(), system.is_none()));
        }
        let current = match shown {
            DeviceEngine::Api => api,
            engine => Choice::Device(engine),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let device_ready = self.device.can_change();
        #[cfg(target_arch = "wasm32")]
        let device_ready = true;

        // Only what works is offered, and the current choice.
        options.retain(|option| !option.2 || option.0 == current);
        let labels: Vec<&str> = options.iter().map(|option| option.1.as_str()).collect();
        let flags: Vec<bool> = options.iter().map(|option| option.2).collect();
        let current_index = options.iter().position(|option| option.0 == current);
        #[cfg(not(target_arch = "wasm32"))]
        let current_index = current_index.filter(|_| !self.device.must_choose());
        let saving = prefs.is_some_and(|p| p.speech.saving());
        let disabled = !active || !device_ready || saving || options.is_empty();
        let open = self.open_picker == Some(Picker::DeviceEngine) && !disabled;
        let owner = shared.cloned();
        let choices = options.clone();
        chrome::build_stacked_picker(
            chrome::wide_picker(
                "speech-device-engine",
                t("settings.speech.device.engine"),
                &labels,
            )
            .selected_index(current_index)
            .disabled(disabled)
            .disabled_options(&flags)
            .open(open)
            .on_toggle(move |s: &mut S| {
                access(s).open_picker = (!open).then_some(Picker::DeviceEngine);
            })
            .on_close(move |s: &mut S| access(s).open_picker = None)
            .on_choose_index(move |s: &mut S, index, _, _| {
                let sp = access(s);
                sp.open_picker = None;
                let Some((choice, ..)) = choices.get(index) else {
                    return;
                };
                sp.device_follows_save = None;
                // The device moves to another provider only once the server has saved it.
                if let Choice::Provider(id) = choice
                    && chosen.as_deref() != Some(id)
                {
                    if let Some(owner) = &owner {
                        let patch = json!({"speech": {"sttProvider": id}});
                        let started = sp.save(&mut owner.borrow_mut(), Card::Dictation, patch);
                        sp.device_follows_save = started.then_some(Card::Dictation);
                    }
                    return;
                }
                if let Some(wake) = sp.wake.clone() {
                    let engine = match choice {
                        Choice::Device(engine) => *engine,
                        _ => DeviceEngine::Api,
                    };
                    sp.select_device_engine(engine, &wake);
                }
            }),
            layers,
        )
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
