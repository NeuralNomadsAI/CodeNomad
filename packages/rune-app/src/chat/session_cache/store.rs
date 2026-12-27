use super::{
    Cache, Entry, MAX_BYTES_PER_SESSION, MAX_ROWS, MAX_WARM_BYTES_PER_SESSION, MAX_WARM_ROWS,
    Scope, Snapshot, held_message, valid_row_id, warm_weight, weight,
};
use crate::chat::media::{MAX_SAVED, slot};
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
            still_at: 0.0,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn disk_writes(&self) -> usize {
        self.disk.writes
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
            false,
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
        // The rows do not reach the latest message.
        older_page: bool,
    ) {
        // An answer still being written is kept where the reader stopped on it.
        let at = match &bookmark {
            crate::chat::reading::Bookmark::Message { id, .. } => Some(id.as_str()),
            crate::chat::reading::Bookmark::Latest => None,
        };
        let candidates: Vec<&Row> = rows
            .iter()
            .filter(|row| {
                valid_row_id(&row.id)
                    && matches!(
                        row.role.as_str(),
                        "user" | "assistant" | "shell" | "compaction" | "system"
                    )
                    && (row.completed || at == Some(row.id.as_str()))
                    && (!row.body.is_empty() || !row.parts.is_empty())
            })
            .collect();
        // The newest rows, or those around a place they do not reach.
        let mut range = warm_range(&candidates, candidates.len().saturating_sub(1));
        if let Some(place) = candidates
            .iter()
            .position(|row| at == Some(row.id.as_str()))
            && !range.contains(&place)
        {
            range = warm_range(&candidates, place);
        }
        let ends_early = older_page || range.end < candidates.len();
        let warm_messages: Vec<Row> = candidates[range].iter().map(|row| (*row).clone()).collect();
        let warm_bytes = warm_messages.iter().map(warm_weight).sum::<usize>();
        let warm = (!warm_messages.is_empty() || (rows.is_empty() && !can_older)).then(|| {
            let can_older = can_older || warm_messages.len() < rows.len();
            Snapshot {
                can_older,
                messages: warm_messages,
                avail_tokens,
                hydrated: true,
                ends_early,
                bookmark: bookmark.clone(),
                filter_header,
                cut_at: cut_at.clone(),
            }
        });

        // An older page is not the prose to show after a restart: what is kept stays.
        let disk = if older_page {
            let kept = self
                .entries
                .iter()
                .find(|entry| {
                    scope.same_session(&entry.scope) && scope.placement == entry.scope.placement
                })
                // Only rows still proven go along. Those read back from the file are not: an undo
                // committed meanwhile leaves the record of the conversation as it was.
                .filter(|entry| entry.fence.as_ref().is_some_and(|fence| fence.is_current()))
                .and_then(|entry| entry.disk.clone());
            let mut disk = kept.unwrap_or_else(|| position_only(bookmark.clone()));
            disk.bookmark = bookmark;
            (!disk.messages.is_empty() || !disk.holds_place()).then_some(disk)
        } else {
            latest_prose(rows, can_older, avail_tokens, bookmark, cut_at)
        };
        let disk_bytes: usize = disk
            .as_ref()
            .map_or(0, |disk| disk.messages.iter().map(weight).sum());
        // The history page read after a restart records the position before anything is drawn.
        let bookmark_of = warm.as_ref().or(disk.as_ref()).map(|copy| &copy.bookmark);
        let message = bookmark_of.and_then(held_message);
        let sizes = self
            .entries
            .iter()
            .find(|entry| entry.scope.same_session(&scope) && entry.message() == message)
            .map(|entry| entry.sizes.clone())
            .unwrap_or_default();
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
                sizes,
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
        } else if entry.workspace.is_some() && !entry.scope.placement.is_empty() {
            return None;
        }
        let expected_filter = candidate.window_filter();
        let mut copy = match entry.warm.as_ref() {
            Some(warm) if warm.hydrated && warm.filter_header == expected_filter => warm.clone(),
            // Rows of another filter are not shown; where the reader was still holds.
            Some(_) => entry.disk.clone().filter(|snap| !snap.holds_place())?,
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
        let index = self
            .entries
            .iter()
            .position(|entry| scope.finds(&entry.scope))?;
        let mut entry = self.entries.remove(index)?;
        if entry
            .fence
            .as_ref()
            .is_some_and(|fence| !fence.content_current())
        {
            #[cfg(not(target_arch = "wasm32"))]
            self.disk.invalidated();
            entry = entry.position_alone()?;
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
        let kept = self.entries.iter().find(|entry| scope.finds(&entry.scope));
        match kept.and_then(|entry| entry.disk.as_ref().or(entry.warm.as_ref())) {
            Some(snapshot) => !snapshot.bookmark.near(to),
            None => *to != crate::chat::reading::Bookmark::Latest,
        }
    }

    /// Moves the reading position of a conversation, its rows untouched. One whose rows cannot be
    /// kept, offline or previewed, keeps the position alone.
    pub(super) fn keep_position(
        &mut self,
        scope: &Scope,
        workspace: &str,
        fence: &codenomad_client::backend::HistoryFence,
        bookmark: crate::chat::reading::Bookmark,
    ) {
        let older = matches!(bookmark, crate::chat::reading::Bookmark::Message { .. });
        let alone = || position_only(bookmark.clone());
        let index = self
            .entries
            .iter()
            .position(|entry| scope.finds(&entry.scope));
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
                    sizes: Vec::new(),
                });
                #[cfg(not(target_arch = "wasm32"))]
                self.disk.changed();
            }
            return;
        };
        let entry = &mut self.entries[index];
        // At the end, a position alone says nothing.
        if !older && entry.scope.placement.is_empty() {
            self.entries.remove(index);
            #[cfg(not(target_arch = "wasm32"))]
            self.disk.changed();
            return;
        }
        // An older page is not what to show at the end: the messages kept on disk are.
        if !older && entry.warm.as_ref().is_some_and(|warm| warm.ends_early) {
            entry.bytes = entry
                .bytes
                .saturating_sub(entry.warm_bytes)
                .max(size_of::<Entry>());
            (entry.warm, entry.warm_bytes) = (None, 0);
        }
        if entry.message() != held_message(&bookmark) {
            entry.sizes.clear();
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
    /// Adds what is drawn of the message holding the position to the sizes kept with it.
    pub(super) fn keep_sizes(&mut self, scope: &Scope, drawn: Vec<(u64, [u32; 2])>) {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| scope.finds(&entry.scope))
        else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let before = entry.sizes.clone();
        for (slot, size) in drawn {
            match entry.sizes.iter_mut().find(|kept| kept.0 == slot) {
                Some(kept) => kept.1 = size,
                None => entry.sizes.push((slot, size)),
            }
        }
        entry.sizes.truncate(MAX_SAVED);
        #[cfg(not(target_arch = "wasm32"))]
        if entry.sizes != before {
            self.disk.changed();
        }
    }

    /// The size saved for the picture of `storage_key`, in the conversation `session`.
    pub(super) fn saved_size_in(&self, session: &str, storage_key: &str) -> Option<[u32; 2]> {
        let mut entries = self.entries.iter().rev();
        let entry = entries.find(|entry| entry.scope.session == session)?;
        let wanted = slot(storage_key);
        let mut sizes = entry.sizes.iter();
        sizes.find(|kept| kept.0 == wanted).map(|kept| kept.1)
    }

    /// A picture which cannot be drawn has no place to reserve.
    pub(in crate::chat) fn forget_size(&mut self, slot: u64) {
        let mut forgotten = false;
        for entry in &mut self.entries {
            let before = entry.sizes.len();
            entry.sizes.retain(|kept| kept.0 != slot);
            forgotten |= entry.sizes.len() != before;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if forgotten {
            self.disk.changed();
        }
        #[cfg(target_arch = "wasm32")]
        let _ = forgotten;
    }

    /// Keeps where a conversation was read and nothing of it: no row, identity or fence comes in.
    pub(super) fn keep_position_only(
        &mut self,
        scope: &Scope,
        workspace: Option<&str>,
        bookmark: crate::chat::reading::Bookmark,
    ) {
        let message = matches!(bookmark, crate::chat::reading::Bookmark::Message { .. });
        let mut same = self
            .entries
            .iter()
            .filter(|entry| entry.scope.same_session(scope));
        // Asked at every sync: only a change is worth a write.
        let unchanged = match (same.next(), same.next()) {
            (None, _) => !message,
            (Some(entry), None) => {
                message
                    && entry.scope.placement.is_empty()
                    && entry.sizes.is_empty()
                    && entry
                        .disk
                        .as_ref()
                        .is_some_and(|disk| disk.bookmark.near(&bookmark))
            }
            _ => false,
        };
        if unchanged {
            return;
        }
        self.entries
            .retain(|entry| !entry.scope.same_session(scope));
        if let Some(entry) = Entry::alone(scope, workspace, bookmark) {
            self.insert(entry);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.changed();
    }

    /// The rows of the entries `lost` picks go, where they were read stays. `true` when one did.
    fn keep_positions_of(&mut self, lost: impl Fn(&Entry) -> bool) -> bool {
        if !self.entries.iter().any(&lost) {
            return false;
        }
        self.entries = std::mem::take(&mut self.entries)
            .into_iter()
            .filter_map(|entry| {
                if lost(&entry) {
                    entry.position_alone()
                } else {
                    Some(entry)
                }
            })
            .collect();
        self.trim_storage();
        true
    }

    /// A history which changes off screen writes nothing by itself: the rows read before it go,
    /// from the file too. Only the newest entries, which the file holds, are looked at each time.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn drop_outdated_rows(&mut self) {
        let outdated = |entry: &Entry| {
            entry
                .fence
                .as_ref()
                .is_some_and(|fence| !fence.history_current())
        };
        let newest = self.entries.iter().rev().take(super::MAX_DISK_SESSIONS);
        if newest.into_iter().any(outdated) && self.keep_positions_of(outdated) {
            self.disk.invalidated();
        }
    }

    /// The history of a conversation changed: its copies go, where it was read stays. `read` is
    /// the scope it is read under, which tells it from the same session of another server or folder.
    pub(crate) fn drop_rows(&mut self, workspace: &str, session: &str, read: Option<&Scope>) {
        self.keep_positions_of(|entry| {
            entry.scope.session == session
                && read.is_none_or(|scope| scope.same_session(&entry.scope))
                && entry.workspace.as_deref().is_none_or(|id| id == workspace)
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.invalidated();
    }

    /// `true` when the rows of a copy from another placement were dropped.
    pub(crate) fn invalidate_mismatched_placement(&mut self, scope: &Scope) -> bool {
        let dropped = self.keep_positions_of(|entry| {
            scope.same_session(&entry.scope) && !scope.finds(&entry.scope)
        });
        #[cfg(not(target_arch = "wasm32"))]
        if dropped {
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

/// The rows of a copy around `anchor`, within its bounds.
fn warm_range(rows: &[&Row], anchor: usize) -> std::ops::Range<usize> {
    let Some(mut bytes) = rows.get(anchor).map(|row| warm_weight(row)) else {
        return 0..0;
    };
    if bytes > MAX_WARM_BYTES_PER_SESSION {
        return 0..0;
    }
    let (mut from, mut to) = (anchor, anchor + 1);
    loop {
        let held = (from, to);
        let next = [(to < rows.len()).then_some(to), from.checked_sub(1)];
        for index in next.into_iter().flatten() {
            let size = warm_weight(rows[index]);
            if to - from < MAX_WARM_ROWS && bytes + size <= MAX_WARM_BYTES_PER_SESSION {
                bytes += size;
                if index == to {
                    to += 1;
                } else {
                    from -= 1;
                }
            }
        }
        if held == (from, to) {
            return from..to;
        }
    }
}

/// The last messages as text, which the disk keeps.
fn latest_prose(
    rows: &[Row],
    can_older: bool,
    avail_tokens: Option<u64>,
    bookmark: crate::chat::reading::Bookmark,
    cut_at: Option<String>,
) -> Option<Snapshot> {
    let mut messages = Vec::new();
    let mut bytes = 0;
    for row in rows.iter().rev() {
        if !valid_row_id(&row.id)
            || !matches!(row.role.as_str(), "user" | "assistant")
            || !row.completed
            || row.body.is_empty()
        {
            continue;
        }
        let row_bytes = weight(row);
        if messages.len() == MAX_ROWS || bytes + row_bytes > MAX_BYTES_PER_SESSION {
            break;
        }
        messages.push(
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
        bytes += row_bytes;
    }
    messages.reverse();
    (!messages.is_empty()).then(|| Snapshot {
        can_older: can_older || messages.len() < rows.len(),
        messages,
        avail_tokens,
        hydrated: false,
        ends_early: false,
        bookmark,
        filter_header: None,
        cut_at,
    })
}

impl Entry {
    /// What stays of a conversation whose rows cannot be vouched for: where it was read, which
    /// does not depend on the identity of its history. The end needs nothing kept.
    fn alone(
        scope: &Scope,
        workspace: Option<&str>,
        bookmark: crate::chat::reading::Bookmark,
    ) -> Option<Self> {
        matches!(bookmark, crate::chat::reading::Bookmark::Message { .. }).then(|| Self {
            scope: Scope {
                placement: String::new(),
                ..scope.clone()
            },
            workspace: workspace.map(Into::into),
            fence: None,
            warm: None,
            disk: Some(position_only(bookmark)),
            warm_bytes: 0,
            bytes: size_of::<Self>(),
            sizes: Vec::new(),
        })
    }

    fn message(&self) -> Option<&str> {
        let copy = self.disk.as_ref().or(self.warm.as_ref())?;
        held_message(&copy.bookmark)
    }

    fn position_alone(&self) -> Option<Self> {
        let copy = self.disk.as_ref().or(self.warm.as_ref())?;
        Self::alone(
            &self.scope,
            self.workspace.as_deref(),
            copy.bookmark.clone(),
        )
    }
}

pub(super) fn position_only(bookmark: crate::chat::reading::Bookmark) -> Snapshot {
    Snapshot {
        messages: Vec::new(),
        can_older: true,
        avail_tokens: None,
        hydrated: false,
        ends_early: false,
        bookmark,
        filter_header: None,
        cut_at: None,
    }
}
