//! Composer dictation / voice input driven by `/api/speech/capabilities`,
//! real microphone capture, and API or local Hex transcription.
mod guard;
mod view;

pub(crate) use view::{button, error_notice, mode_items};

use std::rc::Rc;

use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::speech::{SpeechCapabilities, SpeechCapabilitiesOutcome, read_speech_capabilities},
    speech::{SpeechApiError, TranscribeAudioRequest, transcribe_audio},
};
use guard::{DictationScope, DraftSnapshot};
use rune::{El, Tx};
use rune_theme_codenomad::composer as theme_composer;

use crate::{
    State,
    platform::{
        self,
        speech::{CaptureError, CaptureEvent, CaptureHandle, RecordedAudio},
    },
    screen,
    strings::t,
};

enum CapState {
    Idle,
    Loading,
    Loaded(Box<SpeechCapabilities>),
    Unsupported,
    Error,
}

impl Default for CapState {
    fn default() -> Self {
        Self::Idle
    }
}

struct PendingCap {
    key: (String, String),
    _cancel: Sender<()>,
    replies: Receiver<SpeechCapabilitiesOutcome>,
}

struct RecoveredTranscript {
    occurrence: Rc<()>,
    scope: DictationScope,
    text: String,
}

struct PendingTranscription {
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    cancel: Sender<()>,
    replies: Receiver<Result<String, &'static str>>,
}

enum DictationState {
    Idle,
    Recording {
        occurrence: Rc<()>,
        scope: DictationScope,
        draft_snapshot: DraftSnapshot,
        started: bool,
        finishing: bool,
        use_hex: bool,
        handle: CaptureHandle,
    },
    Transcribing(PendingTranscription),
}

impl Default for DictationState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Dictation,
    Conversation,
}

impl Default for Mode {
    fn default() -> Self {
        Self::Off
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceHold {
    Pointer,
    Key(theme_composer::VoiceHoldKey),
}

#[derive(Default)]
pub(crate) struct Voice {
    pub(crate) mode: Mode,
    backend_key: Option<(String, String)>,
    capabilities_epoch: u64,
    state: CapState,
    read: Option<PendingCap>,
    /// Settings changed the capabilities: re-read them while the current ones stay usable.
    refresh: bool,
    dictation: DictationState,
    hold: Option<VoiceHold>,
    recovered: Option<RecoveredTranscript>,
    error_key: Option<&'static str>,
    error_occurrence: Rc<()>,
}

impl Voice {
    fn set_error(&mut self, key: Option<&'static str>) {
        self.error_key = key;
        self.error_occurrence = Rc::new(());
    }

    fn clear_error_for(&mut self, occurrence: &Rc<()>) {
        if Rc::ptr_eq(&self.error_occurrence, occurrence) {
            self.error_key = None;
        }
    }

    pub(crate) fn dictation_occurrence(&self) -> Option<Rc<()>> {
        match &self.dictation {
            DictationState::Idle => None,
            DictationState::Recording { occurrence, .. } => Some(Rc::clone(occurrence)),
            DictationState::Transcribing(pending) => Some(Rc::clone(&pending.occurrence)),
        }
    }

    pub(crate) fn is_dictation_occurrence(&self, occurrence: &Rc<()>) -> bool {
        self.dictation_occurrence()
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, occurrence))
    }

    pub(crate) fn cancel_dictation_for(&mut self, occurrence: &Rc<()>) -> bool {
        self.is_dictation_occurrence(occurrence) && self.cancel_dictation()
    }

    pub(crate) fn reset(&mut self) {
        self.cancel_dictation();
        self.recovered = None;
        self.backend_key = None;
        self.capabilities_epoch = 0;
        self.state = CapState::Idle;
        self.read = None;
        self.refresh = false;
        self.set_error(None);
    }

    #[cfg(test)]
    pub(crate) fn capabilities_read_pending(&self) -> bool {
        self.read.is_some()
    }

