use super::Backend;
use serde_json::Value;

const MAX_ERROR_SESSIONS: usize = 64;
const MAX_ERRORS_PER_SESSION: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionError {
    pub error_type: Option<String>,
    pub message: String,
}

fn normalize_error_type(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(128).collect())
}

fn normalize_error_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(500).collect())
}

fn normalize_error(error: SessionError) -> Option<SessionError> {
    let error_type = normalize_error_type(error.error_type.as_deref());
    let message = normalize_error_message(&error.message).or_else(|| error_type.clone())?;
    Some(SessionError {
        error_type,
        message,
    })
}

#[derive(Default)]
struct SessionErrorSlot {
    retry: Option<SessionError>,
    pending_execution_error: Option<SessionError>,
    message_errors: std::collections::HashMap<String, SessionError>,
    message_order: std::collections::VecDeque<String>,
}

impl SessionErrorSlot {
    fn insert_message_error(&mut self, message_id: &str, error: SessionError) {
        if let Some(existing) = self.message_errors.get_mut(message_id) {
            *existing = error;
            return;
        }
        while self.message_errors.len() >= MAX_ERRORS_PER_SESSION {
            if let Some(oldest) = self.message_order.pop_front() {
                self.message_errors.remove(&oldest);
            } else {
                break;
            }
        }
        self.message_errors.insert(message_id.to_owned(), error);
        self.message_order.push_back(message_id.to_owned());
    }
}

#[derive(Default)]
pub(crate) struct SessionErrorTable {
    slots: std::collections::HashMap<(String, String, String), SessionErrorSlot>,
    order: std::collections::VecDeque<(String, String, String)>,
}

impl SessionErrorTable {
    fn slot_mut(&mut self, key: (String, String, String)) -> &mut SessionErrorSlot {
        if !self.slots.contains_key(&key) {
            while self.slots.len() >= MAX_ERROR_SESSIONS {
                if let Some(oldest) = self.order.pop_front() {
                    self.slots.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
            self.slots.insert(key.clone(), SessionErrorSlot::default());
        }
        self.slots
            .get_mut(&key)
            .expect("session error slot was just inserted")
    }
}

impl Backend {
    pub(crate) fn extract_error_type(error: &Value) -> Option<String> {
        normalize_error_type(error.get("type").and_then(Value::as_str))
    }

    pub(crate) fn extract_error_message(error: &Value) -> Option<String> {
        error
            .get("data")
            .and_then(|d| d.get("message"))
            .and_then(Value::as_str)
            .or_else(|| error.get("message").and_then(Value::as_str))
            .and_then(normalize_error_message)
    }

    pub(crate) fn extract_error(error: &Value) -> Option<SessionError> {
        let error_type = Self::extract_error_type(error);
        let message = Self::extract_error_message(error).or_else(|| error_type.clone())?;
        Some(SessionError {
            error_type,
            message,
        })
    }

    pub(crate) fn extract_message_error_detail(row: &Value) -> Option<SessionError> {
        let error = match row["type"].as_str().unwrap_or_default() {
            "assistant" => row.get("error"),
            "compaction" if row["status"].as_str() == Some("failed") => row.get("error"),
            "idle" if row["outcome"].as_str() == Some("failed") => row.get("error"),
            _ => None,
        }?;
        Self::extract_error(error)
    }

    #[cfg(test)]
    pub(crate) fn extract_message_error(row: &Value) -> Option<String> {
        Self::extract_message_error_detail(row).map(|e| e.message)
    }

    fn error_scope_key(&self) -> (String, String, String) {
        (
            self.base.clone(),
            self.workspace.clone(),
            self.session.clone(),
        )
    }

    pub fn record_message_error(&self, message_id: &str, message: String) {
        self.record_message_error_detail(
            message_id,
            SessionError {
                error_type: None,
                message,
            },
        );
    }

    pub fn record_message_error_detail(&self, message_id: &str, error: SessionError) {
        if message_id.is_empty() {
            return;
        }
        let Some(normalized) = normalize_error(error) else {
            return;
        };
        let mut table = self.client.session_errors();
        let slot = table.slot_mut(self.error_scope_key());
        slot.insert_message_error(message_id, normalized);
    }

    pub fn set_session_retry(&self, message: Option<String>) {
        self.set_session_retry_detail(message.map(|message| SessionError {
            error_type: None,
            message,
        }));
    }

    pub fn set_session_retry_detail(&self, error: Option<SessionError>) {
        let normalized = error.and_then(normalize_error);
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        if normalized.is_some() {
            table.slot_mut(key).retry = normalized;
        } else if let Some(slot) = table.slots.get_mut(&key) {
            slot.retry = None;
        }
    }

    pub fn set_pending_execution_error(&self, message: Option<String>) {
        self.set_pending_execution_error_detail(message.map(|message| SessionError {
            error_type: None,
            message,
        }));
    }

    pub fn set_pending_execution_error_detail(&self, error: Option<SessionError>) {
        let normalized = error.and_then(normalize_error);
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        if normalized.is_some() {
            table.slot_mut(key).pending_execution_error = normalized;
        } else if let Some(slot) = table.slots.get_mut(&key) {
            slot.pending_execution_error = None;
        }
    }

    pub fn clear_session_errors(&self) {
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        table.slots.remove(&key);
        table.order.retain(|k| k != &key);
    }

    /// Returns up to 3 deduplicated structured session-level errors: active retry first, then
    /// pending execution error, followed by message-level errors for the given newest-first IDs.
    pub fn recent_session_error_details(
        &self,
        message_ids_newest_first: &[&str],
    ) -> Vec<SessionError> {
        let table = self.client.session_errors();
        let key = self.error_scope_key();
        let Some(slot) = table.slots.get(&key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |raw: &SessionError| -> bool {
            if out.len() >= 3 {
                return true;
            }
            let Some(normalized) = normalize_error(raw.clone()) else {
                return false;
            };
            if seen.insert(normalized.message.clone()) {
                out.push(normalized);
            }
            out.len() >= 3
        };
        if let Some(retry) = slot.retry.as_ref()
            && push(retry)
        {
            return out;
        }
        if let Some(pending) = slot.pending_execution_error.as_ref()
            && push(pending)
        {
            return out;
        }
        for id in message_ids_newest_first {
            if let Some(err) = slot.message_errors.get(*id)
                && push(err)
            {
                break;
            }
        }
        out
    }

    /// Returns up to 3 deduplicated session-level errors matching Legacy `get_recent_errors`:
    /// active `retry.message` first, followed by message-level errors for the given newest-first
    /// message IDs (never tool-part errors), each capped at 500 characters.
    pub fn recent_session_errors(&self, message_ids_newest_first: &[&str]) -> Vec<String> {
        self.recent_session_error_details(message_ids_newest_first)
            .into_iter()
            .map(|e| e.message)
            .collect()
    }
}
