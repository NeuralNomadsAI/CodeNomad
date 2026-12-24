//! Single-active read-aloud playback for completed assistant messages, with the server's voice or
//! the device's, plus Classic Conversation Mode auto-reading queue with global pause/stop controls.
use std::{
    collections::{HashSet, VecDeque},
    rc::{Rc, Weak},
};

#[cfg(test)]
use codenomad_client::{Receiver, bounded};
use codenomad_client::{Sender, TryRecvError, speech::SpeechApiError};

use super::message_actions::ReturnFocus;
use crate::{
    State,
    platform::{
        self,
        speech::{PlaybackHandle, PlaybackOutcome, choice::Voice, playback},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MessagePlaybackState {
    Idle,
    Loading,
    Playing,
}

struct PendingSynthesis {
    message_id: String,
    return_focus: Option<ReturnFocus>,
    scope: Weak<()>,
    cancel: Sender<()>,
    replies: playback::Replies,
}

struct ActivePlayback {
    message_id: String,
    return_focus: Option<ReturnFocus>,
    scope: Weak<()>,
    handle: PlaybackHandle,
}

#[derive(Default)]
pub(crate) struct Playback {
    synthesizing: Option<PendingSynthesis>,
    playing: Option<ActivePlayback>,
    pub(crate) conversation_mode: bool,
    pub(crate) conversation_paused: bool,
    conversation_session: Option<(String, String)>,
    conversation_was_paging: bool,
    conversation_history_detached: bool,
    spoken_ids: HashSet<String>,
    queue: VecDeque<(String, String)>,
}

impl Playback {
    fn observe_completed(&mut self, rows: &[crate::history::Row], enqueue: bool) -> bool {
        let before = self.queue.len();
        for row in rows {
            if row.role != "assistant" || !row.completed || self.spoken_ids.contains(&row.id) {
                continue;
            }
            self.spoken_ids.insert(row.id.clone());
            if enqueue {
                let summary = extract_conversation_spoken_text(&row_speak_text(row));
                if !summary.is_empty() {
                    self.queue.push_back((row.id.clone(), summary));
                }
            }
        }
        // Every poll scans the whole window. Evicting a loaded ID would replay that reply.
        if self.spoken_ids.len() > crate::history::MAX_ROWS.max(rows.len()) + self.queue.len() {
            let mut keep: HashSet<_> = rows.iter().map(|row| row.id.as_str()).collect();
            keep.extend(self.queue.iter().map(|(id, _)| id.as_str()));
            self.spoken_ids.retain(|id| keep.contains(id.as_str()));
        }
        self.queue.len() != before
    }

    pub(crate) fn state_for(&self, message_id: &str) -> MessagePlaybackState {
        if self
            .synthesizing
            .as_ref()
            .is_some_and(|p| p.message_id == message_id)
        {
            return MessagePlaybackState::Loading;
        }
        if self
            .playing
            .as_ref()
            .is_some_and(|p| p.message_id == message_id)
        {
            return MessagePlaybackState::Playing;
        }
        MessagePlaybackState::Idle
    }

    pub(crate) fn is_active(&self) -> bool {
        self.synthesizing.is_some() || self.playing.is_some()
    }

    pub(crate) fn has_active_or_queued(&self) -> bool {
        self.is_active() || !self.queue.is_empty()
    }

    pub(crate) fn stop_active(&mut self) -> bool {
        let mut changed = false;
        if let Some(pending) = self.synthesizing.take() {
            pending.cancel.close();
            changed = true;
        }
        if let Some(mut active) = self.playing.take() {
            active.handle.stop();
            changed = true;
        }
        changed
    }

    pub(crate) fn stop(&mut self) -> bool {
        let mut changed = self.stop_active();
        if !self.queue.is_empty() {
            self.queue.clear();
            changed = true;
        }
        changed
    }

    pub(crate) fn disable_conversation_mode(&mut self) -> bool {
        let mut changed = self.stop();
        if self.conversation_mode || self.conversation_paused {
            self.conversation_mode = false;
            self.conversation_paused = false;
            self.conversation_session = None;
            self.conversation_was_paging = false;
            self.conversation_history_detached = false;
            self.spoken_ids.clear();
            changed = true;
        }
        changed
    }

    #[cfg(test)]
    pub(crate) fn fixture_synthesizing(
        &mut self,
        message_id: impl Into<String>,
        scope: Weak<()>,
        replies: playback::Replies,
    ) -> Receiver<()> {
        let (cancel, cancelled) = bounded(1);
        self.synthesizing = Some(PendingSynthesis {
            message_id: message_id.into(),
            return_focus: None,
            scope,
            cancel,
            replies,
        });
        cancelled
    }
}

fn active_session_key(s: &State) -> Option<(String, String)> {
    s.composer
        .picker
        .backend()
        .map(|b| (b.workspace.clone(), b.session.clone()))
}

fn seed_existing_completed(s: &mut State) {
    s.transcript_display
        .messages
        .speech
        .observe_completed(&s.messages, false);
}

pub(crate) fn stop(s: &mut State) -> bool {
    s.transcript_display.messages.speech.stop()
}

pub(crate) fn is_conversation_mode(s: &State) -> bool {
    s.transcript_display.messages.speech.conversation_mode
}

pub(crate) fn toggle_conversation_mode(s: &mut State) -> bool {
    if s.transcript_display.messages.speech.conversation_mode {
        return s
            .transcript_display
            .messages
            .speech
            .disable_conversation_mode();
    }
    if !s.composer.voice.tts_available(s) {
        return false;
    }
    let session = active_session_key(s);
    s.transcript_display.messages.speech.stop();
    s.transcript_display.messages.speech.spoken_ids.clear();
    s.transcript_display.messages.speech.conversation_session = session;
    s.transcript_display.messages.speech.conversation_was_paging = s.paging;
    s.transcript_display
        .messages
        .speech
        .conversation_history_detached = s.history_detached;
    // Mark already-present completed assistant messages as seen so enabling conversation mode
    // only speaks new assistant replies arriving afterwards.
    seed_existing_completed(s);
    s.transcript_display.messages.speech.conversation_mode = true;
    s.transcript_display.messages.speech.conversation_paused = false;
    true
}

pub(crate) fn toggle_conversation_pause(s: &mut State) {
    let pb = &mut s.transcript_display.messages.speech;
    if !pb.conversation_mode {
        return;
    }
    if pb.conversation_paused {
        pb.conversation_paused = false;
    } else {
        pb.conversation_paused = true;
        pb.stop_active();
    }
}

/// Extracts a leading ```` ```spoken ... ``` ```` summary block matching Legacy
/// `conversation-speech.ts` (`LEADING_SPOKEN_BLOCK_REGEX`, case-insensitive, `\r?\n`).
/// Returns an empty string when no leading spoken block is present — never falls back to reading
/// the entire reply aloud.
pub(crate) fn extract_conversation_spoken_text(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let Some(after_ticks) = trimmed.strip_prefix("```") else {
        return String::new();
    };
    let Some(tag) = after_ticks.get(..6) else {
        return String::new();
    };
    if !tag.eq_ignore_ascii_case("spoken") {
        return String::new();
    }
    let after_tag = &after_ticks[6..];
    let Some(nl) = after_tag.find('\n') else {
        return String::new();
    };
    let header_rest = after_tag[..nl].trim_end_matches('\r');
    if !header_rest.chars().all(|c| c.is_whitespace()) {
        return String::new();
    }
    let body = &after_tag[nl..];
    for (end, fence) in body.match_indices("\n```") {
        let rest = &body[end + fence.len()..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return body[..end].trim().to_owned();
        }
    }
    String::new()
}

fn row_speak_text(row: &crate::history::Row) -> String {
    let text = row
        .parts
        .iter()
        .filter_map(|p| match p {
            codenomad_client::content::Part::Text(body) if !body.text.trim().is_empty() => {
                Some(body.text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.is_empty() {
        row.body.clone()
    } else {
        text
    }
}

fn start_synthesis(
    s: &mut State,
    message_id: String,
    text: String,
    return_focus: Option<ReturnFocus>,
) -> bool {
    if text.trim().is_empty() || s.composer.voice.is_recording() {
        return false;
    }
    let Some(voice) = s.composer.voice.reading_voice(s) else {
        return false;
    };
    let server = voice == Voice::Server;
    let backend = s.composer.picker.backend().cloned().filter(|_| server);
    if server && backend.is_none() {
        return false;
    }

    s.transcript_display.messages.speech.stop_active();
    let (cancel, replies) = match backend {
        Some(backend) => playback::synthesize(
            backend,
            text,
            crate::settings::speech_tts_format(s),
            crate::settings::speech_playback_mode(s),
            s.wake.clone(),
        ),
        None => {
            playback::synthesize_device(text, crate::settings::selected_locale(s), s.wake.clone())
        }
    };
    let scope = Rc::downgrade(&s.input_scope);
    s.transcript_display.messages.speech.synthesizing = Some(PendingSynthesis {
        message_id,
        return_focus,
        scope,
        cancel,
        replies,
    });

    true
}

pub(super) fn toggle(s: &mut State, message_id: String, text: String, return_focus: ReturnFocus) {
    let current = s.transcript_display.messages.speech.state_for(&message_id);
    if current != MessagePlaybackState::Idle {
        s.transcript_display.messages.speech.stop();
        return;
    }
    let _ = start_synthesis(s, message_id, text, Some(return_focus));
}

pub(crate) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    let current_scope = Rc::downgrade(&s.input_scope);
    let in_launcher = s.screen.is_launcher();

    if let Some(pending) = &s.transcript_display.messages.speech.synthesizing {
        if in_launcher || !pending.scope.ptr_eq(&current_scope) {
            s.transcript_display.messages.speech.stop();
            return true;
        }
        let reply = pending.replies.try_recv();
        if let Ok(result) = reply {
            let pending = s
                .transcript_display
                .messages
                .speech
                .synthesizing
                .take()
                .unwrap();
            let scope = s.input_scope.clone();
            let return_focus = pending.return_focus;
            match platform::speech::play_audio(result, s.wake.clone()) {
                Ok(handle) => {
                    s.transcript_display.messages.speech.playing = Some(ActivePlayback {
                        message_id: pending.message_id,
                        return_focus,
                        scope: pending.scope,
                        handle,
                    });
                }
                Err(SpeechApiError::NotConfigured | SpeechApiError::Unsupported) => {
                    s.transcript_display.messages.set_error(
                        &scope,
                        "messageItem.actions.speak.error.title",
                        "messageItem.actions.speak.error.unavailable",
                        return_focus,
                    );
                }
                Err(_) => {
                    s.transcript_display.messages.set_error(
                        &scope,
                        "messageItem.actions.speak.error.title",
                        "messageItem.actions.speak.error.generate",
                        return_focus,
                    );
                }
            }
            changed = true;
        } else if let Err(TryRecvError::Closed) = reply {
            s.transcript_display.messages.speech.synthesizing = None;
            changed = true;
        }
    }

    if let Some(active) = &s.transcript_display.messages.speech.playing {
        if in_launcher || !active.scope.ptr_eq(&current_scope) {
            s.transcript_display.messages.speech.stop();
            return true;
        }
        let reply = active.handle.done.try_recv();
        if let Ok(outcome) = reply {
            let return_focus = active.return_focus.clone();
            s.transcript_display.messages.speech.playing = None;
            if outcome == PlaybackOutcome::Failed {
                let scope = s.input_scope.clone();
                s.transcript_display.messages.set_error(
                    &scope,
                    "messageItem.actions.speak.error.title",
                    "messageItem.actions.speak.error.generate",
                    return_focus,
                );
            }
            changed = true;
        } else if let Err(TryRecvError::Closed) = reply {
            s.transcript_display.messages.speech.playing = None;
            changed = true;
        }
    }

    // Classic Conversation Mode: auto-enqueue newly completed assistant replies in the active
    // non-child session only, never re-reading historical messages on session switch or paging.
    if s.transcript_display.messages.speech.conversation_mode && !in_launcher {
        let current_session = active_session_key(s);
        let session_changed =
            s.transcript_display.messages.speech.conversation_session != current_session;
        let paging_settled =
            s.transcript_display.messages.speech.conversation_was_paging && !s.paging;
        let detached_changed = s
            .transcript_display
            .messages
            .speech
            .conversation_history_detached
            != s.history_detached;
        s.transcript_display.messages.speech.conversation_was_paging = s.paging;
        s.transcript_display
            .messages
            .speech
            .conversation_history_detached = s.history_detached;

        if session_changed {
            changed |= s.transcript_display.messages.speech.stop();
            s.transcript_display.messages.speech.spoken_ids.clear();
            s.transcript_display.messages.speech.conversation_session = current_session;
            seed_existing_completed(s);
        } else if paging_settled || detached_changed || s.paging || s.history_detached {
            // Historical pages or detached history views must never be spoken aloud.
            seed_existing_completed(s);
        } else if s.active_is_child(s.agent.as_ref()) {
            seed_existing_completed(s);
        } else if s.composer.voice.is_recording() || s.on_voice_call() {
            changed |= s.transcript_display.messages.speech.stop_active();
        } else {
            changed |= s
                .transcript_display
                .messages
                .speech
                .observe_completed(&s.messages, true);

            if !s.transcript_display.messages.speech.conversation_paused
                && !s.transcript_display.messages.speech.is_active()
                && !s
                    .transcript_display
                    .messages
                    .error_dialog_open(&s.input_scope)
                && let Some((id, text)) = s.transcript_display.messages.speech.queue.pop_front()
            {
                let _ = start_synthesis(s, id, text, None);
                changed = true;
            }
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_keeps_resident_history_silent_as_the_window_changes() {
        let reply = |id: usize| -> crate::history::Row {
            crate::Message {
                id: id.to_string(),
                role: "assistant".into(),
                completed: true,
                body: format!("```spoken\nReply {id}\n```"),
                usage: None,
                parts: Vec::new(),
            }
            .into()
        };
        let mut s = crate::init();
        let speech = &mut s.transcript_display.messages.speech;
        speech.conversation_mode = true;
        speech.conversation_paused = true;
        s.messages = (0..513).map(reply).collect();
        seed_existing_completed(&mut s);
        poll(&mut s);
        poll(&mut s);
        assert!(s.transcript_display.messages.speech.queue.is_empty());

        s.paging = true;
        s.messages
            .extend((513..crate::history::MAX_ROWS).map(reply));
        poll(&mut s);
        s.paging = false;
        poll(&mut s);
        poll(&mut s);
        assert!(s.transcript_display.messages.speech.queue.is_empty());

        // The oldest reply stays loaded while another leaves the window.
        s.messages.pop();
        s.messages.push(reply(crate::history::MAX_ROWS));
        poll(&mut s);
        poll(&mut s);
        let queue = &s.transcript_display.messages.speech.queue;
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].0, crate::history::MAX_ROWS.to_string());
        stop(&mut s);
        poll(&mut s);
        let seen = &s.transcript_display.messages.speech.spoken_ids;
        assert_eq!(seen.len(), crate::history::MAX_ROWS);
        assert!(seen.contains("0"));
        assert!(!seen.contains(&(crate::history::MAX_ROWS - 1).to_string()));
        poll(&mut s);
        assert!(s.transcript_display.messages.speech.queue.is_empty());
    }

    #[test]
    fn child_snapshot_suppresses_automatic_speech_before_the_catalogue_arrives() {
        let mut s = crate::init();
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("child"));
        agent.is_child = true;
        s.agent = Some(agent);
        let speech = &mut s.transcript_display.messages.speech;
        speech.conversation_mode = true;
        speech.conversation_paused = true;
        s.messages.push(
            crate::Message {
                id: "answer".into(),
                role: "assistant".into(),
                completed: true,
                body: "```spoken\nchild only\n```".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
        poll(&mut s);
        assert!(s.transcript_display.messages.speech.queue.is_empty());
        assert!(
            s.transcript_display
                .messages
                .speech
                .spoken_ids
                .contains("answer")
        );
    }

    #[test]
    fn audit_chat_empty_spoken_block_never_reads_the_following_reply() {
        let reply = "```spoken\n```\n\nDetailed reply.\n\n```rust\nfn main() {}\n```";
        assert_eq!(extract_conversation_spoken_text(reply), "");
    }

    #[test]
    fn extract_conversation_spoken_text_requires_leading_spoken_block() {
        let with_spoken = "```spoken\nAll tests passed.\n```\n\nDetailed diff below.";
        assert_eq!(
            extract_conversation_spoken_text(with_spoken),
            "All tests passed."
        );

        let with_crlf_mixed_case = "  ```SpOkEn  \r\nReady to merge.\r\n```\r\nMore text";
        assert_eq!(
            extract_conversation_spoken_text(with_crlf_mixed_case),
            "Ready to merge."
        );

        let plain = "  Build succeeded with zero warnings.  ";
        assert_eq!(extract_conversation_spoken_text(plain), "");

        let non_leading = "Intro\n```spoken\nNot leading\n```";
        assert_eq!(extract_conversation_spoken_text(non_leading), "");
    }
}
