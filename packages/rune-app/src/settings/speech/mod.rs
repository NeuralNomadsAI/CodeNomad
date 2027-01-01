//! Preferences → Voice, and the Voice group of Preferences → Providers.
mod capabilities;
mod conversation;
mod device;
mod probes;
mod shared;
mod sound;
#[cfg(test)]
mod tests;
mod view;
mod voice;

pub(super) use capabilities::CapState;
pub(crate) use conversation::{
    engine_change_epoch, has_local_live_voice_consent, read_local_conversation_engine,
    remember_local_live_voice_consent,
};
pub(super) use probes::{TestInputPhase, TestPlaybackPhase};
pub(super) use shared::{ServerContext, ServerEffects, Shared};

use super::preferences::Preferences;
use capabilities::{CapFlight, CapKey};
use codenomad_client::settings::speech::SpeechCapabilities;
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
    PlaybackProvider,
    PlaybackMode,
    TtsFormat,
    ConversationEngine,
    SoundConnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InfoTip {
    PromptVoiceInput,
    PlaybackMode,
}

/// Where the last save came from, to show its failure there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Card {
    Dictation,
    Playback,
    /// The playback voice field.
    PlaybackVoice,
    Conversation,
    /// Playback mode and output format.
    Options,
    Sound,
}

#[derive(Default)]
pub(super) struct Speech {
    owner: Option<String>,
    binding_epoch: Option<(usize, u64)>,
    cap_state: CapState,
    cached_caps: Option<SpeechCapabilities>,
    cap_error: bool,
    cap_flight: Option<CapFlight>,
    cap_seen_key: Option<CapKey>,
    cap_drop_gen: Option<u64>,
    cap_reload_epoch: u64,
    seen_saved_generation: u64,
    saved_from: Option<Card>,
    /// The card whose chosen provider this device switches to once it is saved.
    device_follows_save: Option<Card>,

    pub(super) open_picker: Option<Picker>,
    pub(super) info_open: Option<InfoTip>,
    pub(super) voice: voice::VoiceDraft,
    pub(super) sound: sound::Sound,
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
        self.sound.leave();
        self.device_follows_save = None;
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn suspend_for_auth(&mut self) {
        self.close();
        self.owner = None;
    }

    fn stop_test_for_engine_change(&mut self, engine: device::DeviceEngine) -> bool {
        if !self.device.can_select(engine) {
            return false;
        }
        self.stop_test_input();
        true
    }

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

    pub(super) fn save(&mut self, prefs: &mut Preferences, from: Card, patch: Value) -> bool {
        let Some(wake) = self
            .wake
            .clone()
            .or_else(|| prefs.window_wake.clone())
            .or_else(|| prefs.main_wake.clone())
        else {
            return false;
        };
        // An earlier save left unconfirmed must not be completed by this one.
        self.device_follows_save = None;
        let started = prefs.start_speech_save(patch, &wake);
        if started {
            self.saved_from = Some(from);
        }
        started
    }

    fn save_failed(&self, prefs: &Preferences, card: Card) -> bool {
        prefs.speech.failed && self.saved_from == Some(card)
    }

    /// The playback voice follows the provider in use, on a current answer only. The conversation
    /// engine is this device's, so its voice follows it at once.
    fn sync_voices(&mut self) {
        if let Some(caps) = &self.cached_caps {
            self.conversation.sync_voice(caps);
        }
        if self.cap_failed() || self.cap_flight.is_some() {
            return;
        }
        let Some(caps) = self.cached_caps.as_ref() else {
            return;
        };
        let playback = caps
            .tts_provider
            .as_deref()
            .and_then(|id| caps.sound_provider(id));
        match playback {
            Some(provider) => self.voice.sync(
                &provider.id,
                provider.tts_voice.as_deref().unwrap_or_default(),
            ),
            None => self.voice = Default::default(),
        }
    }

