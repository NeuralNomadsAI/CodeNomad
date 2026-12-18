use super::{
    Cache, Entry, MAX_BYTES_PER_SESSION, MAX_ROWS, MAX_SESSIONS, MAX_WARM_BYTES,
    MAX_WARM_BYTES_PER_SESSION, MAX_WARM_ROWS, Scope, Snapshot, valid_row_id, warm_weight, weight,
};
use crate::{Message, backend::Backend, history::Row};

impl Cache {
    pub(super) fn insert(&mut self, entry: Entry) {
        let mut bytes = entry.bytes + self.entries.iter().map(|old| old.bytes).sum::<usize>();
        while bytes > MAX_WARM_BYTES || self.entries.len() >= MAX_SESSIONS {
            let Some(oldest) = self.entries.pop_front() else {
                return;
            };
            bytes -= oldest.bytes;
        }
        self.entries.push_back(entry);
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save(
        &mut self,
        scope: Scope,
        workspace: &str,
        fence: Option<codenomad_client::backend::HistoryFence>,
        rows: &[Row],
        can_older: bool,
        avail_tokens: Option<u64>,
        bookmark: crate::chat::reading::Bookmark,
    ) {
        self.save_filtered(
            scope,
            workspace,
            fence,
            rows,
            can_older,
            avail_tokens,
            bookmark,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_filtered(
        &mut self,
        scope: Scope,
        workspace: &str,
        fence: Option<codenomad_client::backend::HistoryFence>,
        rows: &[Row],
        can_older: bool,
        avail_tokens: Option<u64>,
        bookmark: crate::chat::reading::Bookmark,
        filter_header: Option<String>,
    ) {
        let mut warm_messages = Vec::new();
        let mut warm_bytes = 0;
        for row in rows.iter().rev() {
            if !valid_row_id(&row.id)
                || !matches!(
                    row.role.as_str(),
                    "user" | "assistant" | "shell" | "compaction" | "system"
                )
                || !row.completed
                || (row.body.is_empty() && row.parts.is_empty())
            {
                continue;
            }
            let row_bytes = warm_weight(row);
            if warm_messages.len() == MAX_WARM_ROWS
                || warm_bytes + row_bytes > MAX_WARM_BYTES_PER_SESSION
            {
                break;
            }
            warm_messages.push(row.clone());
            warm_bytes += row_bytes;
        }
        warm_messages.reverse();
        let warm = (!warm_messages.is_empty() || (rows.is_empty() && !can_older)).then(|| {
            let can_older = can_older || warm_messages.len() < rows.len();
            let bookmark = match bookmark {
                crate::chat::reading::Bookmark::Message { id, offset }
                    if warm_messages.iter().any(|row| row.id == id) =>
                {
                    crate::chat::reading::Bookmark::Message { id, offset }
                }
                _ => crate::chat::reading::Bookmark::Latest,
            };
            Snapshot {
                can_older,
                messages: warm_messages,
                avail_tokens,
                hydrated: true,
                bookmark,
                filter_header,
            }
        });

        let mut disk_messages = Vec::new();
        let mut disk_bytes = 0;
        for row in rows.iter().rev() {
            if !valid_row_id(&row.id)
                || !matches!(row.role.as_str(), "user" | "assistant")
                || !row.completed
                || row.body.is_empty()
            {
                continue;
            }
            let row_bytes = weight(row);
            if disk_messages.len() == MAX_ROWS || disk_bytes + row_bytes > MAX_BYTES_PER_SESSION {
                break;
            }
            disk_messages.push(
                Message {
                    id: row.id.clone(),
                    role: row.role.clone(),
                    body: row.body.clone(),
                    completed: true,
                    parts: Vec::new(),
                    usage: None,
                }
                .into(),
            );
            disk_bytes += row_bytes;
        }
        disk_messages.reverse();
        let disk = (!disk_messages.is_empty()).then(|| {
            let can_older = can_older || disk_messages.len() < rows.len();
            Snapshot {
                can_older,
                messages: disk_messages,
                avail_tokens,
                hydrated: false,
                bookmark: crate::chat::reading::Bookmark::Latest,
                filter_header: None,
            }
        });

        self.entries
            .retain(|entry| !entry.scope.same_session(&scope));
        if warm.is_some() || disk.is_some() {
            let bytes = (warm_bytes + disk_bytes).max(size_of::<Entry>());
            self.insert(Entry {
                scope,
                workspace: Some(workspace.into()),
                fence,
                warm,
                disk,
                warm_bytes,
                bytes,
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.changed();
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.entries
            .iter()
            .fold(0usize, |total, entry| total.saturating_add(entry.bytes))
    }

    /// Evicts oldest in-memory warm snapshots until at least `target_free` bytes are reclaimed
    /// (retaining any compact prose-only disk stub if present, or removing the entry otherwise).
    #[cfg(test)]
    pub(crate) fn evict_warm_under_pressure(&mut self, target_free: usize) -> usize {
        self.evict_warm_under_pressure_except(target_free, None)
    }

    /// Evicts oldest in-memory warm snapshots until at least `target_free` bytes are reclaimed,
    /// preserving `protected_session` (for example an in-flight Frame-0 warm session switch).
    pub(crate) fn evict_warm_under_pressure_except(
        &mut self,
        target_free: usize,
        protected_session: Option<&str>,
    ) -> usize {
        if target_free == 0 {
            return 0;
        }
        let mut freed = 0usize;
        let mut index = 0usize;
        while index < self.entries.len() && freed < target_free {
            if protected_session == Some(self.entries[index].scope.session.as_str()) {
                index += 1;
                continue;
            }
            if self.entries[index].warm.is_some() {
                if self.entries[index].disk.is_none() {
                    if let Some(removed) = self.entries.remove(index) {
                        freed = freed.saturating_add(removed.bytes);
                    }
                    continue;
                }
                let entry = &mut self.entries[index];
                entry.warm = None;
                let prev = entry.bytes;
                let disk_only = prev
                    .saturating_sub(entry.warm_bytes)
                    .max(size_of::<Entry>());
                entry.warm_bytes = 0;
                entry.bytes = disk_only;
                freed = freed.saturating_add(prev.saturating_sub(disk_only));
            }
            index += 1;
        }
        freed
    }

    /// Returns a live, connection- and fence-current hydrated warm snapshot for `(candidate, server, root, session)`
    /// without waiting for an HTTP placement roundtrip, for synchronous Frame-0 paint on session click.
    pub(crate) fn peek_warm_session(
        &self,
        candidate: &Backend,
        server: &str,
        root: &str,
        session: &str,
    ) -> Option<Snapshot> {
        let entry = self.entries.iter().rev().find(|entry| {
            entry.scope.server == server
                && entry.scope.session == session
                && codenomad_client::same_server_path(&entry.scope.root, root)
                && entry.workspace.as_deref() == Some(candidate.workspace.as_str())
        })?;
        if !entry
            .fence
            .as_ref()
            .is_some_and(|fence| fence.matches_backend_connection(candidate) && fence.is_current())
        {
            return None;
        }
        let expected_filter = candidate.window_filter();
        entry
            .warm
            .clone()
            .filter(|snap| snap.hydrated && snap.filter_header == expected_filter)
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, scope: &Scope) -> Option<Snapshot> {
        self.get_for_filter(scope, None)
    }

    pub(crate) fn get_for_filter(
        &mut self,
        scope: &Scope,
        filter_header: Option<&str>,
    ) -> Option<Snapshot> {
        let index = self.entries.iter().position(|entry| {
            scope.same_session(&entry.scope) && scope.placement == entry.scope.placement
        })?;
        let entry = self.entries.remove(index)?;
        if entry
            .fence
            .as_ref()
            .is_some_and(|fence| !fence.is_current())
        {
            #[cfg(not(target_arch = "wasm32"))]
            self.disk.invalidated();
            return None;
        }
        let snapshot = entry
            .warm
            .clone()
            .filter(|snap| snap.filter_header.as_deref() == filter_header)
            .or_else(|| entry.disk.clone());
        self.entries.push_back(entry);
        snapshot
    }

    pub(crate) fn remove_session(&mut self, workspace: &str, session: &str) {
        self.entries.retain(|entry| {
            entry.scope.session != session
                || entry.workspace.as_deref().is_some_and(|id| id != workspace)
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    pub(crate) fn remove_workspace(&mut self, workspace: &str) {
        self.entries
            .retain(|entry| entry.workspace.as_deref().is_some_and(|id| id != workspace));
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn clear_saved(&mut self) {
        self.entries.clear();
        self.disk = super::disk::Disk::default();
    }
}