    pub(crate) fn cancel_dictation(&mut self) -> bool {
        self.hold = None;
        match std::mem::replace(&mut self.dictation, DictationState::Idle) {
            DictationState::Idle => false,
            DictationState::Recording { mut handle, .. } => {
                handle.cancel();
                true
            }
            DictationState::Transcribing(pending) => {
                pending.cancel.close();
                true
            }
        }
    }

    pub(crate) fn is_recording(&self) -> bool {
        matches!(
            self.dictation,
            DictationState::Recording {
                finishing: false,
                ..
            }
        )
    }

    pub(crate) fn is_transcribing(&self) -> bool {
        matches!(
            self.dictation,
            DictationState::Recording {
                finishing: true,
                ..
            } | DictationState::Transcribing(_)
        )
    }

    #[cfg(test)]
    pub(crate) fn fixture_capabilities(&mut self, caps: SpeechCapabilities) {
        self.read = None;
        self.state = CapState::Loaded(Box::new(caps));
    }

    #[cfg(test)]
    pub(crate) fn fixture_capabilities_for_backend(
        &mut self,
        backend: &crate::backend::Backend,
        caps: SpeechCapabilities,
    ) {
        self.backend_key = Some((backend.base.clone(), backend.client_id.clone()));
        self.capabilities_epoch = 0;
        self.fixture_capabilities(caps);
    }
}

#[cfg(test)]
pub(super) fn fixture_transcribing(
    s: &mut State,
    replies: Receiver<Result<String, &'static str>>,
) -> Receiver<()> {
    let (cancel, cancelled) = bounded(1);
    let scope = DictationScope::capture(s);
    let draft_snapshot = DraftSnapshot::capture(s);
    s.composer.voice.dictation = DictationState::Transcribing(PendingTranscription {
        occurrence: Rc::new(()),
        scope,
        draft_snapshot,
        cancel,
        replies,
    });
    cancelled
}

fn backend_identity(s: &State) -> Option<(String, String)> {
    let backend = s.composer.picker.backend()?;
    Some((backend.base.clone(), backend.client_id.clone()))
}

pub(super) fn capabilities_failed(s: &State) -> bool {
    matches!(
        s.composer.voice.state,
        CapState::Error | CapState::Unsupported
    )
}

pub(crate) fn loaded_capabilities(s: &State) -> Option<&SpeechCapabilities> {
    match &s.composer.voice.state {
        CapState::Loaded(caps) => Some(caps),
        _ => None,
    }
}

pub(crate) fn tts_available(s: &State) -> bool {
    if !platform::speech::playback_available() {
        return false;
    }
    let CapState::Loaded(caps) = &s.composer.voice.state else {
        return false;
    };
    if !(caps.available && caps.supports_tts && caps.tts_configured) {
        return false;
    }
    codenomad_client::settings::speech::speech_playback_support(
        crate::settings::speech_playback_mode(s),
        crate::settings::speech_tts_format(s),
        caps,
    ) == codenomad_client::settings::speech::SpeechPlaybackSupport::Available
}

#[cfg(target_arch = "wasm32")]
fn secure_context() -> bool {
    web_sys::window().is_some_and(|w| w.is_secure_context())
}

#[cfg(not(target_arch = "wasm32"))]
fn secure_context() -> bool {
    true
}

