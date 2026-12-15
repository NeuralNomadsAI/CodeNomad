//! Live Voice Conversation controller & UI integration (Gemini Live / OpenAI Realtime),
//! plus Classic Conversation Mode composer controls, matching `use-live-voice-conversation.ts`,
//! `live-voice-session.ts`, `live-voice-agent.ts`, and `live-voice-conversation-window.tsx`.
use std::{
    collections::{HashSet, VecDeque},
    rc::{Rc, Weak},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    live_voice::{
        LIVE_VOICE_MAX_CALLS, LIVE_VOICE_OUTPUT_RATE, LiveVoiceClientMessage, LiveVoiceCloseReason,
        LiveVoiceContext, LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage, LiveVoiceSocket,
        LiveVoiceTool, LiveVoiceTranscriptRole,
    },
    settings::speech::{
        SpeechCapabilities, SpeechPlaybackSupport, VoiceConversationEngine,
        read_desktop_voice_conversation_engine, speech_playback_support,
    },
    speech::save_live_voice_consent,
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    catalogue,
    floating_window::{FloatingWindow, WindowDrag},
    live_voice::{self as theme_live, ClassicBarProps, ConsentProps, DockProps, TranscriptItem},
};
use serde_json::json;

use crate::{
    State,
    platform::{
        self,
        speech::{
            CaptureError,
            live_audio::{LiveAudioEvent, LiveAudioHandle, live_audio_available, start_live_audio},
        },
    },
    screen,
    strings::t,
};

const MAX_TRANSCRIPT_ROWS: usize = 96;
const MAX_ROW_CHARS: usize = 4096;
const MAX_INTERRUPTED_RESPONSES: usize = 256;

