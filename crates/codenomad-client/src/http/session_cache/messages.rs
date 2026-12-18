use crate::http::{Http, MAX_TRACKED_TIMESTAMPS};
use std::sync::MutexGuard;

#[derive(Default)]
pub(in crate::http) struct MessageTimestamps {
    values: std::collections::HashMap<(String, String), u64>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageTimestamps {
    fn record(&mut self, session: &str, message_id: &str, created_ms: u64, overwrite: bool) {
        if created_ms == 0 || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = created_ms;
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), created_ms);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<u64> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageAgentMeta {
    pub agent: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
}

impl MessageAgentMeta {
    pub fn is_empty(&self) -> bool {
        self.agent.is_none() && self.model_id.is_none()
    }
}

#[derive(Default)]
pub(in crate::http) struct MessageMetaTable {
    values: std::collections::HashMap<(String, String), MessageAgentMeta>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageMetaTable {
    fn record(&mut self, session: &str, message_id: &str, meta: MessageAgentMeta, overwrite: bool) {
        if meta.is_empty() || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = meta;
            } else {
                if existing.agent.is_none() {
                    existing.agent = meta.agent;
                }
                if existing.provider_id.is_none() {
                    existing.provider_id = meta.provider_id;
                }
                if existing.model_id.is_none() {
                    existing.model_id = meta.model_id;
                }
                if existing.variant.is_none() {
                    existing.variant = meta.variant;
                }
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), meta);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .cloned()
    }
}

impl Http {
    pub(crate) fn session_errors(&self) -> MutexGuard<'_, crate::backend::SessionErrorTable> {
        self.6
            .session_errors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn record_message_created(&self, session: &str, message_id: &str, created_ms: u64) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, true);
        }
    }

    pub(crate) fn record_message_created_if_absent(
        &self,
        session: &str,
        message_id: &str,
        created_ms: u64,
    ) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, false);
        }
    }

    pub(crate) fn message_created(&self, session: &str, message_id: &str) -> Option<u64> {
        self.6
            .message_timestamps
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }

    pub(crate) fn record_message_meta(
        &self,
        session: &str,
        message_id: &str,
        meta: MessageAgentMeta,
        overwrite: bool,
    ) {
        if let Ok(mut table) = self.6.message_meta.lock() {
            table.record(session, message_id, meta, overwrite);
        }
    }

    pub(crate) fn message_meta(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.6
            .message_meta
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }
}