/// Honest unavailability reason matching `usePromptVoiceInput.ts` order.
/// Returns `None` when dictation is ready to start (or already active).
/// When local Hex is selected (or the preference file cannot be read), this NEVER
/// falls through to the cloud API route.
pub(crate) fn unavailable_reason(s: &State) -> Option<&'static str> {
    if !crate::settings::show_prompt_voice_input(s) {
        return Some("voice.command.off");
    }
    if cfg!(mobile) {
        return Some(crate::platform::VOICE_UNAVAILABLE);
    }
    if recovered_transcript(s).is_some() {
        return Some("voice.command.pendingTranscription");
    }
    if s.composer.shell_mode || s.composer_editing_locked() {
        return Some("voice.command.composerUnavailable");
    }
    if s.no_session_composer_active() {
        return Some("voice.command.noSession");
    }
    if s.composer.live_voice.is_running() {
        return Some("voice.microphone.conversation");
    }
    match platform::speech::dictation_route() {
        platform::speech::DictationRoute::HexReady => {
            return if platform::speech::microphone_available() {
                None
            } else {
                Some("voice.command.device")
            };
        }
        platform::speech::DictationRoute::HexNotReady
        | platform::speech::DictationRoute::PreferenceUnavailable => {
            return Some("voice.command.setupDictation");
        }
        platform::speech::DictationRoute::Api => {}
    }
    match &s.composer.voice.state {
        CapState::Idle | CapState::Loading => Some(if s.composer.picker.backend().is_some() {
            "voice.command.loading"
        } else {
            "voice.command.setupDictation"
        }),
        CapState::Error => Some("voice.command.capabilitiesError"),
        CapState::Unsupported => Some("voice.command.setupDictation"),
        CapState::Loaded(caps) => {
            if !caps.available || !caps.stt_configured || !caps.supports_stt {
                Some("voice.command.setupDictation")
            } else if !secure_context() {
                Some("voice.command.secureContext")
            } else if !platform::speech::microphone_available() {
                Some("voice.command.device")
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn unavailable_reason_key(s: &State) -> &'static str {
    unavailable_reason(s).unwrap_or("")
}

pub(crate) fn recovered_transcript(s: &State) -> Option<&str> {
    let current = DictationScope::capture(s);
    s.composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())
        .map(|saved| saved.text.as_str())
}

#[cfg(test)]
pub(crate) fn recovered_occurrence(s: &State) -> Option<Rc<()>> {
    let current = DictationScope::capture(s);
    s.composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())
        .map(|saved| Rc::clone(&saved.occurrence))
}

fn try_insert_transcript(s: &mut State, text: &str, tx: &mut Tx) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if !super::can_insert_text(s) {
        return false;
    }
    super::recall::clear_recalled(s);
    s.draft.undo_group(|edit| {
        let (start, end) = edit.range();
        let prefix_space = start > 0
            && edit
                .text
                .get(..start)
                .and_then(|s| s.chars().next_back())
                .is_some_and(|ch| !ch.is_whitespace());
        let suffix_space = edit
            .text
            .get(end..)
            .and_then(|s| s.chars().next())
            .is_some_and(|ch| !ch.is_whitespace());
        let mut insert = String::with_capacity(trimmed.len() + 2);
        if prefix_space {
            insert.push(' ');
        }
        insert.push_str(trimmed);
        if suffix_space {
            insert.push(' ');
        }
        edit.insert(&insert);
    });
    super::view::changed(s, tx);
    tx.focus("composer", false);
    true
}

pub(crate) fn insert_recovered_transcript_for(
    s: &mut State,
    tx: &mut Tx,
    occurrence: Option<&Rc<()>>,
) {
    if !super::can_insert_text(s) {
        return;
    }
    let current = DictationScope::capture(s);
    if occurrence.is_some_and(|occ| {
        !s.composer
            .voice
            .recovered
            .as_ref()
            .is_some_and(|saved| Rc::ptr_eq(&saved.occurrence, occ))
    }) {
        return;
    }
    let Some(saved) = s.composer.voice.recovered.take() else {
        return;
    };
    if !saved.scope.matches(&current) {
        return;
    }
    if !try_insert_transcript(s, &saved.text, tx) {
        s.composer.voice.recovered = Some(saved);
        return;
    }
    tx.instant();
}

pub(crate) fn insert_recovered_transcript(s: &mut State, tx: &mut Tx) {
    insert_recovered_transcript_for(s, tx, None);
}

pub(crate) fn discard_recovered_transcript_for(
    s: &mut State,
    tx: &mut Tx,
    occurrence: Option<&Rc<()>>,
) {
    if occurrence.is_some_and(|occ| {
        !s.composer
            .voice
            .recovered
            .as_ref()
            .is_some_and(|saved| Rc::ptr_eq(&saved.occurrence, occ))
    }) {
        return;
    }
    if s.composer.voice.recovered.take().is_some() {
        if !s.composer_editing_locked() {
            tx.focus("composer", false);
        }
        tx.instant();
    }
}

