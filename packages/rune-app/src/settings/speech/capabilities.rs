//! Speech capabilities polling, caching, and retry state for Preferences → Voice.
use super::Speech;
use crate::{
    platform,
    settings::preferences::{Owner, Preferences},
};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::speech::{
        SpeechCapabilities, SpeechCapabilitiesOutcome, SpeechSettings, js_trim,
        read_speech_capabilities,
    },
};
use rune::Waker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum CapState {
    Idle,
    Loading,
    Loaded,
    Unsupported,
}

impl Default for CapState {
    fn default() -> Self {
        Self::Idle
    }
}

pub(super) type CapKey = (u64, u64, u64);
pub(super) type CapFlight = (CapKey, Sender<()>, Receiver<SpeechCapabilitiesOutcome>);

impl Speech {
    pub(super) fn cancel_cap_flight(&mut self) {
        if self.cap_flight.take().is_some() && self.cap_state == CapState::Loading {
            self.cap_state = if self.cached_caps.is_some() {
                CapState::Loaded
            } else {
                CapState::Idle
            };
        }
    }

    pub(in crate::settings) fn cap_state(&self) -> CapState {
        self.cap_state
    }

    pub(in crate::settings) fn cap_failed(&self) -> bool {
        self.cap_error
    }

    pub(in crate::settings) fn loaded_capabilities(&self) -> Option<&SpeechCapabilities> {
        self.cached_caps.as_ref()
    }

    pub(in crate::settings) fn separate_supported(&self) -> bool {
        // Keep `separateProviders` editable when capabilities are absent/unsupported (404/501)
        // so `config.server.speech` stays configurable; preserve last valid capabilities on error.
        self.cached_caps
            .as_ref()
            .is_none_or(|caps| caps.supports_separate_providers)
    }

    pub(in crate::settings) fn capabilities_voice(&self) -> Option<&str> {
        self.loaded_capabilities()
            .filter(|_| !self.cap_error && self.cap_flight.is_none())
            .map(|c| c.tts_voice.as_str())
            .filter(|v| !js_trim(v).is_empty())
    }

    pub(in crate::settings) fn request_retry(&mut self, prefs: &mut Preferences) {
        if !prefs.speech.saving() && !prefs.speech.needs_reconciliation() {
            prefs.speech.clear_error();
        }
        prefs.refresh_speech_server();
        self.cap_error = false;
        self.cancel_cap_flight();
        self.cap_reload_epoch = self.cap_reload_epoch.wrapping_add(1);
        prefs.bump_voice_capabilities_change_epoch();
        self.cap_seen_key = None;
        if self.cap_state == CapState::Unsupported {
            self.cap_state = CapState::Idle;
        }
    }

    pub(super) fn poll_capabilities(
        &mut self,
        prefs: &Preferences,
        saved: &SpeechSettings,
        wake: &Waker,
        active: bool,
    ) -> bool {
        let mut changed = false;

        if !active {
            if self.cap_flight.is_some() {
                self.cancel_cap_flight();
                self.cap_seen_key = None;
                changed = true;
            }
            return changed;
        }

        let online = prefs.can_retry() && !prefs.is_transport_lost();
        if !online {
            if self.cap_flight.is_some() {
                self.cancel_cap_flight();
                self.cap_seen_key = None;
                changed = true;
            }
            return changed;
        }

        let Some(backend) = prefs.backend.clone() else {
            return changed;
        };
        let drop_gen = backend.client.drop_generation();
        if self.cap_drop_gen != Some(drop_gen) {
            let reconnected = self.cap_drop_gen.is_some();
            self.cap_drop_gen = Some(drop_gen);
            if reconnected {
                // Transport reconnected: cancel any stale flight and allow rediscovering routes
                // that previously returned 404/501 in an earlier transport generation.
                self.cancel_cap_flight();
                self.cap_seen_key = None;
                if self.cap_state == CapState::Unsupported {
                    self.cap_state = CapState::Idle;
                }
                changed = true;
            }
        }

        let key: CapKey = (
            backend.client.preferences_revision(Owner::Server),
            drop_gen,
            self.cap_reload_epoch,
        );

        // Cancel an obsolete in-flight read immediately instead of waiting for it to finish.
        if self
            .cap_flight
            .as_ref()
            .is_some_and(|(started, _, _)| *started != key)
        {
            self.cancel_cap_flight();
            self.cap_seen_key = None;
            changed = true;
        }

        if let Some(outcome) = self
            .cap_flight
            .as_ref()
            .and_then(|(_, _, inbox)| inbox.try_recv().ok())
        {
            let started_key = self.cap_flight.take().map(|(k, _, _)| k);
            if started_key == Some(key) {
                match outcome {
                    SpeechCapabilitiesOutcome::Loaded(caps) => {
                        self.cached_caps = Some(*caps);
                        self.cap_state = CapState::Loaded;
                        self.cap_error = false;
                    }
                    SpeechCapabilitiesOutcome::Unsupported => {
                        self.cached_caps = None;
                        self.cap_state = CapState::Unsupported;
                        self.cap_error = false;
                    }
                    SpeechCapabilitiesOutcome::Failed => {
                        // Preserve the last valid capabilities snapshot alongside the error state.
                        self.cap_error = true;
                        self.cap_state = if self.cached_caps.is_some() {
                            CapState::Loaded
                        } else {
                            CapState::Idle
                        };
                    }
                }
                let voice = self.capabilities_voice().map(str::to_owned);
                self.drafts.sync_unedited(saved, voice.as_deref());
            } else {
                self.cap_seen_key = None;
                if self.cap_state == CapState::Loading {
                    self.cap_state = if self.cached_caps.is_some() {
                        CapState::Loaded
                    } else {
                        CapState::Idle
                    };
                }
            }
            changed = true;
        }

        if self.cap_flight.is_none()
            && self.cap_seen_key != Some(key)
            && self.cap_state != CapState::Unsupported
        {
            let (cancel, cancelled) = bounded(1);
            let (out, inbox) = bounded(1);
            let wake = wake.clone();
            self.cap_seen_key = Some(key);
            if self.cached_caps.is_none() {
                self.cap_state = CapState::Loading;
            }
            self.cap_flight = Some((key, cancel, inbox));
            platform::spawn(async move {
                if let Some(outcome) =
                    platform::reads::cancellable(&cancelled, read_speech_capabilities(&backend))
                        .await
                    && out.send(outcome).await.is_ok()
                {
                    wake();
                }
            });
            changed = true;
        }

        changed
    }
}