#[derive(Default)]
struct InterruptedResponses {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl InterruptedResponses {
    fn insert(&mut self, id: String) {
        if self.set.insert(id.clone()) {
            self.order.push_back(id);
            while self.order.len() > MAX_INTERRUPTED_RESPONSES {
                if let Some(evicted) = self.order.pop_front() {
                    self.set.remove(&evicted);
                }
            }
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.set.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveActivity {
    Listening,
    Thinking,
    Speaking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveStopReason {
    Stopped,
    Connection,
    Unconfigured,
    Busy,
    SetupTimeout,
    Idle,
    Duration,
    Limit,
    InvalidMessage,
    ProviderError,
    ProviderDisconnected,
    Revoked,
    Permission,
    Device,
    MicrophoneUnavailable,
}

impl LiveStopReason {
    fn from_close(reason: LiveVoiceCloseReason) -> Self {
        match reason {
            LiveVoiceCloseReason::Stopped => Self::Stopped,
            LiveVoiceCloseReason::Connection => Self::Connection,
            LiveVoiceCloseReason::Unconfigured => Self::Unconfigured,
            LiveVoiceCloseReason::Busy => Self::Busy,
            LiveVoiceCloseReason::SetupTimeout => Self::SetupTimeout,
            LiveVoiceCloseReason::Idle => Self::Idle,
            LiveVoiceCloseReason::Duration => Self::Duration,
            LiveVoiceCloseReason::Limit => Self::Limit,
            LiveVoiceCloseReason::InvalidMessage => Self::InvalidMessage,
            LiveVoiceCloseReason::ProviderError => Self::ProviderError,
            LiveVoiceCloseReason::ProviderDisconnected => Self::ProviderDisconnected,
            LiveVoiceCloseReason::Revoked => Self::Revoked,
        }
    }

    fn status_key(self) -> &'static str {
        match self {
            Self::Stopped => "voice.live.status.stopped",
            Self::Idle => "voice.live.status.idle",
            Self::Duration => "voice.live.status.duration",
            Self::Permission => "voice.live.status.permission",
            Self::Busy => "voice.live.status.busy",
            Self::Unconfigured => "voice.live.status.unconfigured",
            Self::Device => "voice.live.status.device",
            Self::Connection | Self::SetupTimeout | Self::ProviderDisconnected => {
                "voice.live.status.connection"
            }
            Self::MicrophoneUnavailable => "voice.microphone.unavailable",
            Self::Limit | Self::InvalidMessage | Self::ProviderError | Self::Revoked => {
                "voice.live.status.error"
            }
        }
    }

    fn is_error(self) -> bool {
        !matches!(self, Self::Stopped | Self::Idle | Self::Duration)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TranscriptRole {
    User,
    Assistant,
    Sent,
    Interrupted,
}

impl TranscriptRole {
    fn label_key(self) -> &'static str {
        match self {
            Self::User => "voice.live.transcript.user",
            Self::Assistant => "voice.live.transcript.assistant",
            Self::Sent => "voice.live.transcript.sent",
            Self::Interrupted => "voice.live.transcript.interrupted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TranscriptRow {
    pub(crate) id: u64,
    pub(crate) role: TranscriptRole,
    pub(crate) text: String,
    pub(crate) finalized: bool,
    pub(crate) item_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LivePhase {
    Closed,
    Consent(LiveVoiceEngine),
    Starting(LiveVoiceEngine),
    Live(LiveVoiceEngine),
    Ended(LiveVoiceEngine, LiveStopReason),
}

struct ActiveRuntime {
    engine: LiveVoiceEngine,
    scope: Weak<()>,
    session_key: (String, String),
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
    context: LiveVoiceContext,
    connected: bool,
    ready: bool,
    muted: bool,
    playing: bool,
    response_open: bool,
    response_spoken: bool,
    active_response_id: Option<String>,
    active_item_id: Option<String>,
    item_open: bool,
    active_content_index: u32,
    item_start_bytes: u64,
    queued_bytes: u64,
    discard_response: bool,
    silence_gemini_reply: bool,
    gemini_thinking: bool,
    activity: LiveActivity,
    interrupted_responses: InterruptedResponses,
    seen_calls: HashSet<String>,
    item_order: Vec<String>,
}

#[derive(Clone, Debug)]
struct PendingConsent {
    engine: LiveVoiceEngine,
    scope: Weak<()>,
    origin: String,
    session_key: (String, String),
}

pub(crate) struct LiveVoice {
    engine: VoiceConversationEngine,
    engine_loaded: bool,
    engine_read_failed: bool,
    engine_backend_key: Option<(String, String)>,
    engine_epoch: u64,
    engine_flight: Option<Receiver<Result<Option<VoiceConversationEngine>, ()>>>,
    phase: LivePhase,
    pending_consent: Option<PendingConsent>,
    runtime: Option<ActiveRuntime>,
    transcript: Vec<TranscriptRow>,
    next_row_id: u64,
    consent_acknowledged_origins: HashSet<(String, VoiceConversationEngine)>,
    floating: FloatingWindow,
}

impl Default for LiveVoice {
    fn default() -> Self {
        Self {
            engine: VoiceConversationEngine::Classic,
            engine_loaded: false,
            engine_read_failed: false,
            engine_backend_key: None,
            engine_epoch: 0,
            engine_flight: None,
            phase: LivePhase::Closed,
            pending_consent: None,
            runtime: None,
            transcript: Vec::new(),
            next_row_id: 1,
            consent_acknowledged_origins: HashSet::new(),
            floating: FloatingWindow::default(),
        }
    }
}

impl LiveVoice {
    pub(crate) fn is_running(&self) -> bool {
        matches!(
            self.phase,
            LivePhase::Consent(_) | LivePhase::Starting(_) | LivePhase::Live(_)
        )
    }

    pub(crate) fn is_open(&self) -> bool {
        self.phase != LivePhase::Closed
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> LivePhase {
        self.phase
    }

    #[cfg(test)]
    pub(crate) fn transcript(&self) -> &[TranscriptRow] {
        &self.transcript
    }

    #[cfg(test)]
    pub(crate) fn fixture_engine(&mut self, engine: VoiceConversationEngine) {
        self.engine = engine;
        self.engine_loaded = true;
        self.engine_read_failed = false;
        self.engine_flight = None;
    }

    #[cfg(test)]
    pub(crate) fn fixture_engine_for_backend(
        &mut self,
        backend: &crate::backend::Backend,
        engine: VoiceConversationEngine,
    ) {
        self.engine_backend_key = Some((backend.base.clone(), backend.client_id.clone()));
        self.engine_epoch = crate::settings::voice_engine_change_epoch();
        self.fixture_engine(engine);
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        let had = self.phase != LivePhase::Closed
            || self.runtime.is_some()
            || self.pending_consent.is_some();
        if let Some(mut rt) = self.runtime.take() {
            let _ = rt.socket.send(&LiveVoiceClientMessage::Stop);
            rt.socket.close();
            rt.audio.close();
        }
        self.pending_consent = None;
        self.phase = LivePhase::Closed;
        self.transcript.clear();
        self.floating.reset();
        had
    }

    pub(crate) fn reset(&mut self) {
        self.dismiss();
        self.engine_backend_key = None;
        self.engine_loaded = false;
        self.engine_read_failed = false;
        self.engine_flight = None;
    }

    fn append_row(
        &mut self,
        role: TranscriptRole,
        text: String,
        finalized: bool,
        item_id: Option<String>,
    ) {
        let clipped: String = text.chars().take(MAX_ROW_CHARS).collect();
        let id = self.next_row_id;
        self.next_row_id = self.next_row_id.wrapping_add(1);
        self.transcript.push(TranscriptRow {
            id,
            role,
            text: clipped,
            finalized,
            item_id,
        });
        while self.transcript.len() > MAX_TRANSCRIPT_ROWS {
            self.transcript.remove(0);
        }
    }

    fn apply_transcript(
        &mut self,
        role: LiveVoiceTranscriptRole,
        text: String,
        finalized: bool,
        item_id: Option<String>,
        replace: bool,
    ) {
        let role = match role {
            LiveVoiceTranscriptRole::User => TranscriptRole::User,
            LiveVoiceTranscriptRole::Assistant => TranscriptRole::Assistant,
        };
        if let Some(iid) = item_id.as_deref()
            && let Some(row) = self
                .transcript
                .iter_mut()
                .rev()
                .find(|r| r.item_id.as_deref() == Some(iid) && r.role == role)
        {
            if replace {
                row.text = text.chars().take(MAX_ROW_CHARS).collect();
            } else if !text.is_empty() {
                let remaining = MAX_ROW_CHARS.saturating_sub(row.text.chars().count());
                if remaining > 0 {
                    row.text.extend(text.chars().take(remaining));
                }
            }
            if finalized {
                row.finalized = true;
            }
            return;
        }
        if item_id.is_none()
            && let Some(last) = self.transcript.last_mut()
            && last.role == role
            && !last.finalized
            && last.item_id.is_none()
        {
            if replace {
                last.text = text.chars().take(MAX_ROW_CHARS).collect();
            } else if !text.is_empty() {
                let remaining = MAX_ROW_CHARS.saturating_sub(last.text.chars().count());
                if remaining > 0 {
                    last.text.extend(text.chars().take(remaining));
                }
            }
            if finalized {
                last.finalized = true;
            }
            return;
        }
        if text.trim().is_empty() && finalized {
            return;
        }
        self.append_row(role, text, finalized, item_id);
        self.order_transcript();
    }

    fn order_item(&mut self, id: String, previous: Option<Option<String>>) {
        let Some(rt) = &mut self.runtime else {
            return;
        };
        let order = &mut rt.item_order;
        let current = order.iter().position(|item| item == &id);
        if let Some(index) = current {
            if previous.is_none() {
                return;
            }
            order.remove(index);
        }
        let index = match previous {
            None => order.len(),
            Some(None) => 0,
            Some(Some(prev)) => match order.iter().position(|item| item == &prev) {
                Some(i) => i + 1,
                None => {
                    let index = current.unwrap_or(order.len());
                    order.insert(index, prev);
                    index + 1
                }
            },
        };
        order.insert(index, id);
        order.drain(..order.len().saturating_sub(MAX_TRANSCRIPT_ROWS));
        self.order_transcript();
    }

    // Order can arrive before or after the text. Leave local markers and unlinked rows in place
    // unless a late transcript belongs ahead of a row already on screen.
    fn order_transcript(&mut self) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let mut before = self.transcript.len();
        for id in rt.item_order.iter().rev() {
            if let Some(index) = self
                .transcript
                .iter()
                .position(|r| r.item_id.as_ref() == Some(id))
            {
                if index > before {
                    self.transcript[before..=index].rotate_right(1);
                } else {
                    before = index;
                }
            }
        }
    }

    fn stop_with_reason(&mut self, reason: LiveStopReason) {
        let engine = match self.phase {
            LivePhase::Consent(e)
            | LivePhase::Starting(e)
            | LivePhase::Live(e)
            | LivePhase::Ended(e, _) => e,
            LivePhase::Closed => return,
        };
        if let Some(mut rt) = self.runtime.take() {
            if reason == LiveStopReason::Stopped {
                let _ = rt.socket.send(&LiveVoiceClientMessage::Stop);
            }
            rt.socket.close();
            rt.audio.close();
        }
        self.phase = LivePhase::Ended(engine, reason);
    }
}

fn backend_origin(s: &State) -> Option<String> {
    let backend = s.composer.picker.backend()?;
    let trimmed = backend.base.trim().trim_end_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// A saved server's session: its socket and providers are that server's, while the conversation
/// engine is this app's own choice and consent is remembered here for that server.
fn relayed(s: &State) -> bool {
    s.composer
        .picker
        .backend()
        .is_some_and(|backend| backend.client.relayed())
}

/// The origin this app's conversation engine choice is kept under.
fn engine_origin(s: &State) -> Option<String> {
    let backend = s.composer.picker.backend()?;
    let trimmed = backend.host_base().trim().trim_end_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn has_live_consent(s: &State, engine: LiveVoiceEngine) -> bool {
    let conv_engine = engine.as_conversation();
    let origin = backend_origin(s).unwrap_or_default();
    if s.composer
        .live_voice
        .consent_acknowledged_origins
        .contains(&(origin.clone(), conv_engine))
    {
        return true;
    }
    if let Some(caps) = super::speech::loaded_capabilities(s)
        && !cfg!(target_arch = "wasm32")
        && caps.desktop_voice_conversation_engine
        && !relayed(s)
    {
        return caps.has_desktop_live_voice_consent(conv_engine);
    }
    !origin.is_empty() && crate::settings::has_local_live_voice_consent(&origin, conv_engine)
}

fn classic_unavailable_key(s: &State) -> Option<(&'static str, bool)> {
    if s.composer.live_voice.engine_read_failed || super::speech::capabilities_failed(s) {
        return Some(("voice.command.capabilitiesError", true));
    }
    if !s.composer.live_voice.engine_loaded {
        return Some(("voice.command.loading", true));
    }
    let Some(caps) = super::speech::loaded_capabilities(s) else {
        return Some(("voice.command.loading", true));
    };
    if !caps.available
        || !caps.tts_configured
        || !caps.supports_tts
        || !platform::speech::playback_available()
    {
        return Some(("voice.command.setupPlayback", true));
    }
    let mode = crate::settings::speech_playback_mode(s);
    let format = crate::settings::speech_tts_format(s);
    if speech_playback_support(mode, format, caps) != SpeechPlaybackSupport::Available {
        return Some(("voice.command.unsupportedFormat", true));
    }
    None
}

fn live_unavailable_key(s: &State, engine: LiveVoiceEngine) -> Option<(&'static str, bool)> {
    if s.composer.shell_mode || s.composer_editing_locked() {
        return Some(("voice.command.composerUnavailable", false));
    }
    if s.no_session_composer_active() || s.composer.picker.backend().is_none() {
        return Some(("voice.command.noSession", false));
    }
    if s.composer.live_voice.engine_read_failed || super::speech::capabilities_failed(s) {
        return Some(("voice.command.capabilitiesError", true));
    }
    if !s.composer.live_voice.engine_loaded {
        return Some(("voice.command.loading", true));
    }
    let Some(caps) = super::speech::loaded_capabilities(s) else {
        return Some(("voice.command.loading", true));
    };
    let configured = caps
        .voice_conversation
        .is_some_and(|vc| vc.provider(engine.provider()).configured);
    if !configured {
        let key = match engine {
            LiveVoiceEngine::GeminiLive => "voice.command.setupGemini",
            LiveVoiceEngine::OpenAiRealtime => "voice.command.setupOpenAI",
        };
        return Some((key, true));
    }
    if !live_audio_available() {
        return Some(("voice.command.device", false));
    }
    if s.composer.voice.is_recording() {
        return Some(("voice.microphone.dictation", false));
    }
    None
}

pub(crate) fn conversation_unavailable_reason(s: &State) -> Option<(&'static str, bool)> {
    if cfg!(mobile) {
        return Some((crate::platform::VOICE_UNAVAILABLE, false));
    }
    match LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        Some(engine) => live_unavailable_key(s, engine),
        None => classic_unavailable_key(s),
    }
}

pub(crate) fn is_conversation_running(s: &State) -> bool {
    match LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        Some(_) => s.composer.live_voice.is_running(),
        None => crate::chat::speech::is_conversation_mode(s),
    }
}

fn current_session_status(s: &State) -> &'static str {
    if s.agent
        .as_ref()
        .is_some_and(crate::agent::Ui::has_own_permissions)
    {
        "waiting_permission"
    } else if s
        .agent
        .as_ref()
        .is_some_and(crate::agent::Ui::has_own_forms)
    {
        "waiting_question"
    } else if s.phase.running() {
        "running"
    } else {
        "idle"
    }
}

fn current_session_title(s: &State) -> String {
    let title = s.chat_title.trim();
    if title.is_empty() {
        t("voice.command.activeSession").to_owned()
    } else {
        title.to_owned()
    }
}

fn build_context(s: &State) -> LiveVoiceContext {
    let project = s
        .composer
        .picker
        .backend()
        .map(|b| b.workspace.clone())
        .unwrap_or_default();
    let branch = crate::git::current_branch(s).unwrap_or_default();
    let worktree = crate::git::placement(s).unwrap_or_default().to_owned();
    LiveVoiceContext {
        project,
        branch,
        worktree,
        title: current_session_title(s),
        status: current_session_status(s),
    }
}

#[cfg(test)]
pub(crate) fn toggle_conversation(s: &mut State) {
    toggle_conversation_inner(s, None);
}

fn toggle_conversation_tx(s: &mut State, tx: &mut Tx) {
    toggle_conversation_inner(s, Some(tx));
}

fn toggle_conversation_inner(s: &mut State, tx: Option<&mut Tx>) {
    if let Some(engine) = LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) {
        match s.composer.live_voice.phase {
            LivePhase::Consent(_) => {
                dismiss_inner(s, tx);
            }
            LivePhase::Starting(_) | LivePhase::Live(_) => {
                stop_live(s);
            }
            LivePhase::Closed | LivePhase::Ended(_, _) => {
                start_live_inner(s, engine, false, tx);
            }
        }
    } else {
        let _ = crate::chat::speech::toggle_conversation_mode(s);
    }
}

fn consent_matches_current(s: &State, engine: LiveVoiceEngine) -> bool {
    let Some(pending) = &s.composer.live_voice.pending_consent else {
        return false;
    };
    if s.screen.is_launcher()
        || s.composer.live_voice.phase != LivePhase::Consent(engine)
        || pending.engine != engine
        || !pending.scope.ptr_eq(&Rc::downgrade(&s.input_scope))
        || !s.composer.live_voice.engine_loaded
        || LiveVoiceEngine::from_conversation(s.composer.live_voice.engine) != Some(engine)
    {
        return false;
    }
    let Some(backend) = s.composer.picker.backend() else {
        return false;
    };
    let origin = backend.base.trim().trim_end_matches('/');
    origin == pending.origin
        && backend.workspace == pending.session_key.0
        && backend.session == pending.session_key.1
}

fn start_live_inner(
    s: &mut State,
    engine: LiveVoiceEngine,
    consent_accepted: bool,
    tx: Option<&mut Tx>,
) {
    if consent_accepted && !consent_matches_current(s, engine) {
        dismiss_inner(s, tx);
        return;
    }
    if live_unavailable_key(s, engine).is_some() {
        if consent_accepted {
            dismiss_inner(s, tx);
        }
        return;
    }
    let Some(backend) = s.composer.picker.backend().cloned() else {
        if consent_accepted {
            dismiss_inner(s, tx);
        }
        return;
    };
    let origin = backend.base.trim().trim_end_matches('/').to_owned();
    let session_key = (backend.workspace.clone(), backend.session.clone());
    if consent_accepted {
        s.composer.live_voice.pending_consent = None;
        s.composer
            .live_voice
            .consent_acknowledged_origins
            .insert((origin.clone(), engine.as_conversation()));
        let use_desktop = !backend.client.relayed()
            && super::speech::loaded_capabilities(s).is_some_and(|c| {
                !cfg!(target_arch = "wasm32") && c.desktop_voice_conversation_engine
            });
        if use_desktop {
            let b = backend.clone();
            let conv_engine = match engine {
                LiveVoiceEngine::GeminiLive => {
                    codenomad_client::speech::VoiceConversationEngine::GeminiLive
                }
                LiveVoiceEngine::OpenAiRealtime => {
                    codenomad_client::speech::VoiceConversationEngine::OpenAiRealtime
                }
            };
            platform::spawn(async move {
                let _ = save_live_voice_consent(&b, conv_engine).await;
            });
        } else {
            crate::settings::remember_local_live_voice_consent(&origin, engine.as_conversation());
        }
    } else if !has_live_consent(s, engine) {
        s.composer.live_voice.transcript.clear();
        s.composer.live_voice.pending_consent = Some(PendingConsent {
            engine,
            scope: Rc::downgrade(&s.input_scope),
            origin,
            session_key,
        });
        s.composer.live_voice.phase = LivePhase::Consent(engine);
        if let Some(tx) = tx {
            let visible = tx.focus_visible();
            tx.focus_when_shown("live-voice-consent-cancel", visible);
        }
        return;
    }

    // Stop dictation and classic TTS before claiming full-duplex live audio.
    s.composer.voice.cancel_dictation();
    crate::chat::speech::stop(s);

    let send_silence_when_muted = engine == LiveVoiceEngine::OpenAiRealtime;
    let audio = match start_live_audio(
        engine.input_rate(),
        LIVE_VOICE_OUTPUT_RATE,
        send_silence_when_muted,
        s.wake.clone(),
    ) {
        Ok(handle) => handle,
        Err(CaptureError::PermissionDenied) => {
            s.composer.live_voice.phase = LivePhase::Ended(engine, LiveStopReason::Permission);
            return;
        }
        Err(CaptureError::Unavailable) => {
            s.composer.live_voice.phase =
                LivePhase::Ended(engine, LiveStopReason::MicrophoneUnavailable);
            return;
        }
        Err(_) => {
            s.composer.live_voice.phase = LivePhase::Ended(engine, LiveStopReason::Device);
            return;
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    let socket = {
        let (sock, task) =
            codenomad_client::live_voice::connect_native(&backend, engine, s.wake.clone());
        platform::spawn(task);
        sock
    };
    #[cfg(target_arch = "wasm32")]
    let socket = codenomad_client::live_voice::connect(&backend, engine, s.wake.clone());

    let context = build_context(s);
    s.composer.live_voice.transcript.clear();
    s.composer.live_voice.phase = LivePhase::Starting(engine);
    s.composer.live_voice.runtime = Some(ActiveRuntime {
        engine,
        scope: Rc::downgrade(&s.input_scope),
        session_key: (backend.workspace.clone(), backend.session.clone()),
        socket,
        audio,
        context,
        connected: false,
        ready: false,
        muted: false,
        playing: false,
        response_open: false,
        response_spoken: false,
        active_response_id: None,
        active_item_id: None,
        item_open: false,
        active_content_index: 0,
        item_start_bytes: 0,
        queued_bytes: 0,
        discard_response: false,
        silence_gemini_reply: false,
        gemini_thinking: false,
        activity: LiveActivity::Listening,
        interrupted_responses: InterruptedResponses::default(),
        seen_calls: HashSet::new(),
        item_order: Vec::new(),
    });
}

#[cfg(test)]
pub(crate) fn start_live_with_test_socket(
    s: &mut State,
    engine: LiveVoiceEngine,
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
) {
    let context = build_context(s);
    let session_key = s
        .composer
        .picker
        .backend()
        .map(|b| (b.workspace.clone(), b.session.clone()))
        .unwrap_or_else(|| ("ws".into(), "ses".into()));
    s.composer.live_voice.transcript.clear();
    s.composer.live_voice.phase = LivePhase::Starting(engine);
    s.composer.live_voice.runtime = Some(ActiveRuntime {
        engine,
        scope: Rc::downgrade(&s.input_scope),
        session_key,
        socket,
        audio,
        context,
        connected: false,
        ready: false,
        muted: false,
        playing: false,
        response_open: false,
        response_spoken: false,
        active_response_id: None,
        active_item_id: None,
        item_open: false,
        active_content_index: 0,
        item_start_bytes: 0,
        queued_bytes: 0,
        discard_response: false,
        silence_gemini_reply: false,
        gemini_thinking: false,
        activity: LiveActivity::Listening,
        interrupted_responses: InterruptedResponses::default(),
        seen_calls: HashSet::new(),
        item_order: Vec::new(),
    });
}

pub(crate) fn stop_live(s: &mut State) {
    s.composer
        .live_voice
        .stop_with_reason(LiveStopReason::Stopped);
}

pub(crate) fn dismiss(s: &mut State) -> bool {
    s.composer.live_voice.dismiss()
}

fn dismiss_inner(s: &mut State, tx: Option<&mut Tx>) -> bool {
    let restore = tx.as_deref().is_some_and(|tx| {
        s.composer_active()
            && (tx.focused().is_none()
                || tx.focus_within("live-voice-consent")
                || tx.focus_within("live-voice-conversation"))
    });
    let had = s.composer.live_voice.dismiss();
    if restore && let Some(tx) = tx {
        let visible = tx.focus_visible();
        let target = if s.composer.voice.mode == super::speech::Mode::Conversation {
            "composer-conversation"
        } else {
            "composer-more:trigger"
        };
        tx.focus_when_shown(target, visible);
    }
    had
}

pub(crate) fn toggle_mute(s: &mut State) {
    let Some(rt) = s.composer.live_voice.runtime.as_mut() else {
        return;
    };
    if !rt.ready {
        return;
    }
    rt.muted = !rt.muted;
    rt.audio.set_muted(rt.muted);
    if rt.muted && rt.engine == LiveVoiceEngine::GeminiLive {
        let _ = rt.socket.send(&LiveVoiceClientMessage::AudioEnd);
    }
}

pub(crate) fn interrupt(s: &mut State) {
    interrupt_inner(s, true);
}

fn interrupt_inner(s: &mut State, client_initiated: bool) {
    let mut record_interrupted = false;
    if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
        let was_speaking = rt.playing || rt.response_spoken || rt.response_open;
        if rt.engine == LiveVoiceEngine::OpenAiRealtime && !was_speaking {
            // OpenAI reports speech start as an interruption hint, including when idle.
            return;
        }
        rt.audio.flush_playback();
        rt.playing = false;
        rt.response_spoken = false;

        if rt.engine == LiveVoiceEngine::GeminiLive {
            if client_initiated && was_speaking {
                rt.silence_gemini_reply = true;
            }
            if !client_initiated {
                rt.response_open = false;
            }
        } else {
            rt.discard_response = true;
            if let Some(rid) = rt.active_response_id.take() {
                rt.interrupted_responses.insert(rid.clone());
                if client_initiated {
                    let _ = rt
                        .socket
                        .send(&LiveVoiceClientMessage::Interrupt { response_id: rid });
                }
            }
            let played = rt.audio.played_bytes().min(rt.queued_bytes);
            // An open item can receive more audio even when the device drained every chunk.
            if let Some(item_id) = rt.active_item_id.take()
                && rt.active_content_index == 0
                && (rt.item_open || played < rt.queued_bytes)
            {
                let bytes_per_ms = ((2 * LIVE_VOICE_OUTPUT_RATE) / 1000).max(1) as u64;
                let audio_end_ms = played.saturating_sub(rt.item_start_bytes) / bytes_per_ms;
                let _ = rt.socket.send(&LiveVoiceClientMessage::Truncate {
                    item_id,
                    content_index: rt.active_content_index,
                    audio_end_ms,
                });
            }
            rt.queued_bytes = 0;
            rt.response_open = false;
        }
        rt.activity = LiveActivity::Listening;
        record_interrupted = was_speaking;
    }
    if record_interrupted {
        s.composer
            .live_voice
            .append_row(TranscriptRole::Interrupted, String::new(), true, None);
    }
}

#[cfg(test)]
pub(crate) fn last_reply_tool_for_test(s: &mut State) -> String {
    execute_tool(s, LiveVoiceTool::GetLastReply).0
}

fn execute_tool(s: &mut State, tool: LiveVoiceTool) -> (String, Option<String>) {
    match tool {
        LiveVoiceTool::GetSessionStatus => (
            json!({
                "title": current_session_title(s),
                "status": current_session_status(s),
            })
            .to_string(),
            None,
        ),
        LiveVoiceTool::GetLastReply => {
            let reply = s
                .messages
                .iter()
                .rev()
                .find(|row| row.role == "assistant" && row.completed)
                .map(|row| {
                    let text = row
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            codenomad_client::content::Part::Text(t)
                                if !t.text.trim().is_empty() =>
                            {
                                Some(t.text.as_str())
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let body = if text.is_empty() {
                        row.body.as_str()
                    } else {
                        text.as_str()
                    };
                    body.chars().take(2000).collect::<String>()
                })
                .unwrap_or_default();
            (json!({ "text": reply }).to_string(), None)
        }
        LiveVoiceTool::GetRecentErrors => {
            // Match Legacy `live-voice-agent.ts`: active session retry message plus recent
            // assistant/compaction/idle message-level errors (never tool-part or UI errors).
            let recent_ids: Vec<&str> = s
                .messages
                .iter()
                .rev()
                .filter(|row| matches!(row.role.as_str(), "assistant" | "compaction" | "idle"))
                .take(30)
                .map(|row| row.id.as_str())
                .collect();
            let errors = s
                .composer
                .picker
                .backend()
                .map(|backend| backend.recent_session_errors(&recent_ids))
                .unwrap_or_default();
            (json!({ "errors": errors }).to_string(), None)
        }
        LiveVoiceTool::SendToAgent { text } => match super::actions::send_voice_prompt(s, &text) {
            Ok(delivery) => (json!({ "delivery": delivery }).to_string(), Some(text)),
            Err(msg) => (json!({ "error": msg }).to_string(), None),
        },
    }
}

fn poll_engine_selection(s: &mut State, caps: Option<&SpeechCapabilities>) -> bool {
    let mut changed = false;
    if let Some(rx) = &s.composer.live_voice.engine_flight {
        match rx.try_recv() {
            Ok(Ok(Some(engine))) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine = engine;
                s.composer.live_voice.engine_loaded = true;
                s.composer.live_voice.engine_read_failed = false;
                changed = true;
            }
            // A local host without a desktop engine setting keeps this app's choice locally.
            Ok(Ok(None)) if relayed(s) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine = engine_origin(s)
                    .map_or(VoiceConversationEngine::Classic, |origin| {
                        crate::settings::read_local_conversation_engine(&origin)
                    });
                s.composer.live_voice.engine_loaded = true;
                s.composer.live_voice.engine_read_failed = false;
                changed = true;
            }
            Ok(_) | Err(TryRecvError::Closed) => {
                s.composer.live_voice.engine_flight = None;
                s.composer.live_voice.engine_read_failed = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    let key = s
        .composer
        .picker
        .backend()
        .map(|b| (b.base.clone(), b.client_id.clone()));
    let epoch = crate::settings::voice_engine_change_epoch();
    if key != s.composer.live_voice.engine_backend_key
        || epoch != s.composer.live_voice.engine_epoch
    {
        s.composer.live_voice.engine_backend_key = key;
        s.composer.live_voice.engine_epoch = epoch;
        s.composer.live_voice.engine_loaded = false;
        s.composer.live_voice.engine_read_failed = false;
        s.composer.live_voice.engine_flight = None;
        changed = true;
    }

    let Some(caps) = caps else {
        return changed;
    };
    // A saved server's session follows this app's own engine choice, kept by the local host.
    let desktop =
        !cfg!(target_arch = "wasm32") && (caps.desktop_voice_conversation_engine || relayed(s));
    if !desktop {
        if !s.composer.live_voice.engine_loaded {
            if let Some(origin) = engine_origin(s) {
                s.composer.live_voice.engine =
                    crate::settings::read_local_conversation_engine(&origin);
            } else {
                s.composer.live_voice.engine = VoiceConversationEngine::Classic;
            }
            s.composer.live_voice.engine_loaded = true;
            changed = true;
        }
        return changed;
    }

    if !s.composer.live_voice.engine_loaded
        && !s.composer.live_voice.engine_read_failed
        && s.composer.live_voice.engine_flight.is_none()
        && let Some(backend) = s.composer.picker.backend().cloned()
    {
        let (tx, rx) = bounded(1);
        s.composer.live_voice.engine_flight = Some(rx);
        let wake = s.wake.clone();
        platform::spawn(async move {
            let engine = read_desktop_voice_conversation_engine(&backend).await;
            let _ = tx.send(engine).await;
            wake();
        });
        changed = true;
    }

    changed
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let caps = super::speech::loaded_capabilities(s).cloned();
    let mut changed = poll_engine_selection(s, caps.as_ref());

    // If user switched away from Classic engine, disable classic conversation mode.
    if s.composer.live_voice.engine_loaded
        && s.composer.live_voice.engine != VoiceConversationEngine::Classic
        && crate::chat::speech::is_conversation_mode(s)
    {
        changed |= s
            .transcript_display
            .messages
            .speech
            .disable_conversation_mode();
    }

    // Dismiss live voice (including pending consent) if target session, engine, or launcher state changed.
    let current_scope = Rc::downgrade(&s.input_scope);
    let current_origin = backend_origin(s);
    let current_session = s
        .composer
        .picker
        .backend()
        .map(|b| (b.workspace.clone(), b.session.clone()));
    if let Some(pending) = &s.composer.live_voice.pending_consent
        && (s.screen.is_launcher()
            || !pending.scope.ptr_eq(&current_scope)
            || current_origin.as_deref() != Some(pending.origin.as_str())
            || current_session.as_ref() != Some(&pending.session_key)
            || (s.composer.live_voice.engine_loaded
                && LiveVoiceEngine::from_conversation(s.composer.live_voice.engine)
                    != Some(pending.engine)))
    {
        dismiss_inner(s, Some(tx));
        return true;
    }
    if let Some(rt) = &s.composer.live_voice.runtime
        && (s.screen.is_launcher()
            || !rt.scope.ptr_eq(&current_scope)
            || current_session.as_ref() != Some(&rt.session_key)
            || (s.composer.live_voice.engine_loaded
                && LiveVoiceEngine::from_conversation(s.composer.live_voice.engine)
                    != Some(rt.engine)))
    {
        dismiss_inner(s, Some(tx));
        return true;
    }

    // Drain audio events.
    let mut audio_events = Vec::new();
    if let Some(rt) = &s.composer.live_voice.runtime {
        while let Ok(ev) = rt.audio.events.try_recv() {
            audio_events.push(ev);
        }
    }
    for ev in audio_events {
        changed = true;
        match ev {
            LiveAudioEvent::InputPcm { mut pcm_base64, .. } => {
                let Some(rt) = s.composer.live_voice.runtime.as_ref() else {
                    continue;
                };
                if !rt.ready || (rt.muted && rt.engine == LiveVoiceEngine::GeminiLive) {
                    continue;
                }
                if rt.muted {
                    // A frame captured before mute may still be queued. Zero every base64
                    // sextet, keeping the padding and thus the exact duration of the silence.
                    let len = pcm_base64.trim_end_matches('=').len();
                    pcm_base64 = "A".repeat(len) + &pcm_base64[len..];
                }
                let _ = rt
                    .socket
                    .send(&LiveVoiceClientMessage::Audio { pcm: pcm_base64 });
            }
            LiveAudioEvent::PlaybackChanged(playing) => {
                if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                    rt.playing = playing;
                    if !playing {
                        // This stop can precede playback of a chunk already queued by the UI.
                        rt.response_spoken = rt.engine == LiveVoiceEngine::OpenAiRealtime
                            && rt.audio.played_bytes() < rt.queued_bytes;
                        if !rt.response_open && !rt.response_spoken {
                            rt.activity = if rt.gemini_thinking {
                                LiveActivity::Thinking
                            } else {
                                LiveActivity::Listening
                            };
                        }
                    } else {
                        rt.activity = LiveActivity::Speaking;
                    }
                }
            }
            LiveAudioEvent::Error(err) => {
                let reason = match err {
                    CaptureError::PermissionDenied => LiveStopReason::Permission,
                    CaptureError::Unavailable => LiveStopReason::MicrophoneUnavailable,
                    _ => LiveStopReason::Device,
                };
                s.composer.live_voice.stop_with_reason(reason);
                return true;
            }
        }
    }

    // Apply queued cancellations and interruptions before any tool can send to the agent.
    let mut calls = Vec::new();
    while let Some(rt) = &s.composer.live_voice.runtime {
        let ev = match rt.socket.events.try_recv() {
            Ok(ev) => ev,
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Closed) => LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection),
        };
        changed = true;
        match ev {
            LiveVoiceEvent::Connected => {
                if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                    rt.connected = true;
                    let context = rt.context.clone();
                    let _ = rt.socket.send(&LiveVoiceClientMessage::Start { context });
                }
            }
            LiveVoiceEvent::Closed(reason) => {
                s.composer
                    .live_voice
                    .stop_with_reason(LiveStopReason::from_close(reason));
                return true;
            }
            LiveVoiceEvent::Message(msg @ LiveVoiceServerMessage::ToolCall { .. }) => {
                if calls.len() < LIVE_VOICE_MAX_CALLS {
                    calls.push(msg);
                }
            }
            LiveVoiceEvent::Message(msg) => handle_server_message(s, msg),
        }
    }
    for call in calls {
        handle_server_message(s, call);
    }

    changed
}

fn handle_server_message(s: &mut State, msg: LiveVoiceServerMessage) {
    match msg {
        LiveVoiceServerMessage::Ready { .. } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.ready = true;
                rt.activity = LiveActivity::Listening;
                let engine = rt.engine;
                s.composer.live_voice.phase = LivePhase::Live(engine);
            }
        }
        LiveVoiceServerMessage::Activity => {}
        LiveVoiceServerMessage::SpeechStart => {
            let flush_trailing_playback = s
                .composer
                .live_voice
                .runtime
                .as_ref()
                .is_some_and(|rt| (rt.playing || rt.response_spoken) && !rt.response_open);
            if flush_trailing_playback {
                interrupt_inner(s, false);
            }
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.silence_gemini_reply = false;
                rt.gemini_thinking = false;
                rt.activity = LiveActivity::Listening;
            }
        }
        LiveVoiceServerMessage::Thinking { response_id } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.item_open = false;
                rt.discard_response = false;
                rt.silence_gemini_reply = false;
                rt.response_open = true;
                rt.active_response_id = response_id;
                rt.activity = LiveActivity::Thinking;
            }
        }
        LiveVoiceServerMessage::Audio {
            pcm,
            item_id,
            content_index,
        } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                if rt.discard_response || rt.silence_gemini_reply {
                    return;
                }
                if let Ok(decoded) = STANDARD.decode(&pcm) {
                    let len = decoded.len() as u64;
                    if item_id.is_some() && rt.queued_bytes == 0 {
                        // A flush can still report completed buffers before the next enqueue.
                        rt.audio.reset_played_bytes();
                    }
                    let queued = rt.audio.play_pcm(decoded);
                    if let Some(iid) = item_id {
                        if !queued {
                            return;
                        }
                        if rt.active_item_id.as_deref() != Some(iid.as_str()) {
                            rt.active_item_id = Some(iid);
                            // The device completes FIFO buffers asynchronously across item boundaries.
                            rt.item_start_bytes = rt.queued_bytes;
                        }
                        rt.item_open = true;
                        rt.active_content_index = content_index.unwrap_or(0);
                        rt.queued_bytes = rt.queued_bytes.saturating_add(len);
                    }
                    rt.response_open = true;
                    rt.response_spoken = true;
                    rt.activity = LiveActivity::Speaking;
                }
            }
        }
        LiveVoiceServerMessage::Transcript {
            role,
            text,
            finalized,
            item_id,
            replace,
        } => {
            s.composer
                .live_voice
                .apply_transcript(role, text, finalized, item_id, replace);
        }
        LiveVoiceServerMessage::ItemOrder {
            item_id,
            previous_item_id,
        } => s.composer.live_voice.order_item(item_id, previous_item_id),
        LiveVoiceServerMessage::TurnComplete { thinking } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                rt.response_open = false;
                rt.item_open = false;
                rt.silence_gemini_reply = false;
                rt.gemini_thinking = thinking;
                // Turn completion ends generation; playback may still be queued on the device.
                if !rt.playing && !rt.response_spoken {
                    rt.activity = if thinking {
                        LiveActivity::Thinking
                    } else {
                        LiveActivity::Listening
                    };
                }
            }
        }
        LiveVoiceServerMessage::Interrupted => {
            interrupt_inner(s, false);
        }
        LiveVoiceServerMessage::ToolCancel { id } => {
            if let Some(rt) = s.composer.live_voice.runtime.as_mut()
                && rt.seen_calls.len() < LIVE_VOICE_MAX_CALLS
            {
                rt.seen_calls.insert(id);
            }
        }
        LiveVoiceServerMessage::ToolCall {
            id,
            response_id,
            tool,
        } => {
            let Some(rt) = s.composer.live_voice.runtime.as_mut() else {
                return;
            };
            if rt.seen_calls.len() >= LIVE_VOICE_MAX_CALLS
                || !rt.seen_calls.insert(id.clone())
                || response_id
                    .as_deref()
                    .is_some_and(|rid| rt.interrupted_responses.contains(rid))
            {
                return;
            }
            let (output, sent_text) = execute_tool(s, tool);
            if let Some(text) = sent_text {
                s.composer
                    .live_voice
                    .append_row(TranscriptRole::Sent, text, true, None);
            }
            if let Some(rt) = s.composer.live_voice.runtime.as_mut() {
                let _ = rt
                    .socket
                    .send(&LiveVoiceClientMessage::ToolResult { id, output });
            }
        }
    }
}