pub(crate) fn discard_recovered_transcript(s: &mut State, tx: &mut Tx) {
    discard_recovered_transcript_for(s, tx, None);
}

pub(crate) fn recovery_banner(s: &State) -> Option<El> {
    let current = DictationScope::capture(s);
    let saved = s
        .composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())?;
    let preview: String = saved.text.chars().take(200).collect();
    let can_insert = super::can_insert_text(s);
    let insert_help = (!can_insert).then(|| t("voice.command.composerUnavailable"));
    let insert_occ = Rc::clone(&saved.occurrence);
    let discard_occ = Rc::clone(&saved.occurrence);
    Some(theme_composer::dictation_recovery_banner(
        t("promptInput.voiceInput.recovery.saved"),
        &preview,
        t("promptInput.voiceInput.recovery.insert"),
        insert_help,
        can_insert,
        t("promptInput.voiceInput.recovery.discard"),
        screen::action_tx(&s.input_scope, move |s, tx| {
            insert_recovered_transcript_for(s, tx, Some(&insert_occ));
        }),
        screen::action_tx(&s.input_scope, move |s, tx| {
            discard_recovered_transcript_for(s, tx, Some(&discard_occ));
        }),
    ))
}

fn begin_transcription(
    s: &mut State,
    occurrence: Rc<()>,
    scope: DictationScope,
    draft_snapshot: DraftSnapshot,
    audio: RecordedAudio,
    use_hex: bool,
) {
    let backend = s.composer.picker.backend().cloned();
    if use_hex && !audio.canonical_wav {
        s.composer
            .voice
            .set_error(Some("promptInput.voiceInput.error.transcribe"));
        return;
    }
    if !use_hex && backend.is_none() {
        s.composer
            .voice
            .set_error(Some("promptInput.voiceInput.error.transcribe"));
        return;
    }
    let (cancel, cancelled) = bounded(1);
    let (done, replies) = bounded(1);
    s.composer.voice.dictation = DictationState::Transcribing(PendingTranscription {
        occurrence,
        scope,
        draft_snapshot,
        cancel,
        replies,
    });
    let wake = s.wake.clone();

    platform::spawn(async move {
        let result: Result<String, &'static str> = if use_hex {
            #[cfg(not(target_arch = "wasm32"))]
            {
                match platform::speech::hex::transcribe_wav(audio.bytes, &cancelled).await {
                    Ok(text) => Ok(text),
                    Err(platform::speech::hex::HexError::Cancelled) => return,
                    Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                Err("promptInput.voiceInput.error.transcribe")
            }
        } else {
            // Re-verify fresh desktop choice.json right before uploading audio to the cloud API.
            if !platform::speech::authorize_api_upload() {
                Err("promptInput.voiceInput.error.transcribe")
            } else {
                let backend = backend.expect("checked above");
                let req = TranscribeAudioRequest {
                    audio: audio.bytes,
                    mime_type: audio.mime_type,
                    filename: Some(audio.filename),
                    language: None,
                    prompt: None,
                };
                let Some(outcome) =
                    platform::reads::cancellable(&cancelled, transcribe_audio(&backend, req)).await
                else {
                    return;
                };
                match outcome {
                    Ok(resp) => Ok(resp.text),
                    Err(SpeechApiError::NotConfigured | SpeechApiError::Unsupported) => {
                        Err("voice.command.setupDictation")
                    }
                    Err(_) => Err("promptInput.voiceInput.error.transcribe"),
                }
            }
        };
        if done.send(result).await.is_ok() {
            wake();
        }
    });
}

