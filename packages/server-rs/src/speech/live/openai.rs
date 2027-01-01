//! OpenAI Realtime (`v1/realtime`) protocol translation for `VoiceProviderProtocol`.
use serde_json::{Map, Value, json};

use super::{
    contract::{
        LIVE_VOICE_MAX_CALLS, LIVE_VOICE_OUTPUT_RATE as OUTPUT_RATE, LiveVoiceEndReason, pcm_bytes_str,
        valid_identifier,
    },
    errors::{ErrorClass, classify_openai_error},
    protocol::{Floor, OutputPart, ProtocolAction, State, VoiceProviderProtocol, tool_description, tool_parameters},
};

impl VoiceProviderProtocol {
    pub(super) fn configure_openai(&mut self, actions: &mut Vec<ProtocolAction>) {
        self.state = State::Configuring;
        let format = json!({ "type": "audio/pcm", "rate": OUTPUT_RATE });
        let voice = self.voice.as_deref().unwrap_or("marin");
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|name| {
                json!({
                    "type": "function",
                    "name": name,
                    "description": tool_description(name),
                    "parameters": tool_parameters(name),
                })
            })
            .collect();
        actions.push(ProtocolAction::SendUpstream(json!({
            "type": "session.update",
            "session": {
                "type": "realtime",
                "output_modalities": ["audio"],
                "audio": {
                    "input": {
                        "format": format,
                        "transcription": { "model": "gpt-transcribe" },
                        "turn_detection": {
                            "type": "server_vad",
                            "prefix_padding_ms": 500,
                            "create_response": true,
                            "interrupt_response": true,
                        },
                    },
                    "output": { "format": format, "voice": voice },
                },
                "tools": tools,
                "tool_choice": "auto",
                "instructions": self.instructions,
            }
        })));
    }

    pub(super) fn send_openai_tool_output(&self, id: &str, output: &str, actions: &mut Vec<ProtocolAction>) {
        actions.push(ProtocolAction::SendUpstream(json!({
            "type": "conversation.item.create",
            "item": { "type": "function_call_output", "call_id": id, "output": output }
        })));
    }

    pub(super) fn cancel_openai_tool(&mut self, id: &str, actions: &mut Vec<ProtocolAction>) {
        let id_val = Value::String(id.to_owned());
        self.cancel_tool(Some(&id_val), actions);
        if !self.stopped {
            self.send_openai_tool_output(id, "Interrupted by the user.", actions);
        }
    }

    pub(super) fn interrupt_openai(&mut self, response_id: Option<&str>, actions: &mut Vec<ProtocolAction>) -> bool {
        let Some(rid) = response_id else {
            return false;
        };
        if self.interrupted_responses.contains(rid) {
            return false;
        }
        if self.interrupted_responses.len() >= LIVE_VOICE_MAX_CALLS {
            self.stop(LiveVoiceEndReason::Limit, actions);
            return false;
        }
        self.interrupted_responses.insert(rid.to_owned());
        let to_cancel: Vec<String> = self
            .pending_order
            .iter()
            .filter(|id| self.pending.get(*id).is_some_and(|c| c.response_id.as_deref() == Some(rid)))
            .cloned()
            .collect();
        for id in to_cancel {
            self.cancel_openai_tool(&id, actions);
        }
        true
    }

    fn order_item(item_id: Option<&Value>, previous_item_id: Option<&Value>, actions: &mut Vec<ProtocolAction>) {
        let Some(id) = valid_identifier(item_id) else {
            return;
        };
        if previous_item_id.and_then(Value::as_str) == Some(id) {
            return;
        }
        match previous_item_id {
            Some(Value::Null) => {
                actions.push(ProtocolAction::EmitClient(json!({
                    "type": "item-order",
                    "itemId": id,
                    "previousItemId": Value::Null,
                })));
            }
            Some(prev) if valid_identifier(Some(prev)).is_some() => {
                actions.push(ProtocolAction::EmitClient(json!({
                    "type": "item-order",
                    "itemId": id,
                    "previousItemId": prev,
                })));
            }
            None => {
                actions.push(ProtocolAction::EmitClient(json!({ "type": "item-order", "itemId": id })));
            }
            Some(_) => {}
        }
    }

    pub(super) fn from_openai(&mut self, event: &Map<String, Value>, actions: &mut Vec<ProtocolAction>) {
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return;
        };
        if kind == "session.created"
            && self.state == State::Connecting
            && event.get("session").and_then(Value::as_object).is_some()
        {
            self.configure_openai(actions);
            return;
        }
        if kind == "session.updated" && event.get("session").and_then(Value::as_object).is_some() {
            self.ready(actions);
            return;
        }
        if self.state != State::Ready {
            return;
        }
        let item_id = event.get("item_id");
        let response_id = event.get("response_id");
        match kind {
            "input_audio_buffer.speech_started" => {
                self.user_speaking = true;
                actions.push(ProtocolAction::SpeechActivity { human: true });
                let target = self.active_response.clone().or_else(|| self.playing_response.clone());
                self.interrupt_openai(target.as_deref(), actions);
                actions.push(ProtocolAction::EmitClient(json!({ "type": "interrupted" })));
            }
            "input_audio_buffer.speech_stopped" => {
                self.user_speaking = false;
                self.floor = Floor::Awaited;
                actions.push(ProtocolAction::SpeechActivity { human: true });
            }
            "input_audio_buffer.committed" => {
                Self::order_item(item_id, event.get("previous_item_id"), actions);
            }
            "conversation.item.added" | "conversation.item.created" => {
                let id = event.get("item").and_then(Value::as_object).and_then(|i| i.get("id"));
                Self::order_item(id, event.get("previous_item_id"), actions);
            }
            "conversation.item.input_audio_transcription.delta" => {
                Self::emit_transcript("user", event.get("delta"), false, item_id, false, actions);
            }
            "conversation.item.input_audio_transcription.completed" => {
                Self::emit_transcript("user", event.get("transcript"), true, item_id, true, actions);
            }
            "response.output_audio_transcript.delta" | "response.output_audio_transcript.done" => {
                if let Some(rid) = valid_identifier(response_id)
                    && !self.interrupted_responses.contains(rid)
                {
                    let finalized = kind.ends_with(".done");
                    let body = if finalized { event.get("transcript") } else { event.get("delta") };
                    Self::emit_transcript("assistant", body, finalized, item_id, finalized, actions);
                }
            }
            "response.created" => {
                if let Some(id) =
                    event.get("response").and_then(Value::as_object).and_then(|r| valid_identifier(r.get("id")))
                {
                    self.floor = Floor::Assistant;
                    self.active_response = Some(id.to_owned());
                    self.playing_response = Some(id.to_owned());
                    actions.push(ProtocolAction::EmitClient(json!({ "type": "thinking", "responseId": id })));
                }
            }
            "response.output_audio.delta" => {
                let Some(iid) = valid_identifier(item_id).map(str::to_owned) else {
                    return;
                };
                let Some(rid) = valid_identifier(response_id).map(str::to_owned) else {
                    return;
                };
                let index = match event.get("content_index") {
                    Some(v) if v.as_u64().is_some_and(|n| n <= 32) => v.as_u64().unwrap() as u32,
                    Some(v)
                        if v.as_f64().is_some_and(|f| f.is_finite() && f >= 0.0 && f <= 32.0 && f.fract() == 0.0) =>
                    {
                        v.as_f64().unwrap() as u32
                    }
                    _ => return,
                };
                let Some(pcm) = self.check_audio(event.get("delta"), actions) else {
                    return;
                };
                if self.interrupted_responses.contains(&rid) {
                    return;
                }
                self.playing_response = Some(rid);
                let delta_bytes = pcm_bytes_str(&pcm);
                if let Some(prior) = self.output_parts.get_mut(&iid) {
                    if prior.index != index || prior.truncated {
                        return;
                    }
                    prior.bytes = prior.bytes.saturating_add(delta_bytes);
                } else {
                    self.output_parts.insert(iid.clone(), OutputPart { index, bytes: delta_bytes, truncated: false });
                }
                actions.push(ProtocolAction::EmitClient(json!({
                    "type": "audio",
                    "pcm": pcm,
                    "itemId": iid,
                    "contentIndex": index,
                })));
            }
            "response.done" => {
                let Some(response) = event.get("response").and_then(Value::as_object) else {
                    self.stop(LiveVoiceEndReason::ProviderError, actions);
                    return;
                };
                let Some(rid) = valid_identifier(response.get("id")).map(str::to_owned) else {
                    self.stop(LiveVoiceEndReason::ProviderError, actions);
                    return;
                };
                if self.active_response.as_deref() == Some(rid.as_str()) {
                    self.active_response = None;
                    self.floor = Floor::Free;
                }
                self.completed_responses.insert(rid.clone());
                let status = response.get("status").and_then(Value::as_str);
                if status == Some("failed") {
                    let err = response
                        .get("status_details")
                        .and_then(|details| details.get("error"))
                        .and_then(Value::as_object);
                    match err.map(classify_openai_error).unwrap_or(ErrorClass::Fatal) {
                        ErrorClass::BenignRace if !self.error_breaker.trip(std::time::Instant::now()) => {}
                        ErrorClass::Reconnectable => {
                            self.stop(LiveVoiceEndReason::ProviderDisconnected, actions);
                            return;
                        }
                        ErrorClass::BenignRace | ErrorClass::Fatal => {
                            self.stop(LiveVoiceEndReason::ProviderError, actions);
                            return;
                        }
                    }
                }
                if (status == Some("completed") || self.interrupted_responses.contains(&rid))
                    && let Some(output) = response.get("output").and_then(Value::as_array)
                {
                    for raw in output {
                        let Some(item) = raw.as_object() else { continue };
                        if item.get("type").and_then(Value::as_str) != Some("function_call")
                            || item.get("status").and_then(Value::as_str) != Some("completed")
                        {
                            continue;
                        }
                        let Some(arg_str) =
                            item.get("arguments").and_then(Value::as_str).filter(|s| s.encode_utf16().count() <= 8192)
                        else {
                            self.stop(LiveVoiceEndReason::ProviderError, actions);
                            return;
                        };
                        let Ok(args) = serde_json::from_str::<Value>(arg_str) else {
                            self.stop(LiveVoiceEndReason::ProviderError, actions);
                            return;
                        };
                        self.call_tool(item.get("call_id"), item.get("name"), Some(&args), Some(&rid), actions);
                        if self.stopped {
                            return;
                        }
                    }
                }
                actions.push(ProtocolAction::EmitClient(json!({ "type": "turn-complete" })));
            }
            _ => {}
        }
    }
}
