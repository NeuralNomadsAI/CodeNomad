//! The project-owned `messageHistory` field of the shared instance document.
use crate::{
    backend::{Backend, read_json_limited},
    history::Result,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MAX_ENTRIES: usize = 100;
// Fastify's default body limit, used by the shared instance PUT.
pub const MAX_WRITE_BYTES: usize = 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Document {
    message_history: Vec<String>,
    agent_model_selections: Map<String, Value>,
}

fn url(backend: &Backend) -> Result<Url> {
    let directory = backend
        .session_directory
        .as_deref()
        .ok_or("prompt history requires a session directory")?;
    let mut url = Url::parse(&format!("{}api/storage/instances", backend.base))?;
    url.path_segments_mut()
        .map_err(|_| "invalid instance storage URL")?
        .push(directory);
    Ok(url)
}

pub async fn read_document(backend: &Backend) -> Result<Document> {
    let request = backend
        .client
        .get(url(backend)?)
        .header("cache-control", "no-cache");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await?.error_for_status()?;
    Ok(serde_json::from_value(
        read_json_limited(response, 8 * 1024 * 1024 + 128).await?,
    )?)
}

pub async fn read(backend: &Backend) -> Result<Vec<String>> {
    Ok(read_document(backend).await?.history().to_vec())
}

impl Document {
    pub fn history(&self) -> &[String] {
        &self.message_history[..self.message_history.len().min(MAX_ENTRIES)]
    }

    fn sanitized_agent_models(&self) -> Map<String, Value> {
        let mut clean = Map::new();
        for (agent, (provider_id, model_id)) in self.agent_models() {
            if agent.trim().is_empty() {
                continue;
            }
            clean.insert(
                agent,
                serde_json::json!({
                    "providerId": provider_id,
                    "modelId": model_id,
                }),
            );
        }
        clean
    }

    fn base_encoded_len(agent_model_selections: &Map<String, Value>) -> Result<usize> {
        let empty = Document {
            message_history: Vec::new(),
            agent_model_selections: agent_model_selections.clone(),
        };
        Ok(serde_json::to_vec(&empty)?.len())
    }

    fn trim_history_to_budget(
        history: &mut Vec<String>,
        agent_model_selections: &Map<String, Value>,
    ) -> Result<()> {
        history.truncate(MAX_ENTRIES);
        let base_len = Self::base_encoded_len(agent_model_selections)?;
        if base_len > MAX_WRITE_BYTES {
            history.clear();
            return Ok(());
        }
        let mut total = base_len;
        let mut kept = Vec::with_capacity(history.len());
        for entry in std::mem::take(history) {
            let entry_len = serde_json::to_string(&entry)?.len();
            // Skip any single entry that cannot fit even on its own so a corrupt/oversized
            // loaded entry never wipes valid older history.
            if base_len.saturating_add(entry_len) > MAX_WRITE_BYTES {
                continue;
            }
            let comma = usize::from(!kept.is_empty());
            if total.saturating_add(entry_len).saturating_add(comma) > MAX_WRITE_BYTES {
                break;
            }
            total += entry_len + comma;
            kept.push(entry);
        }
        *history = kept;
        Ok(())
    }

    pub fn prepend(&mut self, text: String) -> bool {
        let clean_models = self.sanitized_agent_models();
        let Ok(base_len) = Self::base_encoded_len(&clean_models) else {
            return false;
        };
        let Ok(entry_len) = serde_json::to_string(&text).map(|encoded| encoded.len()) else {
            return false;
        };
        if base_len.saturating_add(entry_len) > MAX_WRITE_BYTES {
            return false;
        }
        self.message_history.insert(0, text);
        let _ = Self::trim_history_to_budget(&mut self.message_history, &clean_models);
        true
    }

    pub fn agent_models(&self) -> std::collections::BTreeMap<String, (String, String)> {
        let mut out = std::collections::BTreeMap::new();
        for (agent, value) in &self.agent_model_selections {
            if agent.trim().is_empty() {
                continue;
            }
            let Some(provider) = value
                .get("providerId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(model) = value
                .get("modelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            out.insert(agent.clone(), (provider.to_owned(), model.to_owned()));
        }
        out
    }

    pub fn set_agent_model(
        &mut self,
        agent: String,
        provider_id: String,
        model_id: String,
    ) -> bool {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if agent.trim().is_empty() || provider_id.is_empty() || model_id.is_empty() {
            return false;
        }
        let next = serde_json::json!({
            "providerId": provider_id,
            "modelId": model_id,
        });
        if self.agent_model_selections.get(&agent) == Some(&next) {
            return false;
        }
        self.agent_model_selections.insert(agent, next);
        true
    }

    fn encode_bounded(&self) -> Result<Option<Vec<u8>>> {
        let agent_model_selections = self.sanitized_agent_models();
        let mut message_history = self.history().to_vec();
        Self::trim_history_to_budget(&mut message_history, &agent_model_selections)?;
        let payload = Document {
            message_history,
            agent_model_selections,
        };
        let body = serde_json::to_vec(&payload)?;
        if body.len() > MAX_WRITE_BYTES {
            return Ok(None);
        }
        Ok(Some(body))
    }

    /// One whole-document PUT. An unconfirmed write is not replayed automatically.
    pub async fn write(&self, backend: &Backend) -> Result<bool> {
        let Some(body) = self.encode_bounded()? else {
            return Ok(false);
        };
        let response = backend
            .client
            .put(url(backend)?)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(format!("prompt history write returned HTTP {}", response.status()).into());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepend_trims_oldest_entries_to_stay_within_write_budget() {
        let mut doc = Document::default();
        let chunk = "a".repeat(250 * 1024);
        for i in 0..6 {
            doc.prepend(format!("{i}:{chunk}"));
        }
        assert!(
            doc.history().len() < 6 && !doc.history().is_empty(),
            "oldest entries should be evicted to keep serialized payload <= 1 MiB"
        );
        assert!(doc.history()[0].starts_with("5:"));
        let body = doc.encode_bounded().unwrap().unwrap();
        assert!(body.len() <= MAX_WRITE_BYTES);
    }

    #[test]
    fn prepend_ignores_single_entry_whose_json_encoding_exceeds_write_budget() {
        let mut doc = Document::default();
        assert!(doc.prepend("keep me".into()));
        // 600 KiB of quotes escapes to >1.2 MiB in JSON even though raw bytes < 1 MiB.
        assert!(!doc.prepend("\"".repeat(600 * 1024)));
        assert_eq!(doc.history(), &["keep me".to_owned()]);
    }

    #[test]
    fn encode_bounded_sanitizes_malformed_agent_model_selections_and_trims_oversized_loaded_doc() {
        let big = "x".repeat(300 * 1024);
        let raw = json!({
            "messageHistory": [format!("new:{big}"), format!("mid:{big}"), format!("old1:{big}"), format!("old2:{big}")],
            "agentModelSelections": {
                "build": { "providerId": "openai", "modelId": "gpt-5" },
                "brokenNull": null,
                "missingModel": { "providerId": "openai" },
                "emptyProvider": { "providerId": "   ", "modelId": "gpt-5" },
                "   ": { "providerId": "openai", "modelId": "gpt-5" },
                "wrongType": "openai/gpt-5"
            }
        });
        let mut doc: Document = serde_json::from_value(raw).unwrap();
        assert!(doc.set_agent_model("plan".into(), "anthropic".into(), "claude".into()));

        let body = doc.encode_bounded().unwrap().unwrap();
        assert!(body.len() <= MAX_WRITE_BYTES);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            parsed["agentModelSelections"],
            json!({
                "build": { "providerId": "openai", "modelId": "gpt-5" },
                "plan": { "providerId": "anthropic", "modelId": "claude" }
            })
        );
        let history = parsed["messageHistory"].as_array().unwrap();
        assert_eq!(history.len(), 3);
        assert!(history[0].as_str().unwrap().starts_with("new:"));
        assert!(history[2].as_str().unwrap().starts_with("old1:"));
    }

    #[test]
    fn encode_bounded_skips_oversized_entries_at_start_and_mid_list_without_wiping_older() {
        let oversized = "z".repeat(MAX_WRITE_BYTES + 128);
        let raw = json!({
            "messageHistory": [oversized, "recent-valid", oversized, "older-valid"],
            "agentModelSelections": {}
        });
        let doc: Document = serde_json::from_value(raw).unwrap();
        let body = doc.encode_bounded().unwrap().unwrap();
        assert!(body.len() <= MAX_WRITE_BYTES);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            parsed["messageHistory"],
            json!(["recent-valid", "older-valid"])
        );
    }

    #[test]
    fn encode_bounded_enforces_exact_max_write_bytes_boundary_and_multibyte_utf8() {
        let base_len = Document::base_encoded_len(&Map::new()).unwrap();
        // Exact single-entry boundary: base_len + 2 (quotes) + payload_len == MAX_WRITE_BYTES.
        let exact_payload = "a".repeat(MAX_WRITE_BYTES - base_len - 2);
        let doc_exact: Document = serde_json::from_value(json!({
            "messageHistory": [exact_payload],
            "agentModelSelections": {}
        }))
        .unwrap();
        let body_exact = doc_exact.encode_bounded().unwrap().unwrap();
        assert_eq!(body_exact.len(), MAX_WRITE_BYTES);
        let parsed_exact: Value = serde_json::from_slice(&body_exact).unwrap();
        assert_eq!(parsed_exact["messageHistory"].as_array().unwrap().len(), 1);

        // Two-entry exact boundary vs +1 byte overflow trims the second entry.
        let half = (MAX_WRITE_BYTES - base_len - 5) / 2;
        let second_len = MAX_WRITE_BYTES - base_len - 5 - half;
        let first = "a".repeat(half);
        let second = "b".repeat(second_len);
        let doc_two_exact: Document = serde_json::from_value(json!({
            "messageHistory": [first.clone(), second.clone()],
            "agentModelSelections": {}
        }))
        .unwrap();
        let body_two = doc_two_exact.encode_bounded().unwrap().unwrap();
        assert_eq!(body_two.len(), MAX_WRITE_BYTES);
        let parsed_two: Value = serde_json::from_slice(&body_two).unwrap();
        assert_eq!(parsed_two["messageHistory"].as_array().unwrap().len(), 2);

        let doc_two_over: Document = serde_json::from_value(json!({
            "messageHistory": [first, format!("{second}c")],
            "agentModelSelections": {}
        }))
        .unwrap();
        let body_over = doc_two_over.encode_bounded().unwrap().unwrap();
        assert!(body_over.len() <= MAX_WRITE_BYTES);
        let parsed_over: Value = serde_json::from_slice(&body_over).unwrap();
        assert_eq!(parsed_over["messageHistory"].as_array().unwrap().len(), 1);

        // Multi-byte UTF-8: 4-byte emoji counts as 4 UTF-8 bytes per char, not 1 char.
        // 300_000 emojis = 1_200_000 bytes > MAX_WRITE_BYTES even though chars().count() < 1 MiB.
        let emojis = "🚀".repeat(300_000);
        assert!(emojis.chars().count() < MAX_WRITE_BYTES);
        assert!(emojis.len() > MAX_WRITE_BYTES);
        let mut doc_utf8 = Document::default();
        doc_utf8.prepend("kept".into());
        doc_utf8.prepend(emojis);
        assert_eq!(doc_utf8.history(), &["kept".to_owned()]);
    }

    #[test]
    fn whitespace_only_agent_model_fields_are_rejected_and_raw_keys_do_not_collide() {
        let mut doc = Document::default();
        assert!(!doc.set_agent_model("   ".into(), "openai".into(), "gpt-5".into()));
        assert!(!doc.set_agent_model("build".into(), " \t ".into(), "gpt-5".into()));
        assert!(!doc.set_agent_model("build".into(), "openai".into(), "\n ".into()));
        assert!(doc.set_agent_model("build".into(), " openai ".into(), " gpt-5 ".into()));
        assert!(!doc.set_agent_model("build".into(), "openai".into(), "gpt-5".into()));

        // A loaded raw key with trailing whitespace must not collide with or overwrite "plan".
        let mut loaded: Document = serde_json::from_value(json!({
            "messageHistory": [],
            "agentModelSelections": {
                "   ": { "providerId": "openai", "modelId": "gpt-5" },
                "plan ": { "providerId": "legacy", "modelId": "old-model" }
            }
        }))
        .unwrap();
        assert!(loaded.set_agent_model("plan".into(), "anthropic".into(), "claude-sonnet".into(),));
        let models = loaded.agent_models();
        assert_eq!(models.len(), 2);
        assert_eq!(
            models.get("plan"),
            Some(&("anthropic".to_owned(), "claude-sonnet".to_owned()))
        );
        assert_eq!(
            models.get("plan "),
            Some(&("legacy".to_owned(), "old-model".to_owned()))
        );

        let body = loaded.encode_bounded().unwrap().unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            parsed["agentModelSelections"]["plan"],
            json!({ "providerId": "anthropic", "modelId": "claude-sonnet" })
        );
        assert_eq!(
            parsed["agentModelSelections"]["plan "],
            json!({ "providerId": "legacy", "modelId": "old-model" })
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn write_sends_sanitized_bounded_put_and_skips_request_when_base_exceeds_budget() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let received = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
            let seen = received.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut head_end = None;
                    let mut content_len = 0usize;
                    while let Ok(n) = stream.read(&mut chunk).await {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if head_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let end = pos + 4;
                            let head = String::from_utf8_lossy(&buf[..end]);
                            for line in head.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                            head_end = Some(end);
                        }
                        if let Some(end) = head_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = head_end else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let line = head.lines().next().unwrap_or_default().to_owned();
                    let body: Value =
                        serde_json::from_slice(&buf[end..end + content_len]).unwrap();
                    seen.lock().unwrap().push((line, body));
                    let _ = stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });

            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.session_directory = Some("/repo/wt".into());

            // 1. Valid write sends sanitized agentModelSelections and skips oversized entry at index 0.
            let oversized = "x".repeat(MAX_WRITE_BYTES + 64);
            let doc: Document = serde_json::from_value(json!({
                "messageHistory": [oversized, "valid-1", "valid-2"],
                "agentModelSelections": {
                    "build": { "providerId": "openai", "modelId": "gpt-5" },
                    "broken": null
                }
            }))
            .unwrap();
            assert!(doc.write(&backend).await.unwrap());
            {
                let reqs = received.lock().unwrap();
                assert_eq!(reqs.len(), 1);
                assert!(
                    reqs[0]
                        .0
                        .starts_with("PUT /api/storage/instances/%2Frepo%2Fwt ")
                );
                assert_eq!(
                    reqs[0].1,
                    json!({
                        "messageHistory": ["valid-1", "valid-2"],
                        "agentModelSelections": {
                            "build": { "providerId": "openai", "modelId": "gpt-5" }
                        }
                    })
                );
            }

            // 2. When agentModelSelections alone exceeds MAX_WRITE_BYTES, encode_bounded returns
            //    None and write() returns Ok(false) without sending any HTTP request.
            let mut huge_models = Document::default();
            let pad = "m".repeat(4000);
            for i in 0..300 {
                assert!(huge_models.set_agent_model(
                    format!("agent-{i:03}"),
                    "provider".into(),
                    format!("{pad}-{i:03}"),
                ));
            }
            assert!(huge_models.encode_bounded().unwrap().is_none());
            assert!(!huge_models.write(&backend).await.unwrap());
            assert_eq!(
                received.lock().unwrap().len(),
                1,
                "no HTTP PUT may be sent when encode_bounded returns None"
            );

            server.abort();
        });
    }
}