fn start_recording(s: &mut State) -> bool {
    if s.composer.voice.is_recording()
        || s.composer.voice.is_transcribing()
        || unavailable_reason(s).is_some()
    {
        return false;
    }
    let use_hex = match platform::speech::dictation_route() {
        platform::speech::DictationRoute::HexReady => true,
        platform::speech::DictationRoute::Api => false,
        platform::speech::DictationRoute::HexNotReady
        | platform::speech::DictationRoute::PreferenceUnavailable => return false,
    };
    s.composer.voice.set_error(None);
    // Mirror Legacy `microphoneBlocksPlayback`: stop any active TTS before claiming the mic.
    crate::chat::speech::stop(s);
    let (sample_rate, max_pcm_bytes) = if use_hex {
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
    match platform::speech::start_capture(sample_rate, max_pcm_bytes, s.wake.clone()) {
        Ok(handle) => {
            let scope = DictationScope::capture(s);
            let draft_snapshot = DraftSnapshot::capture(s);
            s.composer.voice.dictation = DictationState::Recording {
                occurrence: Rc::new(()),
                scope,
                draft_snapshot,
                started: false,
                finishing: false,
                use_hex,
                handle,
            };
            true
        }
        Err(CaptureError::PermissionDenied) => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.permission"));
            false
        }
        Err(_) => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.transcribe"));
            false
        }
    }
}

fn drain_capture_events(s: &mut State, current_scope: &DictationScope) -> bool {
    let mut changed = false;
    let mut finished_capture = None;
    let mut recording_closed = false;
    let dictation_mode = s.composer.voice.mode == Mode::Dictation;
    if let DictationState::Recording {
        scope,
        started,
        handle,
        ..
    } = &mut s.composer.voice.dictation
    {
        if !scope.matches(current_scope) || !dictation_mode {
            recording_closed = true;
        } else {
            while let Ok(ev) = handle.events.try_recv() {
                match ev {
                    CaptureEvent::Started => {
                        *started = true;
                        changed = true;
                    }
                    CaptureEvent::Finished(res) => {
                        finished_capture = Some(res);
                        break;
                    }
                }
            }
            if finished_capture.is_none() && handle.events.is_closed() {
                recording_closed = true;
            }
        }
    }
    if recording_closed {
        changed |= s.composer.voice.cancel_dictation();
    } else if let Some(result) = finished_capture
        && let DictationState::Recording {
            occurrence,
            scope,
            draft_snapshot,
            use_hex,
            ..
        } = std::mem::take(&mut s.composer.voice.dictation)
    {
        s.composer.voice.hold = None;
        match result {
            Ok(audio) => begin_transcription(s, occurrence, scope, draft_snapshot, audio, use_hex),
            Err(CaptureError::PermissionDenied) => {
                s.composer
                    .voice
                    .set_error(Some("promptInput.voiceInput.error.permission"));
            }
            Err(CaptureError::Empty) => {}
            Err(_) => {
                s.composer
                    .voice
                    .set_error(Some("promptInput.voiceInput.error.transcribe"));
            }
        }
        changed = true;
    }
    changed
}

fn finish_recording(s: &mut State) {
    let current_scope = DictationScope::capture(s);
    drain_capture_events(s, &current_scope);
    let cancel_before_start = match &mut s.composer.voice.dictation {
        DictationState::Recording {
            started: true,
            finishing,
            handle,
            ..
        } => {
            *finishing = true;
            handle.finish();
            false
        }
        DictationState::Recording { started: false, .. } => true,
        DictationState::Idle | DictationState::Transcribing(_) => false,
    };
    if cancel_before_start {
        s.composer.voice.cancel_dictation();
    }
}

