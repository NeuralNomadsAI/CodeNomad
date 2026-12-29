//! Gemini Live (`BidiGenerateContent`) protocol translation for `VoiceProviderProtocol`.
use serde_json::{Map, Value, json};

use super::{
    super::config::js_trim,
    contract::{LIVE_VOICE_TRACKED_IDS, transcript_text},
    protocol::{
        Floor, GeminiUtterance, ProtocolAction, State, VoiceProviderProtocol, tool_description, tool_parameters,
    },
};

impl VoiceProviderProtocol {
    pub(super) fn setup_gemini(&mut self, actions: &mut Vec<ProtocolAction>) {
        self.state = State::Configuring;
        let model =
            if self.model.starts_with("models/") { self.model.clone() } else { format!("models/{}", self.model) };
        let voice_name = self.voice.as_deref().unwrap_or("Kore");
        let declarations: Vec<Value> = self
            .tools
            .iter()
            .map(|name| {
                json!({
                    "name": name,
                    "description": tool_description(name),
                    "parametersJsonSchema": tool_parameters(name),
                })
            })
            .collect();
        actions.push(ProtocolAction::SendUpstream(json!({
            "setup": {
                "model": model,
                "generationConfig": {
                    "responseModalities": ["AUDIO"],
                    "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice_name } } },
                },
                // Keep Gemini's default VAD: its prefixPaddingMs delays barge-in and can drop short words.
                "realtimeInputConfig": { "activityHandling": "START_OF_ACTIVITY_INTERRUPTS" },
                "inputAudioTranscription": {},
                "outputAudioTranscription": {},
                "systemInstruction": { "parts": [{ "text": self.instructions }] },
                "tools": [{ "functionDeclarations": declarations }],
            }
        })));
    }

    fn parse_gemini_offset_ns(value: Option<&Value>) -> Option<u64> {
        let raw = value?.as_str()?.strip_suffix('s')?;
        let (secs, frac) = match raw.split_once('.') {
            Some((s, f)) => (s, Some(f)),
            None => (raw, None),
        };
        if secs.is_empty() || secs.len() > 9 || !secs.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let s_num: u64 = secs.parse().ok()?;
        let ns_num: u64 = match frac {
            None => 0,
            Some(f) if !f.is_empty() && f.len() <= 9 && f.bytes().all(|b| b.is_ascii_digit()) => {
                let mut padded = [b'0'; 9];
                padded[..f.len()].copy_from_slice(f.as_bytes());
                std::str::from_utf8(&padded).ok()?.parse().ok()?
            }
            Some(_) => return None,
        };
        s_num.checked_mul(1_000_000_000)?.checked_add(ns_num)
    }

    fn start_gemini_input(&mut self, offset_ns: Option<u64>, actions: &mut Vec<ProtocolAction>) {
        if let Some(current) = self.gemini_utterances.get_mut(&self.gemini_input_seq) {
            if current.text && !current.finalized {
                let item = Value::String(current.id.clone());
                Self::emit_transcript("user", Some(&Value::String(String::new())), true, Some(&item), false, actions);
            }
            current.finalized = true;
        }
        let prev_seq = self.gemini_input_seq;
        self.gemini_sequence += 1;
        let next_seq = self.gemini_sequence;
        self.gemini_utterances
            .insert(next_seq, GeminiUtterance { id: format!("user-{next_seq}"), text: false, finalized: false });
        self.gemini_input_seq = next_seq;
        if let Some(offset) = offset_ns {
            if let Some(existing) = self.gemini_starts.iter_mut().find(|(k, _)| *k == offset) {
                let replaced = existing.1;
                existing.1 = next_seq;
                self.prune_gemini_utterance(replaced);
            } else {
                self.gemini_starts.push_back((offset, next_seq));
                if self.gemini_starts.len() > LIVE_VOICE_TRACKED_IDS
                    && let Some((_, evicted)) = self.gemini_starts.pop_front()
                {
                    self.prune_gemini_utterance(evicted);
                }
            }
        }
        self.prune_gemini_utterance(prev_seq);
    }

    fn prune_gemini_utterance(&mut self, seq: usize) {
        if seq == 0 || seq == self.gemini_input_seq {
            return;
        }
        if !self.gemini_starts.iter().any(|(_, s)| *s == seq) {
            self.gemini_utterances.remove(&seq);
        }
    }

    fn gemini_transcription(&mut self, user: &Map<String, Value>, actions: &mut Vec<ProtocolAction>) {
        let offset = Self::parse_gemini_offset_ns(user.get("startOffset"));
        let has_text = transcript_text(user.get("text")).is_some_and(|t| !js_trim(t).is_empty());
        let finished = user.get("finished").and_then(Value::as_bool) == Some(true);

        let target_seq: usize = if let Some(off) = offset
            && !self.gemini_starts.is_empty()
        {
            let mut best_seq: Option<usize> = None;
            let mut best_start = 0u64;
            for (start, seq) in &self.gemini_starts {
                if *start <= off && (best_seq.is_none() || *start >= best_start) {
                    best_start = *start;
                    best_seq = Some(*seq);
                }
            }
            match best_seq {
                Some(seq) => seq,
                None => {
                    if self.gemini_starts.len() >= LIVE_VOICE_TRACKED_IDS {
                        return;
                    }
                    0
                }
            }
        } else {
            self.gemini_input_seq
        };

        let Some(target) = self.gemini_utterances.get_mut(&target_seq) else {
            return;
        };
        if has_text {
            target.text = true;
        }
        if finished {
            target.finalized = true;
        }
        if target.text {
            let item = Value::String(target.id.clone());
            Self::emit_transcript("user", user.get("text"), target.finalized, Some(&item), false, actions);
        }
    }