    pub fn poll_without_server(&mut self, wake: &Waker, active: bool) -> bool {
        if !active {
            self.close();
            return false;
        }
        self.wake = Some(wake.clone());
        let mut changed = false;
        if self.owner.is_some()
            || self.cached_caps.is_some()
            || self.cap_flight.is_some()
            || self.cap_state != CapState::Idle
            || self.cap_error
        {
            self.owner = None;
            self.binding_epoch = None;
            self.cancel_cap_flight();
            self.cached_caps = None;
            self.cap_state = CapState::Idle;
            self.cap_error = false;
            self.cap_seen_key = None;
            self.cap_drop_gen = None;
            self.voice = Default::default();
            self.device_follows_save = None;
            self.sound.leave();
            self.stop_test_input();
            self.open_picker = None;
            if !self.reads_with_system() {
                self.stop_test_playback();
            }
            changed = true;
        }
        changed |= self.device.poll(wake, active);
        changed |= self.poll_tests(None, wake);
        changed
    }

    pub fn poll(&mut self, prefs: &mut Preferences, wake: &Waker, active: bool) -> bool {
        self.wake = Some(wake.clone());
        let sound = self.sound.shown && self.sound.open;
        if !sound {
            self.sound.leave();
        }
        // Both pages read the same providers.
        let reading = active || sound;
        prefs.show_speech(reading);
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
        let epoch = prefs.binding_identity();
        if owner != self.owner.as_deref() {
            match owner {
                None => {
                    // Auth expired or temporarily offline: clear typed keys and cancel in-flight
                    // reads and tests, keeping other typed values for same-server sign-in.
                    self.owner = None;
                    self.cancel_cap_flight();
                    self.cap_seen_key = None;
                    self.stop_test_input();
                    self.stop_test_playback();
                    self.sound.leave();
                    self.open_picker = None;
                    self.device_follows_save = None;
                    changed = true;
                }
                Some(new_owner) if self.binding_epoch == Some(epoch) => {
                    // Same verified server re-authenticated.
                    self.owner = Some(new_owner.to_owned());
                    self.cancel_cap_flight();
                    self.cap_seen_key = None;
                    self.sound.leave();
                    self.open_picker = None;
                    self.device_follows_save = None;
                    changed = true;
                }
                Some(new_owner) => {
                    let device = self.device.clone();
                    let mut sound = sound::Sound::default();
                    (sound.shown, sound.open) = (self.sound.shown, self.sound.open);
                    *self = Self {
                        owner: Some(new_owner.to_owned()),
                        binding_epoch: Some(epoch),

                        sound,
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
            changed |= self.poll_tests(Some(prefs), wake);
        } else if !matches!(self.test_input, TestInputPhase::Idle)
            || !matches!(self.test_playback, TestPlaybackPhase::Idle)
        {
            self.stop_test_input();
            self.stop_test_playback();
            changed = true;
        }
        changed |= prefs.poll_speech_writes();

        let saved_gen = prefs.speech.saved_generation();
        if saved_gen != self.seen_saved_generation {
            self.seen_saved_generation = saved_gen;
            if std::mem::take(&mut self.sound.submitted) {
                self.sound.form = None;
            }
            match self.device_follows_save.take() {
                Some(Card::Playback) => crate::platform::speech::system_voice::choose(false),
                Some(Card::Dictation) => {
                    self.select_device_engine(device::DeviceEngine::Api, wake);
                }
                _ => {}
            }
            if self.cap_state != CapState::Unsupported {
                self.cap_reload_epoch = self.cap_reload_epoch.wrapping_add(1);
                self.cap_seen_key = None;
            }
            changed = true;
        } else if prefs.speech.failed
            && !prefs.speech.saving()
            && !prefs.speech.needs_reconciliation()
        {
            self.sound.submitted = false;
            self.device_follows_save = None;
        }

        let caps_snapshot = self.cached_caps.clone();
        changed |= self
            .conversation
            .poll(prefs, caps_snapshot.as_ref(), wake, reading);

        changed |= self.poll_capabilities(prefs, wake, reading);
        self.sync_voices();
        if let Some(caps) = &self.cached_caps {
            self.sound.sync(&caps.sound_providers);
        }

        changed
    }
}
