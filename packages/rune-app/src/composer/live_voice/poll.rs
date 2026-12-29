use codenomad_client::{
    TryRecvError, bounded,
    live_voice::LiveVoiceTool,
    settings::speech::{
        SpeechCapabilities, VoiceConversationEngine, read_desktop_voice_conversation_engine,
    },
};
use rune::Tx;
use serde_json::json;

use super::{
    LivePhase, Owner, TranscriptRole,
    availability::{current_session_status, current_session_title, engine_origin, relayed},
    memory::MemoryScope,
    session::dismiss_inner,
};
use crate::{State, platform};

#[cfg(test)]
pub(crate) fn last_reply_tool_for_test(s: &mut State) -> String {
    execute_tool(s, LiveVoiceTool::GetLastReply, &mut Tx::default()).0
}

fn execute_tool(s: &mut State, tool: LiveVoiceTool, tx: &mut Tx) -> (String, Option<String>) {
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
        LiveVoiceTool::SendToAgent { text } => {
            match super::super::actions::send_voice_prompt(s, &text) {
                Ok(delivery) => {
                    crate::chat::reader::follow_sent(s, tx);
                    (json!({ "delivery": delivery }).to_string(), Some(text))
                }
                Err(msg) => (json!({ "error": msg }).to_string(), None),
            }
        }
    }
}

fn poll_engine_selection(s: &mut State, caps: Option<&SpeechCapabilities>) -> bool {
    let mut changed = false;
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
    let caps = super::super::speech::loaded_capabilities(s).cloned();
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

    // Dismiss live voice (Consent, Starting, Live, or Ended) if target session, binding, engine, or launcher state changed.
    if s.composer.live_voice.phase != LivePhase::Closed
        && s.composer
            .live_voice
            .open_context
            .as_ref()
            .is_none_or(|ctx| !ctx.matches(s))
    {
        s.composer.live_voice.clear_memory();
        dismiss_inner(s, Some(tx));
        return true;
    }

    if s.composer.live_voice.phase == LivePhase::Closed && s.composer.live_voice.last_call.is_some()
    {
        let scope = (!s.screen.is_launcher())
            .then(|| s.composer.picker.backend())
            .flatten()
            .and_then(|backend| MemoryScope::for_call(Owner::Session, backend));
        s.composer.live_voice.retain_memory(scope.as_ref());
    }

    let (moved, calls) = s.composer.live_voice.pump();
    changed |= moved;
    for call in calls {
        if !s.composer.live_voice.accept_call(&call) {
            continue;
        }
        let (output, sent_text) = execute_tool(s, call.tool.clone(), tx);
        let live = &mut s.composer.live_voice;
        if let Some(text) = sent_text {
            live.append_row(TranscriptRole::Sent, text, true, None);
        }
        live.answer_call(call, output);
    }

    changed
}
