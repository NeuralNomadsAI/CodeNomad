//! One live call: its microphone, speaker and socket, whoever owns it.
use std::collections::HashSet;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    TryRecvError, Wake,
    live_voice::{
        LIVE_VOICE_MAX_CALLS, LIVE_VOICE_OUTPUT_RATE, LiveVoiceClientMessage, LiveVoiceCloseReason,
        LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage, LiveVoiceSocket, LiveVoiceTool,
        LiveVoiceTranscriptRole,
    },
};

use super::{
    ActiveRuntime, LiveActivity, LivePhase, LiveStopReason, LiveVoice, TranscriptRole,
    guard::InterruptedResponses,
    memory::{self, MemoryScope},
    resume::{Redial, ResumeOutcome},
};
use crate::{
    backend::Backend,
    platform::speech::{
        CaptureError,
        live_audio::{LiveAudioEvent, LiveAudioHandle, start_live_audio},
    },
};

pub(crate) struct ToolRequest {
    id: String,
    response_id: Option<String>,
    pub(super) tool: LiveVoiceTool,
}

pub(super) fn dial(backend: &Backend, engine: LiveVoiceEngine, wake: &Wake) -> LiveVoiceSocket {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (socket, task) =
            codenomad_client::live_voice::connect_native(backend, engine, wake.clone());
        crate::platform::spawn(task);
        socket
    }
    #[cfg(target_arch = "wasm32")]
    codenomad_client::live_voice::connect(backend, engine, wake.clone())
}

impl LiveVoice {
    /// Claims the microphone and connects. Failures end the call with their reason.
    pub(super) fn open_call(
        &mut self,
        backend: &Backend,
        engine: LiveVoiceEngine,
        start: LiveVoiceClientMessage,
        memory_scope: Option<MemoryScope>,
        wake: &Wake,
    ) {
        self.close_runtime(true);
        let audio = match start_live_audio(
            engine.input_rate(),
            LIVE_VOICE_OUTPUT_RATE,
            engine == LiveVoiceEngine::OpenAiRealtime,
            wake.clone(),
        ) {
            Ok(handle) => handle,
            Err(error) => {
                self.phase = LivePhase::Ended(engine, capture_stop_reason(error));
                return;
            }
        };
        self.begin(
            engine,
            dial(backend, engine, wake),
            audio,
            start,
            memory_scope,
        );
        if let Some(rt) = &mut self.runtime {
            rt.redial = Some(Redial::new(backend, wake));
        }
    }

    pub(super) fn begin(
        &mut self,
        engine: LiveVoiceEngine,
        socket: LiveVoiceSocket,
        audio: LiveAudioHandle,
        start: LiveVoiceClientMessage,
        memory_scope: Option<MemoryScope>,
    ) {
        self.transcript.clear();
        self.phase = LivePhase::Starting(engine);
        self.runtime = Some(ActiveRuntime {
            engine,
            socket,
            audio,
            start,
            redial: None,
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
            waiting_for_agent: false,
            memory_scope,
            last_human_ms: memory::now_ms(),
        });
    }

    /// Tells a Direct call that follows the open conversation which one it is now.
    pub(crate) fn follow_conversation(&mut self, open: Option<String>) {
        let Some(rt) = &mut self.runtime else {
            return;
        };
        let LiveVoiceClientMessage::StartDirect {
            conversation: Some(told),
            ..
        } = &mut rt.start
        else {
            return;
        };
        if *told == open {
            return;
        }
        told.clone_from(&open);
        // Before the connection is ready, `tell_conversation` sends it then.
        if rt.ready {
            let _ = rt
                .socket
                .send(&LiveVoiceClientMessage::Conversation { session: open });
        }
    }

