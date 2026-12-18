//! The latest settled conversation prose, available as a provisional first frame.
use crate::{Message, State, backend::Backend, history::Row};
use std::collections::VecDeque;

#[cfg(not(target_arch = "wasm32"))]
mod disk;
mod store;
#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use disk::FILE;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use disk::poll;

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
