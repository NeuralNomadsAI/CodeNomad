use super::{
    Cache, Entry, MAX_BYTES_PER_SESSION, MAX_ROWS, MAX_WARM_BYTES_PER_SESSION, MAX_WARM_ROWS,
    Scope, Snapshot, valid_row_id, warm_weight, weight,
};
use crate::{Message, backend::Backend, history::Row};

impl Cache {
    #[cfg(test)]
    pub(crate) fn with_limits(max_sessions: Option<usize>, max_warm_bytes: usize) -> Self {
        Self {
            entries: std::collections::VecDeque::new(),
            max_sessions,
            max_warm_bytes,
            #[cfg(not(target_arch = "wasm32"))]
            disk: super::disk::Disk::default(),
            seen: None,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn disk_changes(&self) -> usize {
        self.disk.changes
    }

    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn load_disk_bytes_for_test(&mut self, bytes: &[u8]) {
        for entry in super::disk::decode(bytes) {
            self.insert(entry);
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn encode_disk_bytes_for_test(&self) -> Vec<u8> {
        super::disk::encode(super::disk::DiskPayload::from_entries(&self.entries))
    }

    fn trim_storage(&mut self) {
        if self.entries.capacity() > self.entries.len().saturating_mul(4).saturating_add(16) {
            self.entries.shrink_to_fit();
        }
    }

    pub(super) fn insert(&mut self, entry: Entry) {
        let mut bytes = entry.bytes + self.entries.iter().map(|old| old.bytes).sum::<usize>();
        while bytes > self.max_warm_bytes
            || self
                .max_sessions
                .is_some_and(|max| self.entries.len() >= max)
        {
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
        cut_at: Option<String>,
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
            Snapshot {
                can_older,
                messages: warm_messages,
                avail_tokens,
                hydrated: true,
                bookmark: bookmark.clone(),
                filter_header,
                cut_at: cut_at.clone(),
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
                bookmark,
                filter_header: None,
                cut_at,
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
        self.trim_storage();
        freed
    }

    /// Returns a live warm snapshot or a scoped disk stub for `(candidate, server, root, session)`
    /// without waiting for an HTTP placement roundtrip, for synchronous Frame-0 paint on click.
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
                && entry
                    .workspace
                    .as_deref()
                    .is_none_or(|ws| ws == candidate.workspace)
        })?;
        if let Some(fence) = entry.fence.as_ref() {
            if !fence.matches_backend_connection(candidate) || !fence.content_current() {
                return None;
            }
        } else if entry.workspace.is_some() {
            return None;
        }
        let expected_filter = candidate.window_filter();
        let mut copy = match entry.warm.as_ref() {
            Some(warm) => {
                (warm.hydrated && warm.filter_header == expected_filter).then(|| warm.clone())?
            }
            None => entry
                .disk
                .clone()
                .filter(|snap| !snap.messages.is_empty() || !snap.holds_place())?,
        };
        // Nothing undone is painted. Rows read under a fence which still holds were cut where they
        // were read; any other copy shows where it ends by holding the boundary.
        let vouched = entry.fence.as_ref().is_some_and(|fence| fence.is_current());
        match candidate.known_undo() {
            // No row to cut: it only says where to read.
            _ if copy.messages.is_empty() && !copy.holds_place() => Some(copy),
            Some(id) if !vouched || copy.messages.iter().any(|row| row.id == id) => {
                copy.cut_at_undo(&id).then_some(copy)
            }
            _ => Some(copy),
        }
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, scope: &Scope) -> Option<Snapshot> {
        self.get_for_filter(scope, None)
            .map(|(snapshot, _)| snapshot)
    }

    /// The snapshot, and whether it is still authoritative: not across a lost connection.
    pub(crate) fn get_for_filter(
        &mut self,
        scope: &Scope,
        filter_header: Option<&str>,
    ) -> Option<(Snapshot, bool)> {
        let index = self.entries.iter().position(|entry| {
            scope.same_session(&entry.scope) && scope.placement == entry.scope.placement
        })?;
        let entry = self.entries.remove(index)?;
        if entry
            .fence
            .as_ref()
            .is_some_and(|fence| !fence.content_current())
        {
            #[cfg(not(target_arch = "wasm32"))]
            self.disk.invalidated();
            return None;
        }
        let current = entry.fence.as_ref().is_none_or(|fence| fence.is_current());
        let snapshot = entry
            .warm
            .clone()
            .filter(|snap| snap.filter_header.as_deref() == filter_header)
            .or_else(|| entry.disk.clone());
        self.entries.push_back(entry);
        snapshot.map(|snapshot| (snapshot, current))
    }

    /// The copy of this scope was saved under a fence which still holds, so it is cut at the undo
    /// staged now. A copy read from disk has no fence to say where it was cut.
    pub(crate) fn vouches(&self, scope: &Scope) -> bool {
        self.entries.iter().any(|entry| {
            scope.same_session(&entry.scope)
                && scope.placement == entry.scope.placement
                && entry.fence.as_ref().is_some_and(|fence| fence.is_current())
        })
    }

    /// Whether the reader is elsewhere than the position kept: nothing else is worth a write.
    pub(super) fn moved(&self, scope: &Scope, to: &crate::chat::reading::Bookmark) -> bool {
        let kept = self.entries.iter().find(|entry| {
            scope.same_session(&entry.scope) && scope.placement == entry.scope.placement
        });
        match kept.and_then(|entry| entry.disk.as_ref().or(entry.warm.as_ref())) {
            Some(snapshot) => !snapshot.bookmark.near(to),
            None => *to != crate::chat::reading::Bookmark::Latest,
        }
    }

    /// Moves the reading position of a conversation, its rows untouched. One whose rows cannot be
    /// kept, read on an older page, keeps the position alone.
    pub(super) fn keep_position(
        &mut self,
        scope: &Scope,
        workspace: &str,
        fence: &codenomad_client::backend::HistoryFence,
        filter_header: Option<&str>,
        bookmark: crate::chat::reading::Bookmark,
    ) {
        let older = matches!(bookmark, crate::chat::reading::Bookmark::Message { .. });
        let alone = || Snapshot {
            messages: Vec::new(),
            can_older: true,
            avail_tokens: None,
            hydrated: false,
            bookmark: bookmark.clone(),
            filter_header: None,
            cut_at: None,
        };
        let index = self.entries.iter().position(|entry| {
            scope.same_session(&entry.scope) && scope.placement == entry.scope.placement
        });
        let Some(index) = index else {
            if older {
                self.insert(Entry {
                    scope: scope.clone(),
                    workspace: Some(workspace.into()),
                    fence: Some(fence.clone()),
                    warm: None,
                    disk: Some(alone()),
                    warm_bytes: 0,
                    bytes: size_of::<Entry>(),
                });
                #[cfg(not(target_arch = "wasm32"))]
                self.disk.changed();
            }
            return;
        };
        let entry = &mut self.entries[index];
        if entry
            .warm
            .as_ref()
            .is_some_and(|warm| warm.filter_header.as_deref() != filter_header)
        {
            return;
        }
        // Rows read before a reconnection are never written again: the position is kept without.
        if older && fence.is_current() && entry.fence.as_ref().is_some_and(|old| !old.is_current())
        {
            (entry.warm, entry.disk, entry.warm_bytes) = (None, None, 0);
            (entry.fence, entry.bytes) = (Some(fence.clone()), size_of::<Entry>());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let written = entry
            .disk
            .as_ref()
            .is_some_and(|disk| disk.bookmark == bookmark);
        if let Some(warm) = &mut entry.warm {
            warm.bookmark = bookmark.clone();
        }
        match &mut entry.disk {
            Some(disk) => disk.bookmark = bookmark.clone(),
            None if older => entry.disk = Some(alone()),
            None => return,
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !written {
            self.disk.changed();
        }
    }
    /// `true` when a copy from another placement was dropped.
    pub(crate) fn invalidate_mismatched_placement(&mut self, scope: &Scope) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            !scope.same_session(&entry.scope) || entry.scope.placement == scope.placement
        });
        let dropped = self.entries.len() != before;
        if dropped {
            self.trim_storage();
            #[cfg(not(target_arch = "wasm32"))]
            self.disk.invalidated();
        }
        dropped
    }

    pub(crate) fn remove_session(&mut self, workspace: &str, session: &str) {
        self.entries.retain(|entry| {
            entry.scope.session != session
                || entry.workspace.as_deref().is_some_and(|id| id != workspace)
        });
        self.trim_storage();
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    pub(crate) fn remove_workspace(&mut self, workspace: &str) {
        self.entries
            .retain(|entry| entry.workspace.as_deref().is_some_and(|id| id != workspace));
        self.trim_storage();
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn clear_saved(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.disk = super::disk::Disk::default();
    }
}
