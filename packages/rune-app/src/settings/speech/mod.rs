//! Preferences → Voice: prompt voice input toggle, playback settings, and API credentials.
mod conversation;
mod device;
mod shared;
mod view;

pub(crate) use conversation::{
    engine_change_epoch, has_local_live_voice_consent, read_local_conversation_engine,
    remember_local_live_voice_consent,
};
pub(super) use shared::{ServerContext, ServerEffects, Shared};

use super::preferences::{Owner, Preferences};
use crate::platform;
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::speech::{
        SpeechCapabilities, SpeechCapabilitiesOutcome, SpeechDirectionDraft, SpeechDraft,
        SpeechKeyWrite, SpeechPlaybackMode, SpeechSettings, SpeechTtsFormat, build_speech_patch,
        js_trim, normalize_speech_settings, normalize_voice_conversation_config,
        read_speech_capabilities,
    },
};
use rune::{TextEdit, Waker};
use serde_json::Value;

use std::sync::atomic::{AtomicU64, Ordering};

static CAPABILITIES_CHANGE_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn capabilities_change_epoch() -> u64 {
    CAPABILITIES_CHANGE_EPOCH.load(Ordering::Acquire)
}

pub(crate) fn bump_capabilities_change_epoch() {
    CAPABILITIES_CHANGE_EPOCH.fetch_add(1, Ordering::Release);
}