    pub(crate) fn toggle_mute(&mut self) {
        let Some(rt) = self.runtime.as_mut() else {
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

    pub(crate) fn interrupt(&mut self, client_initiated: bool) {
        let Some(rt) = self.runtime.as_mut() else {
            return;
        };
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
        if was_speaking {
            self.append_row(TranscriptRole::Interrupted, String::new(), true, None);
        }
    }

    /// Moves audio and messages along. The returned tool calls come after every queued
    /// cancellation and interruption, so none can reach the agent too late.
    pub(crate) fn pump(&mut self) -> (bool, Vec<ToolRequest>) {
        let mut changed = self.redial();
        while let Some(event) = self
            .runtime
            .as_ref()
            .and_then(|rt| rt.audio.events.try_recv().ok())
        {
            changed = true;
            if !self.audio_event(event) {
                return (true, Vec::new());
            }
        }

        let mut calls = Vec::new();
        while let Some(rt) = self
            .runtime
            .as_ref()
            .filter(|rt| !rt.redial.as_ref().is_some_and(Redial::waiting))
        {
            let event = match rt.socket.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => {
                    LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection)
                }
            };
            changed = true;
            match event {
                LiveVoiceEvent::Connected => {
                    let _ = rt.socket.send(&self.opening(rt));
                }
                LiveVoiceEvent::Closed(reason) => {
                    match self.resume(reason) {
                        ResumeOutcome::Reconnecting => {}
                        ResumeOutcome::CeilingReached => {
                            self.stop_with_reason(LiveStopReason::Idle);
                        }
                        ResumeOutcome::Stop => {
                            self.stop_with_reason(LiveStopReason::from_close(reason));
                        }
                    }
                    return (true, Vec::new());
                }
                LiveVoiceEvent::Message(LiveVoiceServerMessage::ToolCall {
                    id,
                    response_id,
                    tool,
                }) => {
                    if calls.len() < LIVE_VOICE_MAX_CALLS {
                        calls.push(ToolRequest {
                            id,
                            response_id,
                            tool,
                        });
                    }
                }
                LiveVoiceEvent::Message(message) => self.server_message(message),
            }
        }
        (changed, calls)
    }

    /// Whether this call still has to run: never twice, and not after its reply was interrupted.
    pub(super) fn accept_call(&mut self, call: &ToolRequest) -> bool {
        self.runtime.as_mut().is_some_and(|rt| {
            rt.seen_calls.len() < LIVE_VOICE_MAX_CALLS
                && rt.seen_calls.insert(call.id.clone())
                && !call
                    .response_id
                    .as_deref()
                    .is_some_and(|rid| rt.interrupted_responses.contains(rid))
        })
    }

    pub(super) fn answer_call(&self, call: ToolRequest, output: String) {
        if let Some(rt) = &self.runtime {
            let _ = rt.socket.send(&LiveVoiceClientMessage::ToolResult {
                id: call.id,
                output,
            });
        }
    }