pub(crate) fn footer_button(s: &State) -> El {
    let locale = crate::strings::locale();
    let active = is_conversation_running(s);
    let label = t(if active {
        "promptInput.conversationMode.disable.title"
    } else {
        "promptInput.conversationMode.enable.title"
    });
    if let Some((reason_key, opens_settings)) = (!active)
        .then(|| conversation_unavailable_reason(s))
        .flatten()
    {
        let help = catalogue::format(
            locale,
            "voice.command.unavailable",
            &[
                ("action", t("voice.command.conversation")),
                ("reason", t(reason_key)),
            ],
        );
        if opens_settings {
            return theme_live::conversation_button(
                label,
                help,
                false,
                false,
                screen::action_tx(&s.input_scope, |s, _| crate::settings::open_voice(s)),
            );
        }
        return theme_live::conversation_button(label, help, false, true, |_: &mut State, _| {});
    }
    theme_live::conversation_button(
        label,
        label.to_owned(),
        active,
        false,
        screen::action_tx(&s.input_scope, toggle_conversation_tx),
    )
}

pub(crate) fn measure(s: &mut State, bounds: [f32; 4]) -> bool {
    s.composer.live_voice.floating.set_host_bounds(bounds) && s.composer.live_voice.is_open()
}

fn drag(s: &mut State, gesture: WindowDrag, tx: &mut Tx) {
    s.composer.live_voice.floating.drag(gesture, tx);
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    let compact = crate::shell::breakpoints::is_compact_voice_width(s.shell.width());
    let viewport = s.composer.live_voice.floating.viewport();
    let locale = crate::strings::locale();
    let drag_scope = s.input_scope.clone();
    let on_drag = move |s: &mut State, gesture, tx: &mut Tx| {
        if s.current_scope(&drag_scope) {
            drag(s, gesture, tx);
        }
    };

    match s.composer.live_voice.phase {
        LivePhase::Consent(engine) => {
            let provider = t(match engine {
                LiveVoiceEngine::GeminiLive => "voice.live.provider.gemini",
                LiveVoiceEngine::OpenAiRealtime => "voice.live.provider.openai",
            });
            let company = match engine {
                LiveVoiceEngine::GeminiLive => "Google",
                LiveVoiceEngine::OpenAiRealtime => "OpenAI",
            };
            let title = catalogue::format(
                locale,
                "voice.live.consent.title",
                &[("provider", provider)],
            );
            let audio_line = catalogue::format(
                locale,
                "voice.live.consent.audio",
                &[("provider", provider), ("company", company)],
            );
            let billing_line = catalogue::format(
                locale,
                "voice.live.consent.billing",
                &[("company", company)],
            );
            let unavailable = live_unavailable_key(s, engine).map(|(k, _)| t(k));
            let target_label = current_session_title(s);
            let confirm_label = t(if unavailable.is_some() {
                "voice.live.settings"
            } else {
                "voice.live.consent.start"
            });
            let is_unavail = unavailable.is_some();
            layer.push(theme_live::consent_dialog(
                ConsentProps {
                    title: &title,
                    target_prefix: t("voice.live.target"),
                    target_label: &target_label,
                    audio_line: &audio_line,
                    text_line: t("voice.live.consent.text"),
                    send_line: t("voice.live.consent.send"),
                    billing_line: &billing_line,
                    unavailable_line: unavailable,
                    cancel_label: t("alertDialog.actions.cancel"),
                    confirm_label,
                    compact,
                    viewport,
                    rtl: catalogue::direction(locale) == "rtl",
                },
                &s.composer.live_voice.floating,
                on_drag,
                screen::action_tx(&s.input_scope, |s, tx| {
                    dismiss_inner(s, Some(tx));
                }),
                screen::action_tx(&s.input_scope, move |s, tx| {
                    if is_unavail {
                        dismiss_inner(s, Some(tx));
                        crate::settings::open_voice(s);
                    } else {
                        start_live_inner(s, engine, true, Some(tx));
                    }
                }),
            ));
        }
        LivePhase::Starting(engine) | LivePhase::Live(engine) | LivePhase::Ended(engine, _) => {
            let provider = t(match engine {
                LiveVoiceEngine::GeminiLive => "voice.live.provider.gemini",
                LiveVoiceEngine::OpenAiRealtime => "voice.live.provider.openai",
            });
            let title = catalogue::format(locale, "voice.live.title", &[("provider", provider)]);
            let active = matches!(
                s.composer.live_voice.phase,
                LivePhase::Starting(_) | LivePhase::Live(_)
            );
            let live = matches!(s.composer.live_voice.phase, LivePhase::Live(_));
            let failed = matches!(
                s.composer.live_voice.phase,
                LivePhase::Ended(_, reason) if reason.is_error()
            );
            let rt = s.composer.live_voice.runtime.as_ref();
            let muted = rt.is_some_and(|r| r.muted);
            let can_interrupt =
                rt.is_some_and(|r| r.ready && (r.playing || r.response_spoken || r.response_open));
            let activity_level = rt.map_or(0.0, |r| {
                r.audio.activity_level(r.playing || r.response_spoken)
            });
            let status_key = match s.composer.live_voice.phase {
                LivePhase::Ended(_, reason) => reason.status_key(),
                LivePhase::Starting(_) => "voice.live.status.connecting",
                LivePhase::Live(_) if muted => "voice.live.status.muted",
                LivePhase::Live(_) => match rt.map_or(LiveActivity::Listening, |r| r.activity) {
                    LiveActivity::Listening => "voice.live.status.listening",
                    LiveActivity::Thinking => "voice.live.status.thinking",
                    LiveActivity::Speaking => "voice.live.status.speaking",
                },
                LivePhase::Closed | LivePhase::Consent(_) => "voice.live.status.stopped",
            };
            let interrupt_label = t(if engine == LiveVoiceEngine::GeminiLive {
                "voice.live.stopPlayback"
            } else {
                "voice.live.interrupt"
            });
            let target_label = current_session_title(s);
            let rows: Vec<TranscriptItem<'_>> = s
                .composer
                .live_voice
                .transcript
                .iter()
                .map(|row| TranscriptItem {
                    id: row.id,
                    role_label: t(row.role.label_key()),
                    text: &row.text,
                    muted: matches!(row.role, TranscriptRole::Sent | TranscriptRole::Interrupted),
                })
                .collect();
            layer.push(theme_live::dock(
                DockProps {
                    title: &title,
                    stop_label: t("voice.live.stop"),
                    close_label: t("toastHistory.close"),
                    target_prefix: t("voice.live.target"),
                    target_label: &target_label,
                    status_label: t(status_key),
                    transcript_label: t("voice.live.transcript.label"),
                    mute_label: t("voice.live.mute"),
                    interrupt_label,
                    settings_label: t("voice.live.settings"),
                    active,
                    live,
                    failed,
                    muted,
                    can_interrupt,
                    activity_level,
                    compact,
                    viewport,
                    rtl: catalogue::direction(locale) == "rtl",
                    rows: &rows,
                },
                &s.composer.live_voice.floating,
                on_drag,
                screen::action_tx(&s.input_scope, |s, _| stop_live(s)),
                screen::action_tx(&s.input_scope, |s, tx| {
                    dismiss_inner(s, Some(tx));
                }),
                screen::action_tx(&s.input_scope, |s, _| toggle_mute(s)),
                screen::action_tx(&s.input_scope, |s, _| interrupt(s)),
                screen::action_tx(&s.input_scope, |s, _| {
                    crate::settings::open_voice(s);
                }),
            ));
        }
        LivePhase::Closed => {}
    }
}

