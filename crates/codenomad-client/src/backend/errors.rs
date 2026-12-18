use super::Backend;
use serde_json::Value;

const MAX_ERROR_SESSIONS: usize = 64;
const MAX_ERRORS_PER_SESSION: usize = 256;

#[derive(Default)]
struct SessionErrorSlot {
    retry: Option<String>,
    pending_execution_error: Option<String>,
    message_errors: std::collections::HashMap<String, String>,
    message_order: std::collections::VecDeque<String>,
}

impl SessionErrorSlot {
    fn insert_message_error(&mut self, message_id: &str, message: String) {
        if let Some(existing) = self.message_errors.get_mut(message_id) {
            *existing = message;
            return;
        }
        while self.message_errors.len() >= MAX_ERRORS_PER_SESSION {
            if let Some(oldest) = self.message_order.pop_front() {
                self.message_errors.remove(&oldest);
            } else {
                break;
            }
        }
        self.message_errors.insert(message_id.to_owned(), message);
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
    pub(crate) fn extract_error_message(error: &Value) -> Option<String> {
        error
            .get("data")
            .and_then(|d| d.get("message"))
            .and_then(Value::as_str)
            .or_else(|| error.get("message").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(500).collect())
    }

    pub(crate) fn extract_message_error(row: &Value) -> Option<String> {
        let error = match row["type"].as_str().unwrap_or_default() {
            "assistant" => row.get("error"),
            "compaction" if row["status"].as_str() == Some("failed") => row.get("error"),
            "idle" if row["outcome"].as_str() == Some("failed") => row.get("error"),
            _ => None,
        }?;
        Self::extract_error_message(error)
    }

    fn error_scope_key(&self) -> (String, String, String) {
        (
            self.base.clone(),
            self.workspace.clone(),
            self.session.clone(),
        )
    }

    pub fn record_message_error(&self, message_id: &str, message: String) {
        let trimmed = message.trim();
        if message_id.is_empty() || trimmed.is_empty() {
            return;
        }
        let clipped: String = trimmed.chars().take(500).collect();
        let mut table = self.client.session_errors();
        let slot = table.slot_mut(self.error_scope_key());
        slot.insert_message_error(message_id, clipped);
    }

    pub fn set_session_retry(&self, message: Option<String>) {
        let normalized = message.and_then(|m| {
            let trimmed = m.trim();
            (!trimmed.is_empty()).then(|| trimmed.chars().take(500).collect())
        });
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        if normalized.is_some() {
            table.slot_mut(key).retry = normalized;
        } else if let Some(slot) = table.slots.get_mut(&key) {
            slot.retry = None;
        }
    }

    pub fn set_pending_execution_error(&self, message: Option<String>) {
        let normalized = message.and_then(|m| {
            let trimmed = m.trim();
            (!trimmed.is_empty()).then(|| trimmed.chars().take(500).collect())
        });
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

    /// Returns up to 3 deduplicated session-level errors matching Legacy `get_recent_errors`:
    /// active `retry.message` first, followed by message-level errors for the given newest-first
    /// message IDs (never tool-part errors), each capped at 500 characters.
    pub fn recent_session_errors(&self, message_ids_newest_first: &[&str]) -> Vec<String> {
        let table = self.client.session_errors();
        let key = self.error_scope_key();
        let Some(slot) = table.slots.get(&key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |raw: &str| -> bool {
            if out.len() >= 3 {
                return true;
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return false;
            }
            let clipped: String = trimmed.chars().take(500).collect();
            if seen.insert(clipped.clone()) {
                out.push(clipped);
            }
            out.len() >= 3
        };
        if let Some(retry) = slot.retry.as_deref()
            && push(retry)
        {
            return out;
        }
        if let Some(pending) = slot.pending_execution_error.as_deref()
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
}