fn permission_error_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "promptInput.voiceInput.error.permissionDenied"
    } else {
        "promptInput.voiceInput.error.permission"
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Shared,
    Stt,
    Tts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextField {
    TtsVoice,
    SharedBaseUrl,
    SttModel,
    TtsModel,
    SttBaseUrl,
    SttModelDir,
    TtsBaseUrl,
    TtsModelDir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CapState {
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

#[derive(Default)]
pub(super) struct TextDraft {
    baseline: String,
    edited: bool,
    /// Displayed URL captured when an API key was entered beside it (prevents SSE re-pairing).
    pinned: Option<String>,
    pub(super) edit: TextEdit,
}

impl TextDraft {
    fn sync(&mut self, value: &str) {
        if !self.edited
            && self.pinned.is_none()
            && self.edit.text == self.baseline
            && self.baseline != value
        {
            self.baseline = value.to_owned();
            self.edit = TextEdit::new(value);
        }
    }

    fn reset(&mut self, value: &str) {
        self.baseline = value.to_owned();
        self.edited = false;
        self.pinned = None;
        self.edit = TextEdit::new(value);
    }

    fn on_explicit_edit(&mut self) {
        self.edited = true;
        self.pinned = None;
    }

    fn pin_current(&mut self) {
        if self.pinned.is_none() {
            self.pinned = Some(self.edit.text.clone());
        }
    }

    fn unpin_if_unedited(&mut self) {
        if !self.edited && self.pinned.as_deref() == Some(self.edit.text.as_str()) {
            self.pinned = None;
        }
    }

    fn clear_implicit_pin(&mut self) {
        self.pinned = None;
    }

    fn explicit_draft_value(&self) -> Option<String> {
        (self.edited || self.edit.text != self.baseline).then(|| self.edit.text.clone())
    }

    fn captured_url_for_key(&self) -> String {
        if self.edited || self.edit.text != self.baseline {
            self.edit.text.clone()
        } else {
            self.pinned
                .clone()
                .unwrap_or_else(|| self.edit.text.clone())
        }
    }
}

#[derive(Default)]
pub(super) struct KeyDraft {
    pub(super) edit: TextEdit,
    pub(super) clear_key: bool,
}

impl KeyDraft {
    fn reset(&mut self) {
        self.edit = TextEdit::default();
        self.clear_key = false;
    }
}

#[derive(Clone)]
struct SubmittedDirection {
    api_key: String,
    clear_key: bool,
    base_url: String,
    model: Option<String>,
}

#[derive(Clone, Default)]
struct SubmittedDraft {
    playback_mode: Option<SpeechPlaybackMode>,
    tts_format: Option<SpeechTtsFormat>,
    tts_voice: Option<String>,
    separate_providers: Option<bool>,
    shared_credentials: Option<SubmittedDirection>,
    stt_model: Option<String>,
    tts_model: Option<String>,
    stt: Option<SubmittedDirection>,
    tts: Option<SubmittedDirection>,
}

#[derive(Default)]
pub(super) struct Drafts {
    pub(super) separate_providers: Option<bool>,
    pub(super) playback_mode: Option<SpeechPlaybackMode>,
    pub(super) tts_format: Option<SpeechTtsFormat>,
    pub(super) tts_voice: TextDraft,
    pub(super) shared_key: KeyDraft,
    pub(super) shared_base_url: TextDraft,
    pub(super) stt_model: TextDraft,
    pub(super) tts_model: TextDraft,
    pub(super) stt_key: KeyDraft,
    pub(super) stt_base_url: TextDraft,
    pub(super) stt_model_dir: TextDraft,
    pub(super) tts_key: KeyDraft,
    pub(super) tts_base_url: TextDraft,
    pub(super) tts_model_dir: TextDraft,
}

impl Drafts {
    pub(super) fn clear_secrets(&mut self) {
        self.shared_key.reset();
        self.stt_key.reset();
        self.tts_key.reset();
        self.shared_base_url.clear_implicit_pin();
        self.stt_base_url.clear_implicit_pin();
        self.tts_base_url.clear_implicit_pin();
    }

    pub(super) fn on_key_change(&mut self, dir: Direction) {
        let (key, url) = match dir {
            Direction::Shared => (&mut self.shared_key, &mut self.shared_base_url),
            Direction::Stt => (&mut self.stt_key, &mut self.stt_base_url),
            Direction::Tts => (&mut self.tts_key, &mut self.tts_base_url),
        };
        // Any real text change cancels a pending clear marker; focus alone never runs on_change.
        key.clear_key = false;
        if !js_trim(&key.edit.text).is_empty() {
            url.pin_current();
        } else {
            url.unpin_if_unedited();
        }
    }

    pub(super) fn on_text_change(&mut self, field: TextField) {
        match field {
            TextField::TtsVoice => self.tts_voice.on_explicit_edit(),
            TextField::SharedBaseUrl => self.shared_base_url.on_explicit_edit(),
            TextField::SttModel => self.stt_model.on_explicit_edit(),
            TextField::TtsModel => self.tts_model.on_explicit_edit(),
            TextField::SttBaseUrl => self.stt_base_url.on_explicit_edit(),
            TextField::SttModelDir => self.stt_model_dir.on_explicit_edit(),
            TextField::TtsBaseUrl => self.tts_base_url.on_explicit_edit(),
            TextField::TtsModelDir => self.tts_model_dir.on_explicit_edit(),
        }
    }

    fn sync_unedited(&mut self, saved: &SpeechSettings, capabilities_voice: Option<&str>) {
        let voice = capabilities_voice
            .map(js_trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(saved.tts_voice.as_str());
        self.tts_voice.sync(voice);
        self.shared_base_url
            .sync(saved.base_url.as_deref().unwrap_or(""));
        self.stt_model.sync(&saved.stt_model);
        self.tts_model.sync(&saved.tts_model);
        self.stt_base_url
            .sync(saved.stt.base_url.as_deref().unwrap_or(""));
        self.stt_model_dir.sync(&saved.stt.model);
        self.tts_base_url
            .sync(saved.tts.base_url.as_deref().unwrap_or(""));
        self.tts_model_dir.sync(&saved.tts.model);
    }

    #[cfg(test)]
    fn reset(&mut self, saved: &SpeechSettings, capabilities_voice: Option<&str>) {
        self.separate_providers = None;
        self.playback_mode = None;
        self.tts_format = None;
        self.shared_key.reset();
        self.stt_key.reset();
        self.tts_key.reset();
        let voice = capabilities_voice
            .map(js_trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(saved.tts_voice.as_str());
        self.tts_voice.reset(voice);
        self.shared_base_url
            .reset(saved.base_url.as_deref().unwrap_or(""));
        self.stt_model.reset(&saved.stt_model);
        self.tts_model.reset(&saved.tts_model);
        self.stt_base_url
            .reset(saved.stt.base_url.as_deref().unwrap_or(""));
        self.stt_model_dir.reset(&saved.stt.model);
        self.tts_base_url
            .reset(saved.tts.base_url.as_deref().unwrap_or(""));
        self.tts_model_dir.reset(&saved.tts.model);
    }

    fn capture_submitted(&self, patch: &Value) -> SubmittedDraft {
        let Some(map) = patch.get("speech").and_then(Value::as_object) else {
            return SubmittedDraft::default();
        };
        SubmittedDraft {
            playback_mode: map
                .contains_key("playbackMode")
                .then_some(self.playback_mode)
                .flatten(),
            tts_format: map
                .contains_key("ttsFormat")
                .then_some(self.tts_format)
                .flatten(),
            tts_voice: map
                .contains_key("ttsVoice")
                .then(|| self.tts_voice.edit.text.clone()),
            separate_providers: map
                .contains_key("separateProviders")
                .then_some(self.separate_providers)
                .flatten(),
            shared_credentials: (map.contains_key("apiKey") || map.contains_key("baseUrl")).then(
                || SubmittedDirection {
                    api_key: self.shared_key.edit.text.clone(),
                    clear_key: self.shared_key.clear_key,
                    base_url: self.shared_base_url.edit.text.clone(),
                    model: None,
                },
            ),
            stt_model: map
                .contains_key("sttModel")
                .then(|| self.stt_model.edit.text.clone()),
            tts_model: map
                .contains_key("ttsModel")
                .then(|| self.tts_model.edit.text.clone()),
            stt: map.contains_key("stt").then(|| SubmittedDirection {
                api_key: self.stt_key.edit.text.clone(),
                clear_key: self.stt_key.clear_key,
                base_url: self.stt_base_url.edit.text.clone(),
                model: Some(self.stt_model_dir.edit.text.clone()),
            }),
            tts: map.contains_key("tts").then(|| SubmittedDirection {
                api_key: self.tts_key.edit.text.clone(),
                clear_key: self.tts_key.clear_key,
                base_url: self.tts_base_url.edit.text.clone(),
                model: Some(self.tts_model_dir.edit.text.clone()),
            }),
        }
    }

    /// Reset only the draft fields that were actually submitted in `submitted` and have not
    /// changed locally since clicking Save; leave untouched/hidden drafts intact.
    fn reconcile_confirmed_save(
        &mut self,
        submitted: &SubmittedDraft,
        saved: &SpeechSettings,
        capabilities_voice: Option<&str>,
    ) {
        let voice = capabilities_voice
            .map(js_trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(saved.tts_voice.as_str());
        if submitted.playback_mode.is_some() && self.playback_mode == submitted.playback_mode {
            self.playback_mode = None;
        }
        if submitted.tts_format.is_some() && self.tts_format == submitted.tts_format {
            self.tts_format = None;
        }
        if submitted.tts_voice.as_deref() == Some(self.tts_voice.edit.text.as_str()) {
            self.tts_voice.reset(voice);
        }
        if submitted.separate_providers.is_some()
            && self.separate_providers == submitted.separate_providers
        {
            self.separate_providers = None;
        }
        if let Some(sub) = &submitted.shared_credentials {
            if self.shared_key.edit.text == sub.api_key
                && self.shared_key.clear_key == sub.clear_key
            {
                self.shared_key.reset();
            }
            if self.shared_base_url.edit.text == sub.base_url {
                self.shared_base_url
                    .reset(saved.base_url.as_deref().unwrap_or(""));
            }
        }
        if submitted.stt_model.as_deref() == Some(self.stt_model.edit.text.as_str()) {
            self.stt_model.reset(&saved.stt_model);
        }
        if submitted.tts_model.as_deref() == Some(self.tts_model.edit.text.as_str()) {
            self.tts_model.reset(&saved.tts_model);
        }
        if let Some(sub) = &submitted.stt {
            if self.stt_key.edit.text == sub.api_key && self.stt_key.clear_key == sub.clear_key {
                self.stt_key.reset();
            }
            if self.stt_base_url.edit.text == sub.base_url {
                self.stt_base_url
                    .reset(saved.stt.base_url.as_deref().unwrap_or(""));
            }
            if sub.model.as_deref() == Some(self.stt_model_dir.edit.text.as_str()) {
                self.stt_model_dir.reset(&saved.stt.model);
            }
        }
        if let Some(sub) = &submitted.tts {
            if self.tts_key.edit.text == sub.api_key && self.tts_key.clear_key == sub.clear_key {
                self.tts_key.reset();
            }
            if self.tts_base_url.edit.text == sub.base_url {
                self.tts_base_url
                    .reset(saved.tts.base_url.as_deref().unwrap_or(""));
            }
            if sub.model.as_deref() == Some(self.tts_model_dir.edit.text.as_str()) {
                self.tts_model_dir.reset(&saved.tts.model);
            }
        }
        self.sync_unedited(saved, capabilities_voice);
    }

    fn key_write(key: &KeyDraft, url: &TextDraft) -> Option<SpeechKeyWrite> {
        (!js_trim(&key.edit.text).is_empty()).then(|| SpeechKeyWrite {
            api_key: key.edit.text.clone(),
            base_url: url.captured_url_for_key(),
        })
    }

    fn to_speech_draft(&self) -> SpeechDraft {
        let shared_key_write = Self::key_write(&self.shared_key, &self.shared_base_url);
        let stt_key_write = Self::key_write(&self.stt_key, &self.stt_base_url);
        let tts_key_write = Self::key_write(&self.tts_key, &self.tts_base_url);
        SpeechDraft {
            separate_providers: self.separate_providers,
            shared_clear_key: self.shared_key.clear_key && shared_key_write.is_none(),
            shared_key_write,
            shared_base_url: self.shared_base_url.explicit_draft_value(),
            stt_model: self.stt_model.explicit_draft_value(),
            tts_model: self.tts_model.explicit_draft_value(),
            tts_voice: self.tts_voice.explicit_draft_value(),
            playback_mode: self.playback_mode,
            tts_format: self.tts_format,
            stt: SpeechDirectionDraft {
                clear_key: self.stt_key.clear_key && stt_key_write.is_none(),
                key_write: stt_key_write,
                base_url: self.stt_base_url.explicit_draft_value(),
                model: self.stt_model_dir.explicit_draft_value(),
            },
            tts: SpeechDirectionDraft {
                clear_key: self.tts_key.clear_key && tts_key_write.is_none(),
                key_write: tts_key_write,
                base_url: self.tts_base_url.explicit_draft_value(),
                model: self.tts_model_dir.explicit_draft_value(),
            },
        }
    }
}

type CapKey = (u64, u64, u64);
type CapFlight = (CapKey, Sender<()>, Receiver<SpeechCapabilitiesOutcome>);

pub(super) enum TestInputPhase {
    Idle,
    Recording {
        started: bool,
        use_hex: bool,
        handle: platform::speech::CaptureHandle,
    },
    Transcribing {
        cancel: Sender<()>,
        replies: Receiver<Result<String, &'static str>>,
    },
}

impl Default for TestInputPhase {
    fn default() -> Self {
        Self::Idle
    }
}

pub(super) enum TestPlaybackPhase {
    Idle,
    Generating {
        cancel: Sender<()>,
        replies: Receiver<
            Result<
                codenomad_client::speech::SynthesizedAudio,
                codenomad_client::speech::SpeechApiError,
            >,
        >,
    },
    Playing(platform::speech::PlaybackHandle),
}

impl Default for TestPlaybackPhase {
    fn default() -> Self {
        Self::Idle
    }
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
        if self.device.engine == engine
            || self.device.selecting
            || self.device.prepare_phase.is_some()
            || (engine == device::DeviceEngine::Hex && !self.device.hex_ready)
        {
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

    pub(super) fn stop_test_input(&mut self) {
        match std::mem::replace(&mut self.test_input, TestInputPhase::Idle) {
            TestInputPhase::Idle => {}
            TestInputPhase::Recording { mut handle, .. } => handle.cancel(),
            TestInputPhase::Transcribing { cancel, .. } => {
                cancel.close();
            }
        }
    }

    pub(super) fn stop_test_playback(&mut self) {
        match std::mem::replace(&mut self.test_playback, TestPlaybackPhase::Idle) {
            TestPlaybackPhase::Idle => {}
            TestPlaybackPhase::Generating { cancel, .. } => {
                cancel.close();
            }
            TestPlaybackPhase::Playing(mut handle) => handle.stop(),
        }
    }

    pub(super) fn toggle_test_input(&mut self, prefs: &Preferences) {
        match &mut self.test_input {
            TestInputPhase::Recording { handle, .. } => {
                handle.finish();
                return;
            }
            TestInputPhase::Transcribing { .. } => {
                self.stop_test_input();
                return;
            }
            TestInputPhase::Idle => {}
        }
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if !platform::speech::microphone_available() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let use_hex = {
            if self.device.read_failed {
                self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
                return;
            }
            if self.device.engine == device::DeviceEngine::Hex {
                if !self.device.hex_ready {
                    self.test_input_error = Some("voice.command.setupDictation");
                    return;
                }
                true
            } else {
                false
            }
        };
        #[cfg(target_arch = "wasm32")]
        let use_hex = false;
        if !use_hex && prefs.backend.is_none() {
            return;
        }
        self.stop_test_playback();
        self.test_input_result = None;
        self.test_input_error = None;
        let (rate, max_bytes) = if use_hex {
            (
                platform::speech::HEX_PCM_RATE,
                platform::speech::HEX_MAX_PCM_BYTES,
            )
        } else {
            (
                platform::speech::API_PCM_RATE,
                platform::speech::API_MAX_PCM_BYTES,
            )
        };
        match platform::speech::start_capture(rate, max_bytes, wake) {
            Ok(handle) => {
                self.test_input = TestInputPhase::Recording {
                    started: false,
                    use_hex,
                    handle,
                };
            }
            Err(platform::speech::CaptureError::PermissionDenied) => {
                self.test_input_error = Some(permission_error_key());
            }
            Err(_) => {
                self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
            }
        }
    }

    pub(super) fn toggle_test_playback(&mut self, prefs: &Preferences, format: SpeechTtsFormat) {
        if !matches!(self.test_playback, TestPlaybackPhase::Idle) {
            self.stop_test_playback();
            return;
        }
        let Some(backend) = prefs.backend.clone() else {
            return;
        };
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if !platform::speech::playback_available() {
            return;
        }
        self.stop_test_input();
        self.test_playback_error = None;
        let wire_format = if cfg!(all(unix, not(target_arch = "wasm32"))) {
            SpeechTtsFormat::Wav
        } else if cfg!(target_os = "windows")
            && matches!(format, SpeechTtsFormat::Opus | SpeechTtsFormat::Aac)
        {
            SpeechTtsFormat::Wav
        } else {
            format
        };
        let sample_text = crate::strings::t("settings.speech.testPlayback.sample").to_owned();
        let (cancel, cancelled) = bounded(1);
        let (tx, rx) = bounded(1);
        self.test_playback = TestPlaybackPhase::Generating {
            cancel,
            replies: rx,
        };
        platform::spawn(async move {
            let req = codenomad_client::speech::SynthesizeSpeechRequest {
                text: sample_text,
                format: Some(wire_format),
            };
            let Some(outcome) = platform::reads::cancellable(
                &cancelled,
                codenomad_client::speech::synthesize_speech(&backend, req),
            )
            .await
            else {
                return;
            };
            if tx.send(outcome).await.is_ok() {
                wake();
            }
        });
    }

    fn poll_tests(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        let mut changed = false;

        let mut finish_recording: Option<(
            Result<platform::speech::RecordedAudio, platform::speech::CaptureError>,
            bool,
        )> = None;
        let mut recording_closed = false;
        if let TestInputPhase::Recording {
            started,
            use_hex,
            handle,
        } = &mut self.test_input
        {
            loop {
                match handle.events.try_recv() {
                    Ok(ev) => {
                        changed = true;
                        match ev {
                            platform::speech::CaptureEvent::Started => *started = true,
                            platform::speech::CaptureEvent::Finished(res) => {
                                finish_recording = Some((res, *use_hex));
                                break;
                            }
                        }
                    }
                    Err(codenomad_client::TryRecvError::Empty) => break,
                    Err(codenomad_client::TryRecvError::Closed) => {
                        recording_closed = true;
                        break;
                    }
                }
            }
        }
        if recording_closed {
            self.test_input = TestInputPhase::Idle;
            self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
            changed = true;
        } else if let Some((result, use_hex)) = finish_recording {
            self.test_input = TestInputPhase::Idle;
            match result {
                Ok(audio) => {
                    let backend = prefs.backend.clone();
                    if use_hex && !audio.canonical_wav || (!use_hex && backend.is_none()) {
                        self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
                    } else {
                        let (cancel, cancelled) = bounded(1);
                        let (tx, rx) = bounded(1);
                        self.test_input = TestInputPhase::Transcribing {
                            cancel,
                            replies: rx,
                        };
                        let wake = wake.clone();
                        platform::spawn(async move {
                            let res: Result<String, &'static str> = if use_hex {
                                #[cfg(not(target_arch = "wasm32"))]
                                {
                                    match platform::speech::hex::transcribe_wav(
                                        audio.bytes,
                                        &cancelled,
                                    )
                                    .await
                                    {
                                        Ok(text) => Ok(text),
                                        Err(platform::speech::hex::HexError::Cancelled) => return,
                                        Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                                    }
                                }
                                #[cfg(target_arch = "wasm32")]
                                {
                                    Err("promptInput.voiceInput.error.transcribe")
                                }
                            } else if !platform::speech::authorize_api_upload() {
                                Err("promptInput.voiceInput.error.transcribe")
                            } else {
                                let req = codenomad_client::speech::TranscribeAudioRequest {
                                    audio: audio.bytes,
                                    mime_type: audio.mime_type,
                                    filename: Some(audio.filename),
                                    language: None,
                                    prompt: None,
                                };
                                let Some(outcome) = platform::reads::cancellable(
                                    &cancelled,
                                    codenomad_client::speech::transcribe_audio(
                                        &backend.expect("checked above"),
                                        req,
                                    ),
                                )
                                .await
                                else {
                                    return;
                                };
                                match outcome {
                                    Ok(resp) => Ok(resp.text),
                                    Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                                }
                            };
                            if tx.send(res).await.is_ok() {
                                wake();
                            }
                        });
                    }
                }
                Err(platform::speech::CaptureError::Empty) => {
                    self.test_input_error = Some("settings.speech.testInput.empty");
                }
                Err(platform::speech::CaptureError::PermissionDenied) => {
                    self.test_input_error = Some(permission_error_key());
                }
                Err(_) => {
                    self.test_input_error = Some("promptInput.voiceInput.error.transcribe");
                }
            }
            changed = true;
        }
        let mut transcribe_done: Option<Option<Result<String, &'static str>>> = None;
        if let TestInputPhase::Transcribing { replies, .. } = &self.test_input {
            match replies.try_recv() {
                Ok(res) => transcribe_done = Some(Some(res)),
                Err(codenomad_client::TryRecvError::Closed) => transcribe_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(done) = transcribe_done {
            self.test_input = TestInputPhase::Idle;
            match done {
                Some(Ok(text)) if !text.trim().is_empty() => {
                    self.test_input_result = Some(text.trim().to_owned());
                    self.test_input_error = None;
                }
                Some(Ok(_)) => {
                    self.test_input_error = Some("settings.speech.testInput.empty");
                }
                Some(Err(err)) => {
                    self.test_input_error = Some(err);
                }
                None => {}
            }
            changed = true;
        }

        let mut synth_done: Option<
            Option<
                Result<
                    codenomad_client::speech::SynthesizedAudio,
                    codenomad_client::speech::SpeechApiError,
                >,
            >,
        > = None;
        if let TestPlaybackPhase::Generating { replies, .. } = &self.test_playback {
            match replies.try_recv() {
                Ok(res) => synth_done = Some(Some(res)),
                Err(codenomad_client::TryRecvError::Closed) => synth_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(done) = synth_done {
            self.test_playback = TestPlaybackPhase::Idle;
            match done {
                Some(Ok(audio)) => {
                    match platform::speech::play_audio(audio.bytes, audio.mime_type, wake.clone()) {
                        Ok(handle) => self.test_playback = TestPlaybackPhase::Playing(handle),
                        Err(()) => {
                            self.test_playback_error =
                                Some("messageItem.actions.speak.error.generate");
                        }
                    }
                }
                Some(Err(_)) => {
                    self.test_playback_error = Some("messageItem.actions.speak.error.generate");
                }
                None => {}
            }
            changed = true;
        }
        let mut playback_done: Option<Option<platform::speech::PlaybackOutcome>> = None;
        if let TestPlaybackPhase::Playing(handle) = &self.test_playback {
            match handle.done.try_recv() {
                Ok(outcome) => playback_done = Some(Some(outcome)),
                Err(codenomad_client::TryRecvError::Closed) => playback_done = Some(None),
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if let Some(outcome) = playback_done {
            self.test_playback = TestPlaybackPhase::Idle;
            if outcome == Some(platform::speech::PlaybackOutcome::Failed) {
                self.test_playback_error = Some("messageItem.actions.speak.error.generate");
            }
            changed = true;
        }

        changed
    }

    pub fn cancel_overlays(&mut self) -> bool {
        if self.open_picker.take().is_some() {
            return true;
        }
        self.info_open.take().is_some()
    }

    fn cancel_cap_flight(&mut self) {
        if self.cap_flight.take().is_some() && self.cap_state == CapState::Loading {
            self.cap_state = if self.cached_caps.is_some() {
                CapState::Loaded
            } else {
                CapState::Idle
            };
        }
    }

    pub(super) fn cap_state(&self) -> CapState {
        self.cap_state
    }

    pub(super) fn cap_failed(&self) -> bool {
        self.cap_error
    }

    pub(super) fn loaded_capabilities(&self) -> Option<&SpeechCapabilities> {
        self.cached_caps.as_ref()
    }

    pub(super) fn separate_supported(&self) -> bool {
        // Keep `separateProviders` editable when capabilities are absent/unsupported (404/501)
        // so `config.server.speech` stays configurable; preserve last valid capabilities on error.
        self.cached_caps
            .as_ref()
            .is_none_or(|caps| caps.supports_separate_providers)
    }

    pub(super) fn capabilities_voice(&self) -> Option<&str> {
        self.loaded_capabilities()
            .map(|c| c.tts_voice.as_str())
            .filter(|v| !js_trim(v).is_empty())
    }

    pub(super) fn request_retry(&mut self, prefs: &mut Preferences) {
        prefs.speech.clear_error();
        prefs.refresh_speech_server();
        self.cap_error = false;
        self.cancel_cap_flight();
        self.cap_reload_epoch = self.cap_reload_epoch.wrapping_add(1);
        bump_capabilities_change_epoch();
        self.cap_seen_key = None;
        if self.cap_state == CapState::Unsupported {
            self.cap_state = CapState::Idle;
        }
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
        if !active {
            if !matches!(self.test_input, TestInputPhase::Idle)
                || !matches!(self.test_playback, TestPlaybackPhase::Idle)
            {
                self.stop_test_input();
                self.stop_test_playback();
                changed = true;
            }
        } else {
            changed |= self.poll_tests(prefs, wake);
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

        let writes_changed = prefs.poll_speech_writes();
        changed |= writes_changed;

        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let vc_saved = normalize_voice_conversation_config(prefs.saved(Owner::Server));
        let saved_gen = prefs.speech.saved_generation();
        if saved_gen != self.seen_saved_generation {
            self.seen_saved_generation = saved_gen;
            let voice = self.capabilities_voice().map(str::to_owned);
            if let Some(submitted) = self.submitted.take() {
                self.drafts
                    .reconcile_confirmed_save(&submitted, &saved, voice.as_deref());
            } else {
                self.drafts.sync_unedited(&saved, voice.as_deref());
            }
            self.conversation.sync_config(&vc_saved, true);
            if self.cap_state != CapState::Unsupported {
                self.cap_reload_epoch = self.cap_reload_epoch.wrapping_add(1);
                bump_capabilities_change_epoch();
                self.cap_seen_key = None;
            }
            changed = true;
        } else {
            if !prefs.speech.saving() && prefs.speech.failed {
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
                self.drafts.sync_unedited(&saved, voice.as_deref());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn poll_tests_recovers_from_closed_recording_transcribing_and_playback_channels() {
        let prefs = Preferences::default();
        let wake: Waker = Arc::new(|| {});
        let mut sp = Speech::default();

        // 1. Closed capture events channel resets Recording -> Idle with transcribe error.
        let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
        let handle = platform::speech::start_capture(
            platform::speech::HEX_PCM_RATE,
            platform::speech::HEX_MAX_PCM_BYTES,
            wake.clone(),
        )
        .expect("deferred capture handle");
        sp.test_input = TestInputPhase::Recording {
            started: true,
            use_hex: true,
            handle,
        };
        drop(event_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert_eq!(
            sp.test_input_error,
            Some("promptInput.voiceInput.error.transcribe")
        );

        // 2. Closed transcription reply channel resets Transcribing -> Idle (no stuck disabled button).
        let (cancel_tx, _cancel_rx) = bounded(1);
        let (reply_tx, reply_rx) = bounded(1);
        sp.test_input = TestInputPhase::Transcribing {
            cancel: cancel_tx,
            replies: reply_rx,
        };
        drop(reply_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));

        // 3. Closed TTS synthesis reply channel resets Generating -> Idle.
        let (cancel_tx, _cancel_rx) = bounded(1);
        let (synth_tx, synth_rx) = bounded(1);
        sp.test_playback = TestPlaybackPhase::Generating {
            cancel: cancel_tx,
            replies: synth_rx,
        };
        drop(synth_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_playback, TestPlaybackPhase::Idle));
    }

    #[test]
    fn permission_error_key_uses_macos_specific_copy_only_on_macos() {
        let expected = if cfg!(target_os = "macos") {
            "promptInput.voiceInput.error.permissionDenied"
        } else {
            "promptInput.voiceInput.error.permission"
        };
        assert_eq!(permission_error_key(), expected);
    }

    #[test]
    fn poll_tests_processes_buffered_finished_and_permission_denied_before_closed_channel() {
        let prefs = Preferences::default();
        let wake: Waker = Arc::new(|| {});
        let mut sp = Speech::default();

        // 1. Buffered Started + Finished(Err(PermissionDenied)) followed immediately by sender drop
        // must surface the permission error, never discard it for generic closed-channel recovery.
        {
            let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
            let handle = platform::speech::start_capture(
                platform::speech::HEX_PCM_RATE,
                platform::speech::HEX_MAX_PCM_BYTES,
                wake.clone(),
            )
            .expect("deferred capture handle");
            sp.test_input = TestInputPhase::Recording {
                started: false,
                use_hex: true,
                handle,
            };
            event_tx
                .try_send(platform::speech::CaptureEvent::Started)
                .unwrap();
            event_tx
                .try_send(platform::speech::CaptureEvent::Finished(Err(
                    platform::speech::CaptureError::PermissionDenied,
                )))
                .unwrap();
            drop(event_tx);
            assert!(sp.poll_tests(&prefs, &wake));
            assert!(matches!(sp.test_input, TestInputPhase::Idle));
            assert_eq!(sp.test_input_error, Some(permission_error_key()));
        }

        // 2. Buffered Finished(Err(Empty)) followed immediately by sender drop must report empty.
        {
            let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
            let handle = platform::speech::start_capture(
                platform::speech::HEX_PCM_RATE,
                platform::speech::HEX_MAX_PCM_BYTES,
                wake.clone(),
            )
            .expect("deferred capture handle");
            sp.test_input = TestInputPhase::Recording {
                started: true,
                use_hex: true,
                handle,
            };
            event_tx
                .try_send(platform::speech::CaptureEvent::Finished(Err(
                    platform::speech::CaptureError::Empty,
                )))
                .unwrap();
            drop(event_tx);
            assert!(sp.poll_tests(&prefs, &wake));
            assert!(matches!(sp.test_input, TestInputPhase::Idle));
            assert_eq!(sp.test_input_error, Some("settings.speech.testInput.empty"));
        }

        // 3. Buffered transcription result followed immediately by sender drop must be delivered.
        let (cancel_tx, _cancel_rx) = bounded(1);
        let (reply_tx, reply_rx) = bounded(1);
        sp.test_input = TestInputPhase::Transcribing {
            cancel: cancel_tx,
            replies: reply_rx,
        };
        reply_tx.try_send(Ok("hello world".into())).unwrap();
        drop(reply_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert_eq!(sp.test_input_result.as_deref(), Some("hello world"));
        assert_eq!(sp.test_input_error, None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn engine_switch_stops_test_only_on_real_change_and_inactivation_stops_all_tests() {
        let mut prefs = Preferences::default();
        let wake: Waker = Arc::new(|| {});
        let mut sp = Speech::default();
        sp.device.loaded = true;
        sp.device.engine = device::DeviceEngine::Api;
        sp.device.hex_ready = false;

        let (_mic, _event_tx, stop_rx) = platform::speech::capture::mock_deferred_capture();
        let handle = platform::speech::start_capture(
            platform::speech::API_PCM_RATE,
            platform::speech::API_MAX_PCM_BYTES,
            wake.clone(),
        )
        .expect("deferred capture handle");
        sp.test_input = TestInputPhase::Recording {
            started: true,
            use_hex: false,
            handle,
        };

        // Re-selecting the already active engine or selecting unready Hex must NOT stop the test.
        assert!(!sp.stop_test_for_engine_change(device::DeviceEngine::Api));
        assert!(matches!(sp.test_input, TestInputPhase::Recording { .. }));
        assert!(stop_rx.try_recv().is_err());

        assert!(!sp.stop_test_for_engine_change(device::DeviceEngine::Hex));
        assert!(matches!(sp.test_input, TestInputPhase::Recording { .. }));
        assert!(stop_rx.try_recv().is_err());

        // Switching to a ready, different engine stops the active test recording.
        sp.device.hex_ready = true;
        assert!(sp.stop_test_for_engine_change(device::DeviceEngine::Hex));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert_eq!(stop_rx.try_recv().ok(), Some(false));

        // Navigating away from the Voice section (active = false) stops active input & playback tests.
        drop(_mic);
        let (_mic, _event_tx, stop_rx) = platform::speech::capture::mock_deferred_capture();
        let handle = platform::speech::start_capture(
            platform::speech::API_PCM_RATE,
            platform::speech::API_MAX_PCM_BYTES,
            wake.clone(),
        )
        .expect("deferred capture handle");
        sp.test_input = TestInputPhase::Recording {
            started: true,
            use_hex: false,
            handle,
        };
        let (play_cancel_tx, play_cancel_rx) = bounded(1);
        let (_synth_tx, synth_rx) = bounded(1);
        sp.test_playback = TestPlaybackPhase::Generating {
            cancel: play_cancel_tx,
            replies: synth_rx,
        };

        assert!(sp.poll(&mut prefs, &wake, false));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert!(matches!(sp.test_playback, TestPlaybackPhase::Idle));
        assert_eq!(stop_rx.try_recv().ok(), Some(false));
        assert!(play_cancel_rx.is_closed());
    }
}