pub(crate) fn view(s: &State) -> Option<El> {
    let compact = crate::shell::breakpoints::is_compact_voice_width(s.shell.width());
    // Classic Conversation Mode compact bar when active.
    if crate::chat::speech::is_conversation_mode(s) {
        let pb = &s.transcript_display.messages.speech;
        let paused = pb.conversation_paused;
        let has_active = pb.has_active_or_queued();
        let status = t(if paused {
            "missions.control.run.paused"
        } else if pb.is_active() {
            "voice.live.status.speaking"
        } else {
            "voice.live.status.listening"
        });
        let pause_or_resume = t(if paused {
            "missionsPanel.action.resume"
        } else {
            "missionsPanel.action.pause"
        });
        return Some(theme_live::classic_bar(
            ClassicBarProps {
                title: t("voice.command.conversation"),
                status,
                pause_or_resume_label: pause_or_resume,
                stop_label: t("messageItem.actions.stopSpeech"),
                disable_label: t("promptInput.conversationMode.disable.title"),
                paused,
                has_active_playback: has_active,
                compact,
            },
            screen::action_tx(&s.input_scope, |s, _| {
                crate::chat::speech::toggle_conversation_pause(s);
            }),
            screen::action_tx(&s.input_scope, |s, _| {
                crate::chat::speech::stop(s);
            }),
            screen::action_tx(&s.input_scope, |s, _| {
                let _ = crate::chat::speech::toggle_conversation_mode(s);
            }),
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_responses_is_capped_with_fifo_eviction() {
        let mut interrupted = InterruptedResponses::default();
        for i in 0..MAX_INTERRUPTED_RESPONSES {
            interrupted.insert(format!("resp-{i}"));
        }
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);

        // Re-inserting an already-tracked response id does not evict anything.
        interrupted.insert("resp-0".into());
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);
        assert!(interrupted.contains("resp-0"));

        // Inserting beyond 256 evicts the oldest entries in FIFO order.
        interrupted.insert("resp-new-1".into());
        interrupted.insert("resp-new-2".into());
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);
        assert!(!interrupted.contains("resp-0"));
        assert!(!interrupted.contains("resp-1"));
        assert!(interrupted.contains("resp-2"));
        assert!(interrupted.contains("resp-new-1"));
        assert!(interrupted.contains("resp-new-2"));
    }
}
