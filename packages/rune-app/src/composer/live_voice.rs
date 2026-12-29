//! Live Voice Conversation controller & UI integration (Gemini Live / OpenAI Realtime),
//! plus Classic Conversation Mode composer controls, matching `use-live-voice-conversation.ts`,
//! `live-voice-session.ts`, `live-voice-agent.ts`, and `live-voice-conversation-window.tsx`.
mod availability;
mod guard;
mod memory;
mod poll;
mod resume;
mod runtime;
mod session;
mod transcript;
mod view;

use std::{collections::HashSet, rc::Rc};

use codenomad_client::{
    Receiver,
    live_voice::{LiveVoiceClientMessage, LiveVoiceCloseReason, LiveVoiceEngine, LiveVoiceSocket},
    settings::speech::VoiceConversationEngine,
};
use guard::{InterruptedResponses, OpenContext};
use resume::Redial;
use rune_theme_codenomad::floating_window::FloatingWindow;

use crate::platform::speech::live_audio::LiveAudioHandle;

pub(crate) use availability::{
    consent_given, conversation_unavailable_reason, is_conversation_running, record_consent,
};
#[cfg(test)]
pub(crate) use poll::last_reply_tool_for_test;
pub(crate) use poll::poll;
pub(crate) use session::{ask_consent, connect, dismiss, fail, silence_other_voices};
#[cfg(test)]
pub(crate) use session::{
    confirm_consent_for, connect_test_socket, dismiss_for, interrupt, start_live_with_test_socket,
    stop_live_for, toggle_conversation, toggle_mute,
};
pub(crate) use view::{
    can_interrupt, consent_text, dock, footer_button, interrupt_label, measure, overlay, status,
    view,
};

/// Who a live call belongs to. At most one runs at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Session,
    Direct,
}

impl Owner {
    pub(super) fn live(self, s: &crate::State) -> &LiveVoice {
        match self {
            Self::Session => &s.composer.live_voice,
            Self::Direct => &s.direct_call,
        }
    }

    pub(super) fn live_mut(self, s: &mut crate::State) -> &mut LiveVoice {
        match self {
            Self::Session => &mut s.composer.live_voice,
            Self::Direct => &mut s.direct_call,
        }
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

    pub(crate) fn status_key(self) -> &'static str {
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
    socket: LiveVoiceSocket,
    audio: LiveAudioHandle,
    start: LiveVoiceClientMessage,
    /// How to reconnect; test calls cannot.
    redial: Option<Redial>,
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
    waiting_for_agent: bool,
    memory_scope: Option<memory::MemoryScope>,
    last_human_ms: u64,
}

pub(crate) struct LiveVoice {
    engine: VoiceConversationEngine,
    engine_loaded: bool,
    engine_read_failed: bool,
    engine_backend_key: Option<(String, String)>,
    engine_epoch: u64,
    engine_flight: Option<Receiver<Result<Option<VoiceConversationEngine>, ()>>>,
    phase: LivePhase,
    open_context: Option<OpenContext>,
    runtime: Option<ActiveRuntime>,
    transcript: Vec<TranscriptRow>,
    next_row_id: u64,
    last_call: Option<memory::CallMemory>,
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
            open_context: None,
            runtime: None,
            transcript: Vec::new(),
            next_row_id: 1,
            last_call: None,
            consent_acknowledged_origins: HashSet::new(),
            floating: FloatingWindow::default(),
        }
    }
}

impl LiveVoice {
    pub(crate) fn occurrence(&self) -> Option<Rc<()>> {
        self.open_context
            .as_ref()
            .map(|ctx| Rc::clone(&ctx.occurrence))
    }

    pub(crate) fn same_occurrence(&self, occurrence: &Rc<()>) -> bool {
        self.open_context
            .as_ref()
            .is_some_and(|ctx| Rc::ptr_eq(&ctx.occurrence, occurrence))
    }

    fn close_runtime(&mut self, send_stop: bool) {
        if let Some(mut rt) = self.runtime.take() {
            if send_stop {
                let _ = rt.socket.send(&LiveVoiceClientMessage::Stop);
            }
            rt.socket.close();
            rt.audio.close();
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(
            self.phase,
            LivePhase::Consent(_) | LivePhase::Starting(_) | LivePhase::Live(_)
        )
    }

    pub(crate) fn is_open(&self) -> bool {
        self.phase != LivePhase::Closed
    }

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

    pub(crate) fn save_call_memory(&mut self) {
        if let Some(scope) = self.runtime.as_ref().and_then(|rt| rt.memory_scope.clone())
            && let Some(captured) =
                memory::CallMemory::capture(scope, &self.transcript, memory::now_ms())
        {
            self.last_call = Some(captured);
        }
    }

    pub(crate) fn recall_memory(
        &mut self,
        owner: Owner,
        backend: &crate::backend::Backend,
    ) -> Option<String> {
        let scope = memory::MemoryScope::for_call(owner, backend)?;
        let recalled = self
            .last_call
            .as_ref()
            .and_then(|mem| mem.recall(&scope, memory::now_ms()))
            .map(str::to_owned);
        if recalled.is_none() {
            self.last_call = None;
        }
        recalled
    }

    pub(crate) fn clear_memory(&mut self) {
        self.last_call = None;
    }

    pub(super) fn retain_memory(&mut self, scope: Option<&memory::MemoryScope>) {
        let keep = scope.is_some_and(|scope| {
            self.last_call
                .as_ref()
                .is_some_and(|mem| mem.recall(scope, memory::now_ms()).is_some())
        });
        if !keep {
            self.last_call = None;
        }
    }

    pub(crate) fn hang_up(&mut self) -> bool {
        self.save_call_memory();
        self.dismiss()
    }

    #[cfg(test)]
    pub(crate) fn bind_memory_for_test(&mut self, owner: Owner, backend: &crate::backend::Backend) {
        if let Some(rt) = self.runtime.as_mut() {
            rt.memory_scope = memory::MemoryScope::for_call(owner, backend);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_last_human_age_ms_for_test(&mut self, age_ms: u64) {
        if let Some(rt) = self.runtime.as_mut() {
            rt.last_human_ms = memory::now_ms().saturating_sub(age_ms);
        }
    }

    #[cfg(test)]
    pub(crate) fn check_resume_for_test(&mut self, reason: LiveVoiceCloseReason) -> bool {
        if let Some(rt) = self.runtime.as_mut()
            && rt.redial.is_none()
        {
            rt.ready = true;
            return !Self::ceiling_elapsed(rt);
        }
        matches!(self.resume(reason), resume::ResumeOutcome::Reconnecting)
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        let had = self.phase != LivePhase::Closed
            || self.runtime.is_some()
            || self.open_context.is_some();
        self.close_runtime(true);
        self.open_context = None;
        self.phase = LivePhase::Closed;
        self.transcript.clear();
        self.floating.reset();
        had
    }

    pub(crate) fn reset(&mut self) {
        self.dismiss();
        self.clear_memory();
        self.engine_backend_key = None;
        self.engine_loaded = false;
        self.engine_read_failed = false;
        self.engine_flight = None;
    }

    fn stop_with_reason(&mut self, reason: LiveStopReason) {
        let engine = match self.phase {
            LivePhase::Consent(e)
            | LivePhase::Starting(e)
            | LivePhase::Live(e)
            | LivePhase::Ended(e, _) => e,
            LivePhase::Closed => return,
        };
        self.save_call_memory();
        self.close_runtime(reason == LiveStopReason::Stopped);
        self.phase = LivePhase::Ended(engine, reason);
    }
}