    /// Returns `false` when the device ended the call.
    fn audio_event(&mut self, event: LiveAudioEvent) -> bool {
        let Some(rt) = self.runtime.as_mut() else {
            return false;
        };
        match event {
            LiveAudioEvent::InputPcm { mut pcm_base64, .. } => {
                if !rt.ready || (rt.muted && rt.engine == LiveVoiceEngine::GeminiLive) {
                    return true;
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
                rt.playing = playing;
                if playing {
                    rt.activity = LiveActivity::Speaking;
                    return true;
                }
                // This stop can precede playback of a chunk already queued by the UI.
                rt.response_spoken = rt.engine == LiveVoiceEngine::OpenAiRealtime
                    && rt.audio.played_bytes() < rt.queued_bytes;
                if !rt.response_open && !rt.response_spoken {
                    rt.activity = rt.resting_activity(rt.gemini_thinking);
                }
            }
            LiveAudioEvent::Error(error) => {
                self.stop_with_reason(capture_stop_reason(error));
                return false;
            }
        }
        true
    }

    fn server_message(&mut self, message: LiveVoiceServerMessage) {
        let Some(rt) = self.runtime.as_mut() else {
            return;
        };
        match message {
            LiveVoiceServerMessage::Ready { .. } => {
                rt.ready = true;
                rt.activity = LiveActivity::Listening;
                self.phase = LivePhase::Live(rt.engine);
                rt.tell_conversation();
            }
            LiveVoiceServerMessage::SpeechStart => {
                rt.last_human_ms = memory::now_ms();
                if (rt.playing || rt.response_spoken) && !rt.response_open {
                    self.interrupt(false);
                }
                if let Some(rt) = self.runtime.as_mut() {
                    rt.silence_gemini_reply = false;
                    rt.gemini_thinking = false;
                    rt.activity = LiveActivity::Listening;
                }
            }
            LiveVoiceServerMessage::Thinking { response_id } => {
                rt.item_open = false;
                rt.discard_response = false;
                rt.silence_gemini_reply = false;
                rt.response_open = true;
                rt.active_response_id = response_id;
                rt.activity = LiveActivity::Thinking;
            }
            LiveVoiceServerMessage::Audio {
                pcm,
                item_id,
                content_index,
            } => rt.play(&pcm, item_id, content_index),
            LiveVoiceServerMessage::Transcript {
                role,
                text,
                finalized,
                item_id,
                replace,
            } => {
                if role == LiveVoiceTranscriptRole::User {
                    rt.last_human_ms = memory::now_ms();
                }
                if let Some(redial) = &mut rt.redial {
                    redial.settled();
                }
                self.apply_transcript(role, text, finalized, item_id, replace);
            }
            LiveVoiceServerMessage::ItemOrder {
                item_id,
                previous_item_id,
            } => self.order_item(item_id, previous_item_id),
            LiveVoiceServerMessage::TurnComplete { thinking } => {
                rt.response_open = false;
                rt.item_open = false;
                rt.silence_gemini_reply = false;
                rt.gemini_thinking = thinking;
                // Turn completion ends generation; playback may still be queued on the device.
                if !rt.playing && !rt.response_spoken {
                    rt.activity = rt.resting_activity(thinking);
                }
            }
            LiveVoiceServerMessage::Interrupted => self.interrupt(false),
            LiveVoiceServerMessage::ToolCancel { id } => {
                if rt.seen_calls.len() < LIVE_VOICE_MAX_CALLS {
                    rt.seen_calls.insert(id);
                }
            }
            LiveVoiceServerMessage::Activity => {
                rt.last_human_ms = memory::now_ms();
            }
            LiveVoiceServerMessage::Waiting { active } => {
                rt.waiting_for_agent = active;
            }
            LiveVoiceServerMessage::ToolCall { .. } => {}
        }
    }
}

impl ActiveRuntime {
    /// The user may have opened another conversation since `start` was sent.
    fn tell_conversation(&self) {
        if let LiveVoiceClientMessage::StartDirect {
            conversation: Some(open),
            ..
        } = &self.start
        {
            let _ = self.socket.send(&LiveVoiceClientMessage::Conversation {
                session: open.clone(),
            });
        }
    }

    fn resting_activity(&self, thinking: bool) -> LiveActivity {
        if thinking {
            LiveActivity::Thinking
        } else {
            LiveActivity::Listening
        }
    }

    fn play(&mut self, pcm: &str, item_id: Option<String>, content_index: Option<u32>) {
        if self.discard_response || self.silence_gemini_reply {
            return;
        }
        let Ok(decoded) = STANDARD.decode(pcm) else {
            return;
        };
        let len = decoded.len() as u64;
        if item_id.is_some() && self.queued_bytes == 0 {
            // A flush can still report completed buffers before the next enqueue.
            self.audio.reset_played_bytes();
        }
        let queued = self.audio.play_pcm(decoded);
        if let Some(item) = item_id {
            if !queued {
                return;
            }
            if self.active_item_id.as_deref() != Some(item.as_str()) {
                self.active_item_id = Some(item);
                // The device completes FIFO buffers asynchronously across item boundaries.
                self.item_start_bytes = self.queued_bytes;
            }
            self.item_open = true;
            self.active_content_index = content_index.unwrap_or(0);
            self.queued_bytes = self.queued_bytes.saturating_add(len);
        }
        self.response_open = true;
        self.response_spoken = true;
        self.activity = LiveActivity::Speaking;
    }
}

fn capture_stop_reason(error: CaptureError) -> LiveStopReason {
    match error {
        CaptureError::PermissionDenied => LiveStopReason::Permission,
        CaptureError::Unavailable => LiveStopReason::MicrophoneUnavailable,
        _ => LiveStopReason::Device,
    }
}
