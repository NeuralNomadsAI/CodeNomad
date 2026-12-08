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
        let Ok(mut total) = Self::base_encoded_len(agent_model_selections) else {
            return Ok(());
        };
        let mut keep = 0usize;
        for entry in history.iter() {
            let entry_len = serde_json::to_string(entry)?.len();
            let comma = usize::from(keep > 0);
            if total.saturating_add(entry_len).saturating_add(comma) > MAX_WRITE_BYTES {
                break;
            }
            total += entry_len + comma;
            keep += 1;
        }
        history.truncate(keep);
        Ok(())
    }

    pub fn prepend(&mut self, text: String) {
        let clean_models = self.sanitized_agent_models();
        if let (Ok(base_len), Ok(entry_len)) = (
            Self::base_encoded_len(&clean_models),
            serde_json::to_string(&text).map(|encoded| encoded.len()),
        ) && base_len.saturating_add(entry_len) > MAX_WRITE_BYTES
        {
            return;
        }
        self.message_history.insert(0, text);
        let _ = Self::trim_history_to_budget(&mut self.message_history, &clean_models);
    }

    pub fn agent_models(&self) -> std::collections::BTreeMap<String, (String, String)> {
        let mut out = std::collections::BTreeMap::new();
        for (agent, value) in &self.agent_model_selections {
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
        if agent.is_empty() || provider_id.is_empty() || model_id.is_empty() {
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
        doc.prepend("keep me".into());
        // 600 KiB of quotes escapes to >1.2 MiB in JSON even though raw bytes < 1 MiB.
        doc.prepend("\"".repeat(600 * 1024));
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
}
