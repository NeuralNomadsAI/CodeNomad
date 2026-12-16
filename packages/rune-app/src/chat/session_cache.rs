//! The latest settled conversation prose, available as a provisional first frame.
use crate::{Message, State, backend::Backend, history::Row};
use std::collections::VecDeque;

#[cfg(not(target_arch = "wasm32"))]
mod disk;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use disk::{FILE, poll};

const MAX_SESSIONS: usize = 12;
const MAX_ROWS: usize = 32;
const MAX_BYTES_PER_SESSION: usize = 48 * 1024;
const MAX_WARM_ROWS: usize = 120;
#[cfg(not(target_arch = "wasm32"))]
const MAX_WARM_BYTES_PER_SESSION: usize = 4 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_WARM_BYTES: usize = 24 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WARM_BYTES_PER_SESSION: usize = 2 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WARM_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    server: String,
    root: String,
    session: String,
    placement: String,
}

impl Scope {
    pub(crate) fn new(backend: &Backend, root: &str, placement: &str) -> Option<Self> {
        let scope = Self {
            server: backend.client.server_identity()?.into(),
            root: root.into(),
            session: backend.session.clone(),
            placement: placement.into(),
        };
        scope.valid().then_some(scope)
    }

    fn valid(&self) -> bool {
        !self.server.is_empty()
            && self.server.len() <= 256
            && self.root.len() <= 16 * 1024
            && codenomad_client::absolute_server_path(&self.root)
            && valid_row_id(&self.session)
            && self.placement.len() == 64
            && self.placement.bytes().all(|b| b.is_ascii_hexdigit())
    }

    fn same_session(&self, other: &Self) -> bool {
        self.server == other.server
            && self.session == other.session
            && codenomad_client::same_server_path(&self.root, &other.root)
    }
}

fn valid_row_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) messages: Vec<Row>,
    pub(crate) can_older: bool,
    pub(crate) avail_tokens: Option<u64>,
    pub(crate) hydrated: bool,
    pub(crate) bookmark: crate::chat::reading::Bookmark,
    pub(crate) filter_header: Option<String>,
}

#[derive(Clone)]
struct Entry {
    scope: Scope,
    workspace: Option<String>,
    fence: Option<codenomad_client::backend::HistoryFence>,
    warm: Option<Snapshot>,
    disk: Option<Snapshot>,
    warm_bytes: usize,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: VecDeque<Entry>,
    #[cfg(not(target_arch = "wasm32"))]
    disk: disk::Disk,
}

fn weight(row: &Row) -> usize {
    row.id.len() + row.body.len() + size_of::<Message>()
}

fn warm_weight(row: &Row) -> usize {
    crate::history::retained_bytes(std::slice::from_ref(row)).max(weight(row))
}

