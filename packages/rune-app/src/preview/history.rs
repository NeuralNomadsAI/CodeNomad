use super::{
    Host, PreviewKey,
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
            .filter_map(|(page, entry)| history_key(&page.session, entry.source.as_ref()))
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
        // Only open pages survive a successful clear.
        self.sessions.retain(|_, entry| entry.open);
        self.history_touched
            .retain(|page, _| self.sessions.contains_key(page));
    }

    pub(crate) fn mark_history_dirty_if_nonempty(&mut self) {
        if !self.sessions.is_empty() || !self.saved_histories.is_empty() {
            self.history_revision = self.history_revision.saturating_add(1);
        }
    }

    pub(super) fn note_history_changed(&mut self, page: &PreviewKey) {
        self.history_revision = self.history_revision.saturating_add(1);
        self.history_touched
            .insert(page.clone(), crate::platform::storage::unix_millis());
    }

    pub(super) fn note_history_removed(&mut self, page: &PreviewKey) {
        self.history_touched.remove(page);
        self.history_revision = self.history_revision.saturating_add(1);
    }

    /// Keep only logical navigation once the page leaves its slot.
    pub(super) fn stash_history(&mut self, page: &PreviewKey, requested: Option<&str>) {
        let updated_at = self.history_touched.remove(page).unwrap_or(0);
        let Some(entry) = self.sessions.remove(page) else {
            return;
        };
        let Some(key) = history_key(&page.session, entry.source.as_ref()) else {
            return;
        };
        // The tab that navigated last writes the conversation's entry.
        if self
            .saved_histories
            .get(&key)
            .is_some_and(|(_, saved)| *saved > updated_at)
        {
            return;
        }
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

    /// Where a tab without a page of this conversation starts: where the tab that navigated
    /// last is, or the saved entry.
    pub(super) fn starting_history(
        &mut self,
        page: &PreviewKey,
        key: &str,
    ) -> Option<BrowserHistory> {
        let live = self
            .sessions
            .iter()
            .filter(|(other, entry)| {
                other.session == page.session
                    && history_key(&other.session, entry.source.as_ref()).as_deref() == Some(key)
            })
            .map(|(other, entry)| (self.history_touched.get(other).copied().unwrap_or(0), entry))
            .max_by_key(|(updated_at, _)| *updated_at);
        let saved = self
            .saved_histories
            .get(key)
            .map(|(_, updated_at)| *updated_at);
        let (history, updated_at) = match live {
            Some((updated_at, entry)) if saved.is_none_or(|saved| saved <= updated_at) => (
                BrowserHistory::from_urls(entry.history.urls(), entry.history.index())?,
                updated_at,
            ),
            _ => self.saved_histories.remove(key)?,
        };
        self.history_touched.insert(page.clone(), updated_at);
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
