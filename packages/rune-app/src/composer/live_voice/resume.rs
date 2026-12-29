//! Keeps a call going through a network cut or the provider's own time limit: the microphone
//! stays open while a new connection takes over, told what was said so far.
use std::time::Duration;

use codenomad_client::{
    Receiver, TryRecvError, Wake, bounded,
    live_voice::{LIVE_VOICE_WORK_IDLE_MS, LiveVoiceClientMessage, LiveVoiceCloseReason},
    runtime,
};

use super::{
    ActiveRuntime, LiveActivity, LivePhase, LiveVoice, TranscriptRole, TranscriptRow,
    guard::InterruptedResponses, memory, runtime::dial,
};
use crate::{backend::Backend, platform};

pub(super) enum ResumeOutcome {
    Reconnecting,
    CeilingReached,
    Stop,
}

/// Seconds before each new attempt, until someone is heard again.
const WAITS: [u64; 6] = [0, 1, 2, 4, 8, 15];
const HISTORY_BYTES: usize = 12 * 1024;

pub(super) struct Redial {
    backend: Backend,
    wake: Wake,
    attempts: usize,
    resumed: bool,
    due: Option<Receiver<()>>,
}

impl Redial {
    pub(super) fn new(backend: &Backend, wake: &Wake) -> Self {
        Self {
            backend: backend.clone(),
            wake: wake.clone(),
            attempts: 0,
            resumed: false,
            due: None,
        }
    }

    /// Whether the last connection is gone and the next one not opened yet.
    pub(super) fn waiting(&self) -> bool {
        self.due.is_some()
    }

    /// The new connection works.
    pub(super) fn settled(&mut self) {
        self.attempts = 0;
    }
}

impl LiveVoice {
    pub(super) fn ceiling_elapsed(rt: &ActiveRuntime) -> bool {
        memory::now_ms().saturating_sub(rt.last_human_ms) >= LIVE_VOICE_WORK_IDLE_MS
    }

    /// Whether the call goes on after its connection closed for this reason.
    pub(super) fn resume(&mut self, reason: LiveVoiceCloseReason) -> ResumeOutcome {
        let Some(rt) = self.runtime.as_mut() else {
            return ResumeOutcome::Stop;
        };
        let elapsed = Self::ceiling_elapsed(rt);
        let Some(redial) = rt.redial.as_mut() else {
            return ResumeOutcome::Stop;
        };
        let cut = matches!(
            reason,
            LiveVoiceCloseReason::Connection
                | LiveVoiceCloseReason::SetupTimeout
                | LiveVoiceCloseReason::ProviderDisconnected
        );
        if !cut || !(rt.ready || redial.resumed) {
            return ResumeOutcome::Stop;
        }
        if elapsed {
            return ResumeOutcome::CeilingReached;
        }
        let Some(wait) = WAITS.get(redial.attempts).copied() else {
            return ResumeOutcome::Stop;
        };
        redial.attempts += 1;
        redial.resumed = true;
        let (tx, rx) = bounded(1);
        redial.due = Some(rx);
        let wake = redial.wake.clone();
        platform::spawn(async move {
            runtime::sleep(Duration::from_secs(wait)).await;
            let _ = tx.try_send(());
            wake();
        });

        // The provider starts afresh; only what the speaker still plays carries on.
        rt.ready = false;
        rt.response_open = false;
        rt.active_response_id = None;
        rt.active_item_id = None;
        rt.item_open = false;
        rt.discard_response = false;
        rt.silence_gemini_reply = false;
        rt.gemini_thinking = false;
        rt.waiting_for_agent = false;
        rt.activity = LiveActivity::Listening;
        rt.interrupted_responses = InterruptedResponses::default();
        rt.seen_calls.clear();
        rt.item_order.clear();
        self.phase = LivePhase::Starting(rt.engine);
        // The next connection may use the same item names for other sentences.
        for row in &mut self.transcript {
            row.item_id = None;
            row.finalized = true;
        }
        ResumeOutcome::Reconnecting
    }

    /// Opens the next connection once its wait is over.
    pub(super) fn redial(&mut self) -> bool {
        let Some(rt) = self.runtime.as_mut() else {
            return false;
        };
        let Some(redial) = rt.redial.as_mut() else {
            return false;
        };
        let due = redial
            .due
            .as_ref()
            .is_some_and(|due| !matches!(due.try_recv(), Err(TryRecvError::Empty)));
        if due {
            redial.due = None;
            rt.socket = dial(&redial.backend, rt.engine, &redial.wake);
        }
        due
    }