    fn is_gemini_pcm_24k(mime: &str) -> bool {
        let Some((prefix, rest)) = mime.split_once(';') else {
            return false;
        };
        prefix.eq_ignore_ascii_case("audio/pcm") && rest.trim_start().eq_ignore_ascii_case("rate=24000")
    }

    pub(super) fn from_gemini(&mut self, event: &Map<String, Value>, actions: &mut Vec<ProtocolAction>) {
        if event.contains_key("goAway") {
            self.leaving = true;
            return;
        }
        if event.get("setupComplete").and_then(Value::as_object).is_some() {
            self.ready(actions);
            return;
        }
        if self.state != State::Ready {
            return;
        }
        let content = event.get("serverContent").and_then(Value::as_object);
        if let Some(cancels) = event
            .get("toolCallCancellation")
            .and_then(Value::as_object)
            .and_then(|o| o.get("ids"))
            .and_then(Value::as_array)
        {
            for id in cancels {
                self.cancel_tool(Some(id), actions);
            }
        }
        if let Some(calls) = event
            .get("toolCall")
            .and_then(Value::as_object)
            .and_then(|o| o.get("functionCalls"))
            .and_then(Value::as_array)
        {
            let empty_args = Value::Object(Map::new());
            for raw in calls {
                let value = raw.as_object();
                let args = value.and_then(|v| v.get("args")).unwrap_or(&empty_args);
                self.call_tool(
                    value.and_then(|v| v.get("id")),
                    value.and_then(|v| v.get("name")),
                    Some(args),
                    None,
                    actions,
                );
                if self.stopped {
                    return;
                }
            }
        }
        let voice_activity = event.get("voiceActivity").and_then(Value::as_object);
        let activity = voice_activity.and_then(|v| v.get("type")).and_then(Value::as_str);
        let user = content.and_then(|c| c.get("inputTranscription")).and_then(Value::as_object);
        let interim_user = content.and_then(|c| c.get("interimInputTranscription")).and_then(Value::as_object);
        let user_has_text = user.and_then(|u| transcript_text(u.get("text"))).is_some_and(|t| !js_trim(t).is_empty());
        let interim_has_text =
            interim_user.and_then(|u| transcript_text(u.get("text"))).is_some_and(|t| !js_trim(t).is_empty());
        if matches!(activity, Some("ACTIVITY_START" | "ACTIVITY_END")) || user_has_text || interim_has_text {
            self.floor = Floor::Awaited;
            actions.push(ProtocolAction::SpeechActivity { human: true });
        }
        if activity == Some("ACTIVITY_START") {
            self.user_speaking = true;
            let offset = voice_activity.and_then(|v| Self::parse_gemini_offset_ns(v.get("audioOffset")));
            self.start_gemini_input(offset, actions);
            actions.push(ProtocolAction::EmitClient(json!({ "type": "speech-start" })));
        }
        if activity == Some("ACTIVITY_END") {
            self.user_speaking = false;
            actions.push(ProtocolAction::EmitClient(json!({ "type": "thinking" })));
        }
        let Some(content) = content else {
            return;
        };
        if content.get("interrupted").and_then(Value::as_bool) == Some(true) {
            actions.push(ProtocolAction::EmitClient(json!({ "type": "interrupted" })));
        } else if let Some(parts) =
            content.get("modelTurn").and_then(Value::as_object).and_then(|m| m.get("parts")).and_then(Value::as_array)
        {
            for part in parts {
                let inline = part.as_object().and_then(|p| p.get("inlineData")).and_then(Value::as_object);
                if let Some(val) = inline
                    && val.get("mimeType").and_then(Value::as_str).is_some_and(Self::is_gemini_pcm_24k)
                {
                    if let Some(pcm) = self.check_audio(val.get("data"), actions) {
                        self.floor = Floor::Assistant;
                        actions.push(ProtocolAction::EmitClient(json!({ "type": "audio", "pcm": pcm })));
                    } else {
                        return;
                    }
                }
            }
        }
        if let Some(user_obj) = user {
            self.gemini_transcription(user_obj, actions);
        }
        if let Some(assistant) = content.get("outputTranscription").and_then(Value::as_object) {
            Self::emit_transcript(
                "assistant",
                assistant.get("text"),
                assistant.get("finished").and_then(Value::as_bool) == Some(true),
                None,
                false,
                actions,
            );
        }
        if content.get("turnComplete").and_then(Value::as_bool) == Some(true) {
            let thinking = content.get("interactionStatus").and_then(Value::as_str) == Some("IN_PROGRESS");
            self.floor = if thinking { Floor::Awaited } else { Floor::Free };
            let msg = if thinking {
                json!({ "type": "turn-complete", "thinking": true })
            } else {
                // Advance the untimed fallback while keeping offsets for late fragments.
                if self.gemini_utterances.get(&self.gemini_input_seq).is_some_and(|input| input.text) {
                    self.start_gemini_input(None, actions);
                }
                json!({ "type": "turn-complete" })
            };
            actions.push(ProtocolAction::EmitClient(msg));
        }
    }
}
