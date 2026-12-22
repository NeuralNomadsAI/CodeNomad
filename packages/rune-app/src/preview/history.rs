use super::{
    Host,
    persistence::{MAX_SESSIONS, history_key},
};
use codenomad_client::{http::ServerSource, previews::BrowserHistory};
use std::collections::HashSet;

impl Host {
    pub(crate) fn history_revision(&self) -> u64 {
        self.history_revision
    }

    pub(crate) fn hydrate_decoded_history(&mut self, entries: Vec<(String, BrowserHistory, u64)>) {
        let live: HashSet<_> = self
            .sessions
            .iter()
            .filter_map(|(id, entry)| history_key(id, entry.source.as_ref()))
            .collect();
        for (key, history, updated_at) in entries {
            if !live.contains(&key) {
                self.saved_histories
                    .entry(key)
                    .or_insert((history, updated_at));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn hydrate_history(&mut self, bytes: &[u8]) {
        self.hydrate_decoded_history(super::persistence::decode(bytes));
    }

    pub(crate) fn discard_saved_histories(&mut self) {
        self.saved_histories.clear();
        // Closing a preview leaves its navigation in sessions for a quick reopen.
        // Only pages with an owner are still open when the clear succeeds.
        self.sessions.retain(|id, _| self.owners.get(id).is_some());
        self.history_touched
            .retain(|id, _| self.sessions.contains_key(id));
    }

    pub(crate) fn mark_history_dirty_if_nonempty(&mut self) {
        if !self.sessions.is_empty() || !self.saved_histories.is_empty() {
            self.history_revision = self.history_revision.saturating_add(1);
        }
    }

    pub(super) fn note_history_changed(&mut self, session_id: &str) {
        self.history_revision = self.history_revision.saturating_add(1);
        self.history_touched.insert(
            session_id.to_owned(),
            crate::platform::storage::unix_millis(),
        );
    }

    pub(super) fn note_history_removed(&mut self, session_id: &str) {
        self.history_touched.remove(session_id);
        self.history_revision = self.history_revision.saturating_add(1);
    }

    /// Keep only logical navigation when another server takes the same session slot.
    pub(super) fn stash_history(&mut self, session: &str, requested: Option<&str>) {
        let updated_at = self.history_touched.remove(session).unwrap_or(0);
        let Some(entry) = self.sessions.remove(session) else {
            return;
        };
        let Some(key) = history_key(session, entry.source.as_ref()) else {
            return;
        };
        let Some(history) = BrowserHistory::from_urls(entry.history.urls(), entry.history.index())
        else {
            return;
        };
        self.saved_histories.insert(key, (history, updated_at));
        if self.saved_histories.len() > MAX_SESSIONS
            && let Some(oldest) = self
                .saved_histories
                .iter()
                .filter(|(key, _)| Some(key.as_str()) != requested)
                .min_by_key(|(_, (_, stamp))| *stamp)
                .map(|(key, _)| key.clone())
        {
            self.saved_histories.remove(&oldest);
        }
    }

    pub(super) fn take_history(&mut self, session: &str, key: &str) -> Option<BrowserHistory> {
        let (history, updated_at) = self.saved_histories.remove(key)?;
        self.history_touched.insert(session.to_owned(), updated_at);
        Some(history)
    }

    /// A different server may own the live page while this history is stored.
    pub(super) fn forget_saved_history(&mut self, session: &str, source: &ServerSource) {
        if let Some(key) = history_key(session, Some(source))
            && self.saved_histories.remove(&key).is_some()
        {
            self.history_revision = self.history_revision.saturating_add(1);
        }
    }
}
