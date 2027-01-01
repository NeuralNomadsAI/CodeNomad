//! This device's dictation engine: `choice.json` with its Hex readiness probe, or the browser's
//! local storage.
#[cfg(not(target_arch = "wasm32"))]
mod choice;
#[cfg(not(target_arch = "wasm32"))]
mod runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
use crate::platform::{
    self,
    speech::{
        DictationRoute,
        hex::prepare::{
            HexCapabilitiesState, HexPlan, HexPrepareError, HexPrepareEvent, HexPreparePhase,
        },
        update_cached_dictation_route,
    },
};
#[cfg(not(target_arch = "wasm32"))]
use choice::ChoicePreference;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::{Receiver, Sender};
#[cfg(not(target_arch = "wasm32"))]
pub(super) use platform::speech::hex::manifest::desktop_user_data_base as user_data_base;

// Hex is desktop-only; Api and System are shared with the web.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum DeviceEngine {
    Api,
    Hex,
    System,
}

impl Default for DeviceEngine {
    fn default() -> Self {
        Self::Api
    }
}

impl DeviceEngine {
    fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Hex => "hex",
            Self::System => "system",
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "api" => Some(Self::Api),
            "hex" => Some(Self::Hex),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum DeviceReply {
    Loaded {
        pref: Result<ChoicePreference, ()>,
        hex: HexCapabilitiesState,
    },
    Selected {
        engine: DeviceEngine,
        result: Result<String, Option<ChoicePreference>>,
        hex: HexCapabilitiesState,
    },
}

// Reading and selecting states are used on desktop native builds.
#[allow(dead_code)]
#[derive(Default)]
pub(in crate::settings) struct DeviceSpeech {
    pub(super) loaded: bool,
    pub(super) reading: bool,
    pub(super) read_failed: bool,
    pub(super) selecting: bool,
    pub(super) engine: DeviceEngine,
    /// No choice is stored: `engine` is only the default.
    pub(super) unchosen: bool,
    #[cfg(not(target_arch = "wasm32"))]
    revision: String,
    pub(super) hex_ready: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) hex_state: Option<HexCapabilitiesState>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) prepare_phase: Option<HexPreparePhase>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) prepare_error: Option<HexPrepareError>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) resume_prepare: bool,
    pub(super) save_failed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    flight: Option<Receiver<DeviceReply>>,
    #[cfg(not(target_arch = "wasm32"))]
    prepare_cancel: Option<Sender<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    prepare_events: Option<Receiver<HexPrepareEvent>>,
}

impl Clone for DeviceSpeech {
    fn clone(&self) -> Self {
        Self {
            loaded: self.loaded,
            reading: false,
            read_failed: self.read_failed,
            selecting: false,
            engine: self.engine,
            unchosen: self.unchosen,
            #[cfg(not(target_arch = "wasm32"))]
            revision: self.revision.clone(),
            hex_ready: self.hex_ready,
            #[cfg(not(target_arch = "wasm32"))]
            hex_state: self.hex_state.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            prepare_phase: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_error: self.prepare_error,
            #[cfg(not(target_arch = "wasm32"))]
            resume_prepare: self.resume_prepare,
            save_failed: self.save_failed,
            #[cfg(not(target_arch = "wasm32"))]
            flight: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_cancel: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_events: None,
        }
    }
}

impl DeviceSpeech {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn busy(&self) -> bool {
        self.reading || self.selecting || self.prepare_phase.is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn can_change(&self) -> bool {
        self.loaded && !self.busy() && (!self.read_failed || self.must_choose())
    }

    /// The saved engine no longer exists. Its valid revision allows an explicit replacement.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn must_choose(&self) -> bool {
        self.read_failed && !self.revision.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn can_select(&self, engine: DeviceEngine) -> bool {
        self.can_change()
            && (self.read_failed || self.unchosen || self.engine != engine)
            && (engine != DeviceEngine::Hex || self.hex_ready)
            && (engine != DeviceEngine::System || platform::speech::system_dictation().is_some())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn apply_preference(&mut self, pref: Option<ChoicePreference>) {
        let engine = pref.as_ref().and_then(|p| p.engine);
        self.read_failed = engine.is_none();
        if let Some(engine) = engine {
            self.engine = engine;
        }
        self.revision = pref.map(|p| p.revision).unwrap_or_default();
        // Only a missing file reads without a revision.
        self.unchosen = !self.read_failed && self.revision.is_empty();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hex_plan(&self) -> Option<&HexPlan> {
        match self.hex_state.as_ref()? {
            HexCapabilitiesState::NeedsPreparation(plan) => Some(plan),
            _ => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hex_label_key(&self) -> &'static str {
        if !platform::speech::microphone_available() {
            return "settings.speech.device.hexUnavailable";
        }
        match self.hex_state.as_ref() {
            Some(HexCapabilitiesState::Ready) => "settings.speech.device.hex",
            Some(HexCapabilitiesState::NeedsPreparation(_)) => {
                "settings.speech.device.hexNeedsPreparation"
            }
            _ => {
                if self.hex_ready {
                    "settings.speech.device.hex"
                } else {
                    "settings.speech.device.hexUnavailable"
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sync_route_cache(&self) {
        let route = if self.read_failed {
            DictationRoute::PreferenceUnavailable
        } else {
            match self.engine {
                DeviceEngine::Api if self.unchosen && !self.hex_ready => DictationRoute::Unchosen,
                DeviceEngine::Api => DictationRoute::Api,
                DeviceEngine::System => DictationRoute::System,
                DeviceEngine::Hex if self.hex_ready => DictationRoute::HexReady,
                DeviceEngine::Hex => DictationRoute::HexNotReady,
            }
        };
        update_cached_dictation_route(route);
    }

    pub(super) fn close(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let was_preparing = self.prepare_phase.is_some()
                || self.prepare_cancel.is_some()
                || self.prepare_events.is_some();
            if let Some(cancel) = self.prepare_cancel.take() {
                let _ = cancel.try_send(());
                cancel.close();
            }
            if was_preparing {
                self.resume_prepare = true;
                self.prepare_error = None;
            }
            self.prepare_events = None;
            self.prepare_phase = None;
            if self.reading {
                self.flight = None;
                self.reading = false;
            }
        }
        self.loaded = false;
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn poll(&mut self, _wake: &rune::Waker, active: bool) -> bool {
        use crate::platform::speech::{DictationRoute, dictation_route};
        if active && !self.loaded {
            self.loaded = true;
            let route = dictation_route();
            self.unchosen = route == DictationRoute::Unchosen;
            self.engine = if route == DictationRoute::System {
                DeviceEngine::System
            } else {
                DeviceEngine::Api
            };
            return true;
        }
        false
    }

    /// The picker offers only what the browser can do.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn can_select(&self, engine: DeviceEngine) -> bool {
        self.loaded && (self.unchosen || self.engine != engine)
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn select(&mut self, engine: DeviceEngine, _wake: &rune::Waker) {
        let key = crate::platform::speech::WEB_CHOICE_KEY;
        let stored = web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .is_some_and(|storage| storage.set_item(key, engine.as_str()).is_ok());
        self.save_failed = !stored;
        if stored {
            self.engine = engine;
            self.unchosen = false;
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_hex_ready(&mut self) {
        self.loaded = true;
        self.read_failed = false;
        self.engine = DeviceEngine::Hex;
        self.hex_ready = true;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.hex_state = Some(HexCapabilitiesState::Ready);
        }
        self.save_failed = false;
    }
}
