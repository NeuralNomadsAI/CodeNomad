use super::{
    Backend, DEADLINE, LIST_LIMIT, RECORD_LIMIT, Result, prune_response, read_json_limited,
    revision, valid_id,
};
use crate::Receiver;
use serde_json::{Value, json};
use std::collections::HashSet;

pub struct PrunePreview {
    connection: crate::http::Http,
    workspace: String,
    session: String,
    directory: Option<String>,
    message: String,
    revision: String,
    indexes: Vec<u64>,
    tools: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrunePartIdentity {
    Tool {
        id: String,
    },
    Reasoning {
        text: String,
        truncated_units: Option<usize>,
        created: Option<u64>,
        completed: Option<u64>,
    },
}

impl PrunePartIdentity {
    fn kind_str(&self) -> &'static str {
        match self {
            Self::Tool { .. } => "tool",
            Self::Reasoning { .. } => "reasoning",
        }
    }

    fn matches_native_part(&self, part: &Value) -> bool {
        match self {
            Self::Tool { id } => {
                part["type"].as_str() == Some("tool") && part["id"].as_str() == Some(id.as_str())
            }
            Self::Reasoning {
                text,
                truncated_units,
                created,
                completed,
            } => {
                if part["type"].as_str() != Some("reasoning") {
                    return false;
                }
                let server_text = part["text"].as_str().unwrap_or("");
                let text_matches = match truncated_units {
                    None => server_text == text.as_str(),
                    Some(total_units) => {
                        server_text.starts_with(text.as_str())
                            && server_text.encode_utf16().count() == *total_units
                    }
                };
                text_matches
                    && part["time"]["created"].as_u64() == *created
                    && part["time"]["completed"].as_u64() == *completed
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrunePartTarget {
    pub message_id: String,
    pub identity: PrunePartIdentity,
}

impl PrunePreview {
    pub fn message_id(&self) -> &str {
        &self.message
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.tools, self.indexes.len() - self.tools)
    }

    /// Keeps the parts from `from` on, once the preview names those of `content`, the message as
    /// stored.
    pub(super) fn keep_from(mut self, content: &[Value], from: usize) -> Result<Self> {
        let kind = |index: u64| content.get(index as usize)?["type"].as_str();
        let technical = content
            .iter()
            .filter(|part| matches!(part["type"].as_str(), Some("tool" | "reasoning")))
            .count();
        if technical != self.indexes.len()
            || !self
                .indexes
                .iter()
                .all(|index| matches!(kind(*index), Some("tool" | "reasoning")))
        {
            return Err("pruning selection changed".into());
        }
        self.indexes.retain(|index| *index >= from as u64);
        self.tools = self
            .indexes
            .iter()
            .filter(|index| kind(**index) == Some("tool"))
            .count();
        Ok(self)
    }
}

impl Backend {
    pub async fn preview_message_prune(&self, message: &str) -> Result<PrunePreview> {
        self.action_session()?;
        if !valid_id(message) {
            return Err("invalid message action target".into());
        }
        let url = format!(
            "{}api/workspaces/{}/session-pruning/preview",
            self.base, self.workspace
        );
        let response = self
            .client
            .post(url)
            .timeout(DEADLINE)
            .json(&json!({"sessionID":self.session,"messageID":message}))
            .send()
            .await?;
        let reply = read_json_limited(prune_response(response)?, LIST_LIMIT).await?;
        if reply["status"] != "preview" || reply["liveMutation"] != true {
            return Err("pruning unavailable".into());
        }
        let revision = revision(&reply).ok_or("invalid prune revision")?;
        let mut indexes = HashSet::new();
        let mut tools = 0;
        for part in reply["parts"]
            .as_array()
            .filter(|parts| !parts.is_empty() && parts.len() <= 100_001)
            .ok_or("invalid prune parts")?
        {
            let index = part["index"]
                .as_u64()
                .filter(|index| *index <= 100_000)
                .ok_or("invalid prune index")?;
            if !matches!(part["type"].as_str(), Some("tool" | "reasoning"))
                || !indexes.insert(index)
            {
                return Err("invalid prune selection".into());
            }
            tools += usize::from(part["type"] == "tool");
        }
        let mut indexes: Vec<_> = indexes.into_iter().collect();
        indexes.sort_unstable();
        Ok(PrunePreview {
            connection: self.client.clone(),
            workspace: self.workspace.clone(),
            session: self.session.clone(),
            directory: self.session_directory.clone(),
            message: message.into(),
            revision: revision.into(),
            indexes,
            tools,
        })
    }

    pub async fn prune_message(&self, preview: PrunePreview) -> Result<()> {
        self.action_session()?;
        if !preview.connection.same_connection(&self.client)
            || preview.workspace != self.workspace
            || preview.session != self.session
            || preview.directory != self.session_directory
        {
            return Err("pruning preview belongs to another conversation".into());
        }
        let url = format!(
            "{}api/workspaces/{}/session-pruning/prune",
            self.base, self.workspace
        );
        let response = self.client.post(url).timeout(DEADLINE)
            .json(&json!({"sessionID":self.session,"messageID":preview.message,"revision":preview.revision,"indexes":preview.indexes}))
            .send().await?;
        let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
        if reply["status"] != "pruned"
            || reply["messageID"] != preview.message
            || reply["removedCount"].as_u64() != Some(preview.indexes.len() as u64)
            || revision(&reply).is_none()
        {
            return Err("pruning not confirmed".into());
        }
        Ok(())
    }

    /// The parts of a completed reply as OpenCode holds them.
    pub(super) async fn stored_content(
        &self,
        session_url: &str,
        message: &str,
    ) -> Result<Vec<Value>> {
        let response = self
            .client
            .get(format!("{session_url}/message/{message}"))
            .timeout(DEADLINE)
            .send()
            .await?;
        let mut record = read_json_limited(response.error_for_status()?, LIST_LIMIT).await?;
        if let Some(data) = record.get_mut("data") {
            record = data.take();
        }
        if record["type"].as_str() != Some("assistant") || record["time"]["completed"].is_null() {
            return Err("pruning selection changed".into());
        }
        match record["content"].take() {
            Value::Array(parts) if parts.len() <= 100_001 => Ok(parts),
            _ => Err("invalid message content".into()),
        }
    }

    pub async fn prune_selected_parts(
        &self,
        targets: &[PrunePartTarget],
        cancel: &Receiver<()>,
    ) -> Result<()> {
        let session_url = self.action_session()?;
        if targets.is_empty() {
            return Err("invalid prune selection".into());
        }
        let mut ordered_messages: Vec<String> = Vec::new();
        let mut by_message: std::collections::HashMap<String, Vec<PrunePartIdentity>> =
            std::collections::HashMap::new();
        for target in targets {
            if !valid_id(&target.message_id) {
                return Err("invalid message action target".into());
            }
            if let PrunePartIdentity::Tool { id } = &target.identity
                && id.is_empty()
            {
                return Err("invalid message action target".into());
            }
            let entry = by_message
                .entry(target.message_id.clone())
                .or_insert_with(|| {
                    ordered_messages.push(target.message_id.clone());
                    Vec::new()
                });
            if !entry.contains(&target.identity) {
                entry.push(target.identity.clone());
            }
        }
        let preview_url = format!(
            "{}api/workspaces/{}/session-pruning/preview",
            self.base, self.workspace
        );
        for message_id in ordered_messages {
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            let wanted = by_message.remove(&message_id).unwrap_or_default();
            // Capture the authoritative CAS revision before reading the native message:
            // if the message mutates between preview and read (or before prune), the
            // server CAS check on `rev` rejects the write fail-closed.
            let response = self
                .client
                .post(&preview_url)
                .timeout(DEADLINE)
                .json(&json!({"sessionID": self.session, "messageID": message_id}))
                .send()
                .await?;
            let reply = read_json_limited(prune_response(response)?, LIST_LIMIT).await?;
            if reply["status"] != "preview" || reply["liveMutation"] != true {
                return Err("pruning unavailable".into());
            }
            let rev = revision(&reply).ok_or("invalid prune revision")?;
            let mut available = std::collections::HashMap::new();
            for part in reply["parts"]
                .as_array()
                .filter(|parts| !parts.is_empty() && parts.len() <= 100_001)
                .ok_or("invalid prune parts")?
            {
                let index = part["index"]
                    .as_u64()
                    .filter(|index| *index <= 100_000)
                    .ok_or("invalid prune index")?;
                let kind = part["type"]
                    .as_str()
                    .filter(|kind| matches!(*kind, "tool" | "reasoning"))
                    .ok_or("invalid prune selection")?;
                if available.insert(index, kind).is_some() {
                    return Err("invalid prune selection".into());
                }
            }
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            let content = self.stored_content(&session_url, &message_id).await?;
            let mut observed = std::collections::HashMap::new();
            for (index, part) in content.iter().enumerate() {
                if let Some(kind) = part["type"]
                    .as_str()
                    .filter(|kind| matches!(*kind, "tool" | "reasoning"))
                {
                    observed.insert(index as u64, kind);
                }
            }
            if observed != available {
                return Err("pruning selection changed".into());
            }
            let mut indexes = Vec::with_capacity(wanted.len());
            let mut seen_indexes = HashSet::with_capacity(wanted.len());
            let mut tools = 0usize;
            for identity in &wanted {
                let mut found: Option<u64> = None;
                for (index, part) in content.iter().enumerate() {
                    if identity.matches_native_part(part) {
                        if found.is_some() {
                            return Err("pruning selection changed".into());
                        }
                        found = Some(index as u64);
                    }
                }
                let Some(index) = found else {
                    return Err("pruning selection changed".into());
                };
                if available.get(&index).copied() != Some(identity.kind_str())
                    || !seen_indexes.insert(index)
                {
                    return Err("pruning selection changed".into());
                }
                indexes.push(index);
                tools += usize::from(identity.kind_str() == "tool");
            }
            indexes.sort_unstable();
            if cancel.is_closed() {
                return Err("pruning cancelled".into());
            }
            self.prune_message(PrunePreview {
                connection: self.client.clone(),
                workspace: self.workspace.clone(),
                session: self.session.clone(),
                directory: self.session_directory.clone(),
                message: message_id,
                revision: rev.into(),
                indexes,
                tools,
            })
            .await?;
        }
        Ok(())
    }
}