    /// The first message of a connection.
    pub(super) fn opening(&self, rt: &ActiveRuntime) -> LiveVoiceClientMessage {
        if rt.redial.as_ref().is_some_and(|redial| redial.resumed) {
            let mut start = rt.start.clone();
            match &mut start {
                LiveVoiceClientMessage::Start { memory, .. }
                | LiveVoiceClientMessage::StartDirect { memory, .. } => {
                    *memory = None;
                }
                _ => {}
            }
            LiveVoiceClientMessage::Resume {
                start: Box::new(start),
                history: history(&self.transcript),
            }
        } else {
            rt.start.clone()
        }
    }
}

/// The end of the conversation, for the model that takes it over.
fn history(rows: &[TranscriptRow]) -> String {
    let mut lines = Vec::new();
    let mut size = 0;
    for row in rows.iter().rev() {
        let who = match row.role {
            TranscriptRole::User => "User",
            TranscriptRole::Assistant => "Assistant",
            TranscriptRole::Sent => "Sent to the agent",
            TranscriptRole::Interrupted => continue,
        };
        let line = format!("{who}: {}", row.text.trim());
        size += line.len() + 1;
        if size > HISTORY_BYTES {
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_call_keeps_the_latest_sentences_in_order() {
        let mut live = LiveVoice::default();
        live.append_row(TranscriptRole::User, "x".repeat(4096), true, None);
        for i in 0..4 {
            live.append_row(TranscriptRole::Assistant, "y".repeat(3000), true, None);
            live.append_row(TranscriptRole::Interrupted, String::new(), true, None);
            live.append_row(TranscriptRole::User, format!("question {i}"), true, None);
        }
        let text = history(live.transcript());
        assert!(text.len() <= HISTORY_BYTES && !text.contains('x'));
        assert!(text.starts_with("Assistant: y") && text.ends_with("\nUser: question 3"));
        assert!(text.find("question 2") < text.find("question 3"));
    }

    #[test]
    fn opening_strips_memory_on_mid_call_resume_only() {
        use codenomad_client::{
            bounded,
            live_voice::{LiveVoiceContext, LiveVoiceEngine, LiveVoiceSocket},
        };
        use std::sync::Arc;

        let (_guard, _) = crate::platform::speech::live_audio::test_mock::install_mock();
        let audio = crate::platform::speech::live_audio::start_live_audio(
            16_000,
            24_000,
            false,
            Arc::new(|| {}),
        )
        .unwrap();
        let (_events, rx) = bounded(1);
        let (tx, _out) = bounded(1);
        let start = LiveVoiceClientMessage::Start {
            context: LiveVoiceContext {
                project: "demo".into(),
                branch: "main".into(),
                worktree: String::new(),
                title: "Chat".into(),
                status: "idle",
                session_id: Some("ses_a".into()),
            },
            memory: Some("User: previous call".into()),
        };
        let mut live = LiveVoice::default();
        live.begin(
            LiveVoiceEngine::GeminiLive,
            LiveVoiceSocket::from_test_channels(rx, tx),
            audio,
            start,
            None,
        );
        let backend = Backend::unauthenticated("http://127.0.0.1:19/").unwrap();
        let wake: Wake = Arc::new(|| {});
        let redial = Redial::new(&backend, &wake);
        let rt = live.runtime.as_mut().unwrap();
        rt.redial = Some(redial);
        let initial = live.opening(live.runtime.as_ref().unwrap());
        assert!(matches!(
            initial,
            LiveVoiceClientMessage::Start {
                memory: Some(ref mem),
                ..
            } if mem == "User: previous call"
        ));

        live.append_row(TranscriptRole::User, "hello".into(), true, None);
        live.runtime
            .as_mut()
            .unwrap()
            .redial
            .as_mut()
            .unwrap()
            .resumed = true;
        let resumed = live.opening(live.runtime.as_ref().unwrap());
        assert!(matches!(
            resumed,
            LiveVoiceClientMessage::Resume {
                start,
                history,
            } if matches!(*start, LiveVoiceClientMessage::Start { memory: None, .. })
                && history == "User: hello"
        ));
    }
}