fn handle_hold(
    s: &mut State,
    event: theme_composer::VoiceHoldEvent,
    bound: &std::cell::RefCell<Option<Rc<()>>>,
    recording_button: bool,
) -> bool {
    let matches_bound = |s: &State| {
        bound
            .borrow()
            .as_ref()
            .is_some_and(|occ| s.composer.voice.is_dictation_occurrence(occ))
    };
    match event {
        theme_composer::VoiceHoldEvent::PointerDown => {
            if recording_button || s.composer.voice.hold.is_some() {
                return false;
            }
            if start_recording(s) {
                s.composer.voice.hold = Some(VoiceHold::Pointer);
                *bound.borrow_mut() = s.composer.voice.dictation_occurrence();
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::PointerUp { cancelled } => {
            if !matches_bound(s) || s.composer.voice.hold != Some(VoiceHold::Pointer) {
                return false;
            }
            *bound.borrow_mut() = None;
            s.composer.voice.hold = None;
            if !s.composer.voice.is_recording() {
                return false;
            }
            if cancelled {
                s.composer.voice.cancel_dictation();
            } else {
                finish_recording(s);
            }
            true
        }
        theme_composer::VoiceHoldEvent::KeyDown(key) => {
            if recording_button || s.composer.voice.hold.is_some() {
                return false;
            }
            if start_recording(s) {
                s.composer.voice.hold = Some(VoiceHold::Key(key));
                *bound.borrow_mut() = s.composer.voice.dictation_occurrence();
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::KeyUp(key) => {
            if !matches_bound(s) || s.composer.voice.hold != Some(VoiceHold::Key(key)) {
                return false;
            }
            *bound.borrow_mut() = None;
            s.composer.voice.hold = None;
            if !s.composer.voice.is_recording() {
                return false;
            }
            finish_recording(s);
            true
        }
        theme_composer::VoiceHoldEvent::Blur => {
            if matches_bound(s) && matches!(s.composer.voice.hold, Some(VoiceHold::Key(_))) {
                *bound.borrow_mut() = None;
                s.composer.voice.hold = None;
                if s.composer.voice.is_recording() {
                    s.composer.voice.cancel_dictation();
                }
                return true;
            }
            false
        }
        theme_composer::VoiceHoldEvent::Escape => {
            if matches_bound(s) && s.composer.voice.is_recording() {
                *bound.borrow_mut() = None;
                s.composer.voice.cancel_dictation();
                return true;
            }
            false
        }
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let current = backend_identity(s);
    let epoch = crate::settings::voice_capabilities_change_epoch(s);
    if s.composer.voice.backend_key != current {
        let _ = s.composer.voice.cancel_dictation();
        s.composer.voice.recovered = None;
        s.composer.voice.backend_key = current.clone();
        s.composer.voice.capabilities_epoch = epoch;
        s.composer.voice.read = None;
        s.composer.voice.refresh = false;
        s.composer.voice.state = CapState::Idle;
        s.composer.voice.set_error(None);
        changed = true;
    } else if s.composer.voice.capabilities_epoch != epoch {
        // Keep the current capabilities until the re-read answers, so replies finishing
        // meanwhile are still spoken; a re-read for an unrelated server changes nothing.
        s.composer.voice.capabilities_epoch = epoch;
        s.composer.voice.read = None;
        s.composer.voice.refresh = true;
        changed = true;
    }

    if let Some(pending) = &s.composer.voice.read {
        let outcome = match pending.replies.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Closed) => Some(SpeechCapabilitiesOutcome::Failed),
            Err(TryRecvError::Empty) => None,
        };
        if let Some(outcome) = outcome {
            let matches = s.composer.voice.backend_key.as_ref() == Some(&pending.key);
            s.composer.voice.read = None;
            if matches {
                match outcome {
                    SpeechCapabilitiesOutcome::Loaded(caps) => {
                        s.composer.voice.state = CapState::Loaded(caps);
                    }
                    SpeechCapabilitiesOutcome::Unsupported => {
                        s.composer.voice.state = CapState::Unsupported;
                    }
                    // A failed re-read keeps this server's last valid capabilities, as Settings does.
                    SpeechCapabilitiesOutcome::Failed
                        if matches!(s.composer.voice.state, CapState::Loaded(_)) => {}
                    SpeechCapabilitiesOutcome::Failed => {
                        s.composer.voice.state = CapState::Error;
                    }
                }
            }
            changed = true;
        }
    }

    if (s.composer.voice.refresh || matches!(s.composer.voice.state, CapState::Idle))
        && s.composer.voice.read.is_none()
        && let Some(key) = current
        && let Some(backend) = s.composer.picker.backend().cloned()
    {
        platform::speech::invalidate_dictation_route_cache(Some(s.wake.clone()));
        let (cancel, cancelled) = bounded(1);
        let (done, replies) = bounded(1);
        s.composer.voice.refresh = false;
        if matches!(s.composer.voice.state, CapState::Idle) {
            s.composer.voice.state = CapState::Loading;
        }
        s.composer.voice.read = Some(PendingCap {
            key,
            _cancel: cancel,
            replies,
        });
        let reads = s.reads.clone();
        let wake = s.wake.clone();
        platform::spawn(async move {
            let Some(_slot) = reads.background(&cancelled).await else {
                return;
            };
            let Some(outcome) =
                platform::reads::cancellable(&cancelled, read_speech_capabilities(&backend)).await
            else {
                return;
            };
            if done.send(outcome).await.is_ok() {
                wake();
            }
        });
        changed = true;
    }

    // Cancel active recording if composer becomes locked, shell mode activates, or session scope changes.
    // Keep in-flight transcription alive within the same session scope so the completed transcript
    // can be retained in the recovery buffer instead of silently lost.
    let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
    let current_scope = DictationScope::capture(s);
    if s.composer
        .voice
        .recovered
        .as_ref()
        .is_some_and(|saved| !saved.scope.matches(&current_scope))
    {
        s.composer.voice.recovered = None;
        changed = true;
    }
    let composer_blocked =
        s.screen.is_launcher() || s.composer.shell_mode || s.composer_editing_locked();
    if composer_blocked && s.composer.voice.is_recording() {
        changed |= s.composer.voice.cancel_dictation();
    }

    changed |= drain_capture_events(s, &current_scope);

    let mut completed_transcription: Option<Result<String, &'static str>> = None;
    let mut transcription_stale = false;
    if let DictationState::Transcribing(pending) = &s.composer.voice.dictation {
        if !pending.scope.matches(&current_scope) || s.composer.voice.mode != Mode::Dictation {
            transcription_stale = true;
        } else {
            match pending.replies.try_recv() {
                Ok(result) => completed_transcription = Some(result),
                Err(TryRecvError::Closed) => transcription_stale = true,
                Err(TryRecvError::Empty) => {}
            }
        }
    }
    if transcription_stale {
        changed |= s.composer.voice.cancel_dictation();
    } else if let Some(result) = completed_transcription
        && let DictationState::Transcribing(pending) =
            std::mem::take(&mut s.composer.voice.dictation)
    {
        match result {
            Ok(text) => {
                s.composer.voice.set_error(None);
                let trimmed = text.trim();
                if !trimmed.is_empty()
                    && (!pending.draft_snapshot.matches(s, draft_epoch)
                        || !try_insert_transcript(s, trimmed, tx))
                {
                    s.composer.voice.recovered = Some(RecoveredTranscript {
                        occurrence: Rc::new(()),
                        scope: pending.scope,
                        text: trimmed.to_owned(),
                    });
                }
            }
            Err(err_key) => {
                s.composer.voice.set_error(Some(err_key));
            }
        }
        changed = true;
    }

    changed
}

pub(crate) fn handle_escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == rune::Mods::default()
        && event.key == rune::Key::Escape
        && (s.composer.voice.is_recording() || s.composer.voice.is_transcribing())
    {
        if !tx.key_repeat() {
            s.composer.voice.cancel_dictation();
        }
        return true;
    }
    false
}

pub(crate) fn dictation_opens_settings(reason_key: &str) -> bool {
    matches!(
        reason_key,
        "voice.command.off" | "voice.command.setupDictation" | "voice.command.capabilitiesError"
    )
}

#[cfg(test)]
pub(crate) fn hold_event_for_test(
    s: &mut State,
    event: theme_composer::VoiceHoldEvent,
    bound: &std::cell::RefCell<Option<Rc<()>>>,
    recording_button: bool,
) -> bool {
    handle_hold(s, event, bound, recording_button)
}

pub(super) fn select_mode(s: &mut State, requested: Mode) {
    let current = s.composer.voice.mode;
    match current {
        Mode::Conversation => {
            s.composer.live_voice.dismiss();
            if crate::chat::speech::is_conversation_mode(s) {
                s.transcript_display
                    .messages
                    .speech
                    .disable_conversation_mode();
            }
        }
        Mode::Dictation => {
            s.composer.voice.cancel_dictation();
            s.composer.voice.set_error(None);
        }
        Mode::Off => {}
    }
    s.composer.voice.mode = if current == requested {
        Mode::Off
    } else {
        requested
    };
}
