//! Preferences → Voice: prompt voice input toggle, playback settings, and API credentials.
mod capabilities;
mod conversation;
mod device;
mod drafts;
mod probes;
mod shared;
#[cfg(test)]
mod tests;
mod view;

pub(super) use capabilities::CapState;
pub(crate) use conversation::{
    engine_change_epoch, has_local_live_voice_consent, read_local_conversation_engine,
    remember_local_live_voice_consent,
};
pub(super) use drafts::{Direction, TextField};
pub(super) use probes::{TestInputPhase, TestPlaybackPhase};
pub(super) use shared::{ServerContext, ServerEffects, Shared};

use super::preferences::{Owner, Preferences};
use capabilities::{CapFlight, CapKey};
use codenomad_client::settings::speech::{
    SpeechCapabilities, SpeechSettings, build_speech_patch, normalize_speech_settings,
    normalize_voice_conversation_config,
};
use drafts::{Drafts, SubmittedDraft};
use rune::Waker;
use serde_json::Value;

pub(crate) fn capabilities_change_epoch(s: &crate::State) -> u64 {
    s.settings.shared.borrow().voice_capabilities_change_epoch()
}

#[cfg(test)]
pub(crate) fn bump_capabilities_change_epoch(s: &crate::State) {
    s.settings
        .shared
        .borrow_mut()
        .bump_voice_capabilities_change_epoch();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Picker {
    // Constructed on desktop native builds; matched cross-platform.
    #[allow(dead_code)]
    DeviceEngine,
    PlaybackMode,
    TtsFormat,
    ConversationEngine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InfoTip {
    PromptVoiceInput,
    PlaybackMode,
    TestPlayback,
    SharedApiKey,
    SharedBaseUrl,
    SttApiKey,
    SttBaseUrl,
    TtsApiKey,
    TtsBaseUrl,
}

#[derive(Default)]
pub(super) struct Speech {
    owner: Option<String>,
    binding_epoch: Option<u64>,
    cap_state: CapState,
    cached_caps: Option<SpeechCapabilities>,
    cap_error: bool,
    cap_flight: Option<CapFlight>,
    cap_seen_key: Option<CapKey>,
    cap_drop_gen: Option<u64>,
    cap_reload_epoch: u64,
    seen_saved_generation: u64,
    submitted: Option<SubmittedDraft>,
    pub(super) credentials_open: bool,
    pub(super) open_picker: Option<Picker>,
    pub(super) info_open: Option<InfoTip>,
    pub(super) drafts: Drafts,
    pub(super) device: device::DeviceSpeech,
    pub(super) conversation: conversation::VoiceConversation,
    pub(super) test_input: TestInputPhase,
    pub(super) test_input_result: Option<String>,
    pub(super) test_input_error: Option<&'static str>,
    pub(super) test_playback: TestPlaybackPhase,
    pub(super) test_playback_error: Option<&'static str>,
    wake: Option<Waker>,
}

impl Speech {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.conversation.has_unresolved_write()
    }

    pub fn close(&mut self) {
        self.open_picker = None;
        self.info_open = None;
        self.cancel_cap_flight();
        self.cap_seen_key = None;
        self.device.close();
        self.stop_test_input();
        self.stop_test_playback();
    }

    fn clear_auth_credentials(&mut self) {
        self.submitted = None;
        self.drafts.clear_secrets();
        self.conversation.clear_secrets();
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn suspend_for_auth(&mut self) {
        self.close();
        self.owner = None;
        self.clear_auth_credentials();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn stop_test_for_engine_change(&mut self, engine: device::DeviceEngine) -> bool {
        if !self.device.can_select(engine) {
            return false;
        }
        self.stop_test_input();
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn select_device_engine(&mut self, engine: device::DeviceEngine, wake: &Waker) {
        if self.stop_test_for_engine_change(engine) {
            self.device.select(engine, wake);
        }
    }

    pub fn cancel_overlays(&mut self) -> bool {
        if self.open_picker.take().is_some() {
            return true;
        }
        self.info_open.take().is_some()
    }

    #[cfg(test)]
    pub(super) fn cancel_drafts(&mut self, prefs: &mut Preferences) {
        prefs.speech.clear_error();
        self.submitted = None;
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let voice = self.capabilities_voice().map(str::to_owned);
        self.drafts.reset(&saved, voice.as_deref());
    }

    pub(super) fn pending_patch(&self, saved: &SpeechSettings) -> Option<Value> {
        build_speech_patch(
            saved,
            &self.drafts.to_speech_draft(),
            self.separate_supported(),
            self.capabilities_voice(),
        )
    }

    pub(super) fn save(&mut self, prefs: &mut Preferences) {
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let Some(patch) = self.pending_patch(&saved) else {
            return;
        };
        let Some(wake) = self
            .wake
            .clone()
            .or_else(|| prefs.window_wake.clone())
            .or_else(|| prefs.main_wake.clone())
        else {
            return;
        };
        let submitted = self.drafts.capture_submitted(&patch);
        if prefs.start_speech_save(patch, &wake) {
            self.submitted = Some(submitted);
        }
    }

    pub fn poll(&mut self, prefs: &mut Preferences, wake: &Waker, active: bool) -> bool {
        self.wake = Some(wake.clone());
        prefs.show_speech(active);
        let prev_engine = self.device.engine;
        let mut changed = self.device.poll(wake, active);
        if self.device.engine != prev_engine && !matches!(self.test_input, TestInputPhase::Idle) {
            self.stop_test_input();
            changed = true;
        }
        let owner = prefs
            .backend
            .as_ref()
            .filter(|_| prefs.can_retry())
            .map(|b| b.client_id.as_str());
        let epoch = prefs.binding_epoch();
        if owner != self.owner.as_deref() {
            match owner {
                None => {
                    // Auth expired or temporarily offline: clear secrets, submitted key copies,
                    // and implicit URL pins, and cancel in-flight reads/tests, while keeping
                    // explicitly edited non-secret drafts for same-server sign-in recovery.
                    self.owner = None;
                    self.cancel_cap_flight();
                    self.cap_seen_key = None;
                    self.stop_test_input();
                    self.stop_test_playback();
                    self.clear_auth_credentials();
                    changed = true;
                }
                Some(new_owner) if self.binding_epoch == Some(epoch) => {
                    // Same verified server re-authenticated: keep explicitly edited non-secret
                    // drafts while ensuring stale credential state is cleared.
                    self.owner = Some(new_owner.to_owned());
                    self.cancel_cap_flight();
                    self.cap_seen_key = None;
                    self.clear_auth_credentials();
                    changed = true;
                }
                Some(new_owner) => {
                    let open = self.credentials_open;
                    let device = self.device.clone();
                    *self = Self {
                        owner: Some(new_owner.to_owned()),
                        binding_epoch: Some(epoch),
                        credentials_open: open,
                        seen_saved_generation: prefs.speech.saved_generation(),
                        device,
                        wake: Some(wake.clone()),
                        ..Self::default()
                    };
                    changed = true;
                }
            }
        }

        if active {
            changed |= self.poll_tests(prefs, wake);
        } else if !matches!(self.test_input, TestInputPhase::Idle)
            || !matches!(self.test_playback, TestPlaybackPhase::Idle)
        {
            self.stop_test_input();
            self.stop_test_playback();
            changed = true;
        }
        let writes_changed = prefs.poll_speech_writes();
        changed |= writes_changed;

        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let vc_saved = normalize_voice_conversation_config(prefs.saved(Owner::Server));
        let saved_gen = prefs.speech.saved_generation();
        if saved_gen != self.seen_saved_generation {
            self.seen_saved_generation = saved_gen;
            if let Some(submitted) = self.submitted.take() {
                self.drafts.reconcile_confirmed_save(&submitted, &saved);
            } else {
                self.drafts.sync_unedited(&saved, None);
            }
            self.conversation.sync_config(&vc_saved, true);
            if self.cap_state != CapState::Unsupported {
                self.cap_reload_epoch = self.cap_reload_epoch.wrapping_add(1);
                self.cap_seen_key = None;
            }
            changed = true;
        } else {
            if prefs.speech.failed && !prefs.speech.saving() && !prefs.speech.needs_reconciliation()
            {
                self.submitted = None;
                self.conversation.note_save_failed();
            }
            let voice = self.capabilities_voice().map(str::to_owned);
            self.drafts.sync_unedited(&saved, voice.as_deref());
            self.conversation.sync_config(&vc_saved, false);
        }

        let caps_snapshot = self.cached_caps.clone();
        changed |= self
            .conversation
            .poll(prefs, caps_snapshot.as_ref(), wake, active);

        changed |= self.poll_capabilities(prefs, &saved, wake, active);

        changed
    }
}