impl Cache {
    fn insert(&mut self, entry: Entry) {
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
    fn save(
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
    fn save_filtered(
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
        self.disk = disk::Disk::default();
    }
}

pub(crate) fn remember(s: &mut State) {
    if s.history_detached
        || s.history_error
        || !matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
    {
        return;
    }
    let Some((scope, fence)) = s
        .reader
        .as_ref()
        .filter(|reader| reader.has_visible_window() && !reader.provisional())
        .and_then(|reader| reader.snapshot_scope.as_deref())
    else {
        return;
    };
    if fence.is_current()
        && let Some((_, workspace, session)) = s.transcript_display.scope()
        && scope.session == session
    {
        let rows: Vec<_> = s
            .messages
            .iter()
            .filter(|row| !s.composer.is_optimistic(&row.id))
            .cloned()
            .collect();
        let avail = crate::shell::context_avail_tokens(s);
        let history_bounds = s.tool_diff_preferences.history_bounds.get();
        let bookmark = s.reader.as_ref().map_or_else(
            || {
                s.transcript_display
                    .reading()
                    .live_bookmark(history_bounds, false)
            },
            |reader| reader.bookmark_at(s.transcript_display.reading(), history_bounds),
        );
        let fence = fence.clone();
        let scope = scope.clone();
        let filter_header = s
            .reader
            .as_ref()
            .and_then(crate::chat::reader::Reader::installed_filter)
            .unwrap_or_else(|| crate::settings::window_filter_header(s));
        s.session_snapshots.save_filtered(
            scope,
            workspace,
            Some(fence),
            &rows,
            s.can_older,
            avail,
            bookmark,
            filter_header,
        );
    }
}

pub(super) fn invalidate_current(s: &mut State) {
    if let Some(reader) = &mut s.reader {
        reader.snapshot_scope = None;
    }
    if let Some((_, workspace, session)) = s.transcript_display.scope() {
        s.session_snapshots.remove_session(workspace, session);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn forget_saved(s: &mut State, erased: bool) {
    if erased {
        s.session_snapshots.clear_saved();
    } else {
        s.session_snapshots.clear();
    }
    crate::launcher::clear_pending_warm_preview(s, None);
    if s.reader
        .as_mut()
        .is_some_and(super::reader::Reader::forget_cached_preview)
    {
        s.messages.clear();
        s.can_older = false;
        crate::timeline::structure_changed(s);
        s.revision += 1;
    }
    if let Some(ui) = s.workspace.as_mut() {
        ui.forget_transcript_cache();
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut() {
        stashed.forget_transcript_cache();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(root: &str, session: &str) -> Scope {
        Scope {
            server: "server".into(),
            root: root.into(),
            session: session.into(),
            placement: "a".repeat(64),
        }
    }

    fn row(id: &str, body: String) -> Row {
        Message {
            id: id.into(),
            role: "user".into(),
            body,
            parts: Vec::new(),
            usage: None,
            completed: true,
        }
        .into()
    }

    #[test]
    fn bounded_cache_needs_the_attested_server_project_session_and_undo_boundary() {
        let mut cache = Cache::default();
        let target = scope("/repo", "ses-0");
        cache.save(
            target.clone(),
            "owned",
            None,
            &[row("message", "current".into())],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
        assert!(cache.get(&scope("/other", "ses-0")).is_none());
        assert!(cache.get(&scope("/repo", "ses-1")).is_none());
        assert!(
            cache
                .get(&Scope {
                    server: "another".into(),
                    ..target.clone()
                })
                .is_none()
        );
        assert!(
            cache
                .get(&Scope {
                    placement: "b".repeat(64),
                    ..target.clone()
                })
                .is_none()
        );
        assert_eq!(cache.get(&target).unwrap().messages[0].body, "current");
        for id in 1..=MAX_SESSIONS {
            cache.save(
                scope("/repo", &format!("ses-{id}")),
                "owned",
                None,
                &[row("m", "ok".into())],
                false,
                None,
                crate::chat::reading::Bookmark::Latest,
            );
        }
        assert!(cache.get(&target).is_none());
        cache.remove_session("owned", "ses-1");
        assert!(cache.get(&scope("/repo", "ses-1")).is_none());
        let large: Vec<_> = (0..(MAX_WARM_ROWS + 20))
            .map(|id| row(&format!("row-{id}"), "x".repeat(4096)))
            .collect();
        let last_id = format!("row-{}", MAX_WARM_ROWS + 19);
        cache.save(
            target.clone(),
            "owned",
            None,
            &large,
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
        let preview = cache.get(&target).unwrap();
        assert!(preview.hydrated);
        assert!(preview.can_older);
        assert!(preview.messages.len() <= MAX_WARM_ROWS);
        assert!(
            preview.messages.iter().map(warm_weight).sum::<usize>() <= MAX_WARM_BYTES_PER_SESSION
        );
        assert_eq!(preview.messages.last().unwrap().id, last_id);
        cache.remove_workspace("owned");
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn warm_cache_preserves_parts_tool_only_rows_and_empty_sessions_while_disk_stays_prose_only() {
        let mut cache = Cache::default();
        let hydrated_scope = scope("/repo", "ses-rich");
        let tool_only: Row = crate::history::decode_message(&serde_json::json!({
            "id": "a1",
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [{ "type": "reasoning", "text": "inspecting history" }]
        }))
        .unwrap()
        .into();
        let with_prose: Row = crate::history::decode_message(&serde_json::json!({
            "id": "a2",
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [
                { "type": "reasoning", "text": "verified" },
                { "type": "text", "text": "Done." }
            ]
        }))
        .unwrap()
        .into();
        cache.save(
            hydrated_scope.clone(),
            "owned",
            None,
            &[tool_only.clone(), with_prose.clone()],
            false,
            Some(1200),
            crate::chat::reading::Bookmark::Message {
                id: "a1".into(),
                offset: -12.0,
            },
        );
        let snap = cache.get(&hydrated_scope).unwrap();
        assert!(snap.hydrated);
        assert_eq!(snap.messages.len(), 2);
        assert_eq!(snap.messages[0].id, "a1");
        assert!(snap.messages[0].body.is_empty());
        assert_eq!(snap.messages[0].parts.len(), 1);
        assert!(!snap.messages[1].parts.is_empty());
        assert_eq!(
            snap.bookmark,
            crate::chat::reading::Bookmark::Message {
                id: "a1".into(),
                offset: -12.0,
            }
        );

        let empty_scope = scope("/repo", "ses-empty");
        cache.save(
            empty_scope.clone(),
            "owned",
            None,
            &[],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
        let empty = cache.get(&empty_scope).unwrap();
        assert!(empty.hydrated);
        assert!(empty.messages.is_empty());
        assert!(!empty.can_older);

        #[cfg(not(target_arch = "wasm32"))]
        {
            let encoded = disk::encode(disk::DiskPayload::from_entries(&cache.entries));
            let decoded = disk::decode(&encoded);
            // Disk format strips parts, omits tool-only rows and empty sessions, and marks stubs non-hydrated.
            assert_eq!(decoded.len(), 1);
            assert_eq!(decoded[0].scope.session, "ses-rich");
            assert!(decoded[0].warm.is_none());
            let disk_snap = decoded[0].disk.as_ref().unwrap();
            assert!(!disk_snap.hydrated);
            assert_eq!(disk_snap.messages.len(), 1);
            assert_eq!(disk_snap.messages[0].id, "a2");
            assert!(disk_snap.messages[0].parts.is_empty());
            assert!(disk_snap.can_older);
        }
    }

    #[test]
    fn oversized_warm_tool_payload_still_retains_prose_for_disk_and_fallback() {
        let mut cache = Cache::default();
        let target = scope("/repo", "ses-huge-tool");
        let huge_tool_with_short_prose: Row = crate::history::decode_message(&serde_json::json!({
            "id": "a-huge",
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [
                { "type": "reasoning", "text": "x".repeat(MAX_WARM_BYTES_PER_SESSION + 4096) },
                { "type": "text", "text": "Compact final answer." }
            ]
        }))
        .unwrap()
        .into();
        cache.save(
            target.clone(),
            "owned",
            None,
            &[huge_tool_with_short_prose],
            false,
            Some(900),
            crate::chat::reading::Bookmark::Latest,
        );
        let fallback = cache.get(&target).expect("prose fits disk budget");
        assert!(!fallback.hydrated);
        assert_eq!(fallback.messages.len(), 1);
        assert_eq!(fallback.messages[0].body, "Compact final answer.");
        assert!(fallback.messages[0].parts.is_empty());

        #[cfg(not(target_arch = "wasm32"))]
        {
            let encoded = disk::encode(disk::DiskPayload::from_entries(&cache.entries));
            let decoded = disk::decode(&encoded);
            assert_eq!(decoded.len(), 1);
            let disk_snap = decoded[0].disk.as_ref().unwrap();
            assert_eq!(disk_snap.messages.len(), 1);
            assert_eq!(disk_snap.messages[0].body, "Compact final answer.");
        }
    }

    #[test]
    fn peek_warm_session_fences_workspace_base_and_connection() {
        let mut cache = Cache::default();
        let b1 = Backend {
            workspace: "ws-1".into(),
            session: "ses-1".into(),
            ..Backend::unauthenticated("http://127.0.0.1:4101").unwrap()
        };
        let b1_same = Backend {
            session: "ses-1".into(),
            ..b1.clone()
        };
        let b1_other_ws = Backend {
            workspace: "ws-2".into(),
            ..b1.clone()
        };
        let b1_reauthed = Backend {
            workspace: "ws-1".into(),
            session: "ses-1".into(),
            ..Backend::unauthenticated("http://127.0.0.1:4101").unwrap()
        };
        let b1_other_base = Backend {
            base: "http://127.0.0.1:4102/".into(),
            ..b1.clone()
        };
        cache.save(
            scope("/repo", "ses-1"),
            "ws-1",
            Some(b1.history_fence()),
            &[row("m1", "warm body".into())],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
        assert!(
            cache
                .peek_warm_session(&b1_same, "server", "/repo", "ses-1")
                .is_some(),
            "matching workspace, base, and connection must hit warm peek"
        );
        assert!(
            cache
                .peek_warm_session(&b1_other_ws, "server", "/repo", "ses-1")
                .is_none(),
            "different workspace ID for same (server, root, session) must not hit warm peek"
        );
        assert!(
            cache
                .peek_warm_session(&b1_reauthed, "server", "/repo", "ses-1")
                .is_none(),
            "distinct Client connection after re-auth must not hit warm peek"
        );
        assert!(
            cache
                .peek_warm_session(&b1_other_base, "server", "/repo", "ses-1")
                .is_none(),
            "different base URL must not hit warm peek"
        );
    }

    #[test]
    fn warm_cache_isolates_filtered_and_unfiltered_snapshots() {
        let mut cache = Cache::default();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9100").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        let nothing = Some("tools=all;reasoning=1;system=1".to_owned());
        backend.set_window_filter(nothing.clone());
        cache.save_filtered(
            scope("/repo", "ses-1"),
            "ws-1",
            Some(backend.history_fence()),
            &[row("m1", "filtered body".into())],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
            nothing.clone(),
        );
        assert!(
            cache
                .peek_warm_session(&backend, "server", "/repo", "ses-1")
                .is_some(),
            "matching window filter must hit warm peek"
        );
        assert!(
            cache
                .get_for_filter(&scope("/repo", "ses-1"), nothing.as_deref())
                .is_some_and(|snap| snap.hydrated),
            "matching window filter must hit hydrated warm snapshot"
        );
        backend.set_window_filter(None);
        assert!(
            cache
                .peek_warm_session(&backend, "server", "/repo", "ses-1")
                .is_none(),
            "switching from filtered to unfiltered preset must not reuse stripped warm snapshot"
        );
        assert!(
            cache
                .get_for_filter(&scope("/repo", "ses-1"), None)
                .is_some_and(|snap| !snap.hydrated),
            "mismatched warm filter falls back to prose-only disk stub instead of stripped warm snapshot"
        );
    }

    #[test]
    fn retained_bytes_and_pressure_eviction_drop_oldest_warm_snapshots() {
        let mut cache = Cache::default();
        let tool_row = |id: &str| -> Row {
            crate::history::decode_message(&serde_json::json!({
                "id": id,
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [
                    { "type": "reasoning", "text": "r".repeat(64 * 1024) },
                    { "type": "text", "text": format!("prose-{id}") }
                ]
            }))
            .unwrap()
            .into()
        };
        for idx in 1..=3 {
            cache.save(
                scope("/repo", &format!("ses-{idx}")),
                "owned",
                None,
                &[tool_row(&format!("m-{idx}"))],
                false,
                None,
                crate::chat::reading::Bookmark::Latest,
            );
        }
        let before = cache.retained_bytes();
        assert!(before > 3 * 64 * 1024);
        let freed = cache.evict_warm_under_pressure(80 * 1024);
        assert!(freed >= 80 * 1024);
        assert_eq!(cache.retained_bytes(), before - freed);
        // Oldest two warm snapshots shed their hydrated warm payloads, newest stays hydrated.
        let s1 = cache.get(&scope("/repo", "ses-1")).unwrap();
        assert!(!s1.hydrated, "oldest warm snapshot should be evicted first");
        let s3 = cache.get(&scope("/repo", "ses-3")).unwrap();
        assert!(s3.hydrated, "newest warm snapshot should remain hydrated");
    }
}

#[cfg(test)]
impl Cache {
    pub(crate) fn fixture_save_warm(&mut self, workspace: &str, session: &str, rows: &[Row]) {
        self.save(
            Scope {
                server: "fixture-server".into(),
                root: "/repo".into(),
                session: session.into(),
                placement: "a".repeat(64),
            },
            workspace,
            None,
            rows,
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
}
