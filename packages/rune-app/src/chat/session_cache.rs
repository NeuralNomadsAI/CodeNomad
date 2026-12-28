//! The latest settled conversation prose, available as a provisional first frame.
use crate::session_snapshot::valid_row_id;
pub(crate) use crate::session_snapshot::{Scope, Snapshot};
use crate::{Message, State, history::Row};
use std::collections::VecDeque;

#[cfg(not(target_arch = "wasm32"))]
mod disk;
mod store;
#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use disk::FILE;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use disk::{flush, poll};

const MAX_DISK_SESSIONS: usize = 12;
#[cfg(any(
    test,
    not(any(target_os = "windows", target_os = "macos", target_os = "linux"))
))]
const MAX_SESSIONS: usize = MAX_DISK_SESSIONS;
const MAX_ROWS: usize = 32;
const MAX_BYTES_PER_SESSION: usize = 48 * 1024;
const MAX_WARM_ROWS: usize = 120;
#[cfg(not(target_arch = "wasm32"))]
const MAX_WARM_BYTES_PER_SESSION: usize = 4 * 1024 * 1024;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        test,
        not(any(target_os = "windows", target_os = "macos", target_os = "linux"))
    )
))]
const MAX_WARM_BYTES: usize = 24 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WARM_BYTES_PER_SESSION: usize = 2 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WARM_BYTES: usize = 8 * 1024 * 1024;
#[cfg(any(test, target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) const DESKTOP_WARM_MIN_BYTES: usize = 32 * 1024 * 1024;
#[cfg(any(test, target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) const DESKTOP_WARM_MAX_BYTES: usize = 512 * 1024 * 1024;

/// Sizes the native desktop warm conversation cache to ~1.5% of physical memory, clamped to
/// `[32, 512]` MiB.
#[cfg(any(test, target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn warm_bytes_for_desktop_ram(total_ram_bytes: Option<u64>) -> usize {
    let Some(ram) = total_ram_bytes.filter(|&bytes| bytes > 0) else {
        return DESKTOP_WARM_MIN_BYTES;
    };
    let scaled = ((ram as u128).saturating_mul(3) / 200).clamp(
        DESKTOP_WARM_MIN_BYTES as u128,
        DESKTOP_WARM_MAX_BYTES as u128,
    );
    usize::try_from(scaled).unwrap_or(DESKTOP_WARM_MAX_BYTES)
}

/// Tests keep fixed limits so their outcome does not depend on the host's memory.
fn platform_warm_limits() -> (Option<usize>, usize) {
    #[cfg(all(
        not(test),
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ))]
    {
        (
            None,
            warm_bytes_for_desktop_ram(codenomad_host_process::total_physical_memory_bytes()),
        )
    }
    #[cfg(any(
        test,
        not(any(target_os = "windows", target_os = "macos", target_os = "linux"))
    ))]
    {
        (Some(MAX_SESSIONS), MAX_WARM_BYTES)
    }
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
    /// The sizes of the pictures of the message holding the position, by slot: its first drawing
    /// after a restart reserves them.
    sizes: Vec<(u64, [u32; 2])>,
}

pub(crate) struct Cache {
    entries: VecDeque<Entry>,
    max_sessions: Option<usize>,
    max_warm_bytes: usize,
    #[cfg(not(target_arch = "wasm32"))]
    disk: disk::Disk,
    /// The position on screen, and when to record it.
    seen: Option<(String, crate::chat::reading::Bookmark, Option<f64>)>,
    /// Before then the view of one conversation counts as moving, and nothing is written.
    still_at: f64,
}

impl Default for Cache {
    fn default() -> Self {
        let (max_sessions, max_warm_bytes) = platform_warm_limits();
        Self {
            entries: VecDeque::new(),
            max_sessions,
            max_warm_bytes,
            #[cfg(not(target_arch = "wasm32"))]
            disk: disk::Disk::default(),
            seen: None,
            still_at: 0.0,
        }
    }
}

fn weight(row: &Row) -> usize {
    row.id.len() + row.body.len() + size_of::<Message>()
}

fn warm_weight(row: &Row) -> usize {
    crate::history::retained_bytes(std::slice::from_ref(row)).max(weight(row))
}

struct Place {
    scope: Scope,
    fence: codenomad_client::backend::HistoryFence,
    workspace: String,
    bookmark: crate::chat::reading::Bookmark,
    /// The rows can be saved too, not only the position.
    with_rows: bool,
    history_changed: bool,
}

/// What can be recorded of the screen now. It copies no row: an owed position asks on every frame.
fn recordable(s: &State) -> Option<Place> {
    if s.history_error {
        return None;
    }
    let reader = s.reader.as_ref()?;
    let (scope, fence) = reader.snapshot_scope.as_deref()?;
    let (_, workspace, session) = s.transcript_display.scope()?;
    let with_rows = !reader.history_changed
        && matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
        && reader.has_visible_window()
        && !reader.provisional()
        && fence.is_current();
    // Without its rows, a copy not yet scrolled to its place says nothing about it.
    if scope.session != session
        || !with_rows && (s.messages.is_empty() || reader.has_pending_scroll())
    {
        return None;
    }
    let bookmark = reader.bookmark_at(
        s.transcript_display.reading(),
        s.tool_diff_preferences.history_bounds.get(),
    );
    // An older page not yet measured has no end to speak of.
    if s.history_detached && bookmark == crate::chat::reading::Bookmark::Latest {
        return None;
    }
    Some(Place {
        scope: scope.clone(),
        fence: fence.clone(),
        workspace: workspace.into(),
        bookmark,
        with_rows,
        history_changed: reader.history_changed,
    })
}

/// The rows just installed were read after a lost connection, under `proof`: they are recorded
/// under it again.
pub(in crate::chat) fn adopt_read_proof(
    s: &mut State,
    proof: Option<(codenomad_client::backend::HistoryFence, String)>,
) {
    let Some(reader) = &mut s.reader else { return };
    let Some((fence, stamp)) = proof.filter(|(fence, _)| fence.is_current()) else {
        return;
    };
    if let Some((scope, old)) = reader.snapshot_scope.as_deref_mut() {
        scope.placement = stamp;
        *old = fence;
        // The rows it would put back were read before the connection was lost.
        reader.clear_sync_undo();
    }
}

/// A conversation which cannot be saved as it is, offline or previewed, still keeps the place
/// where it was read.
pub(crate) fn remember(s: &mut State) {
    if let Some(place) = recordable(s) {
        record(s, place);
    }
}
/// How long a reading position holds before it is recorded.
const PLACE_SETTLE: f64 = 0.5;
/// How long a view is still before the file is written: a hand on the wheel pauses between turns.
const WRITE_SETTLE: f64 = 2.0;

/// Records where the reader stopped: closing the application tells nothing, so a position only
/// recorded on leaving the conversation is lost.
pub(crate) fn record_place(s: &mut State, now: f64, tx: &mut rune::Tx) {
    let Some(reader) = &s.reader else { return };
    let place = reader.bookmark_at(
        s.transcript_display.reading(),
        s.tool_diff_preferences.history_bounds.get(),
    );
    let Some((_, _, session)) = s.transcript_display.scope() else {
        return;
    };
    let seen = &mut s.session_snapshots.seen;
    if seen
        .as_ref()
        .is_none_or(|(at, last, _)| at != session || !last.near(&place))
    {
        // Another conversation is not a movement: what leaving the last one owes is not held.
        let moving = seen.as_ref().is_some_and(|(at, ..)| at == session);
        s.session_snapshots.still_at = if moving { now + WRITE_SETTLE } else { 0.0 };
        *seen = Some((session.to_owned(), place, Some(now + PLACE_SETTLE)));
        tx.wake_after(std::time::Duration::from_secs_f64(PLACE_SETTLE));
    } else if seen
        .as_ref()
        .is_some_and(|(_, _, due)| due.is_some_and(|due| now >= due))
    {
        // Without a scope nothing can be written: the position stays owed.
        let moved = reader
            .snapshot_scope
            .as_deref()
            .is_none_or(|(scope, _)| s.session_snapshots.moved(scope, &place));
        let found = moved.then(|| recordable(s)).flatten();
        // Owed until it can really be recorded.
        if (!moved || found.is_some())
            && let Some((_, _, due)) = &mut s.session_snapshots.seen
        {
            *due = None;
        }
        if let Some(found) = found {
            record(s, found);
        }
    }
}
/// Whether the position on screen has had its turn to be recorded.
#[cfg(test)]
pub(crate) fn place_recorded(s: &State) -> bool {
    let (Some(reader), Some((_, _, session)), Some((at, seen, None))) = (
        &s.reader,
        s.transcript_display.scope(),
        &s.session_snapshots.seen,
    ) else {
        return false;
    };
    let bounds = s.tool_diff_preferences.history_bounds.get();
    at == session && seen.near(&reader.bookmark_at(s.transcript_display.reading(), bounds))
}

/// The filter of the rows on screen.
fn shown_filter(s: &State) -> Option<String> {
    s.reader
        .as_ref()
        .and_then(crate::chat::reader::Reader::installed_filter)
        .unwrap_or_else(|| crate::settings::window_filter_header(s))
}

/// The message a position is in.
fn held_message(bookmark: &crate::chat::reading::Bookmark) -> Option<&str> {
    match bookmark {
        crate::chat::reading::Bookmark::Message { id, .. } => Some(id),
        crate::chat::reading::Bookmark::Latest => None,
    }
}

/// The size saved for a picture of the conversation on screen.
pub(in crate::chat) fn saved_size(s: &State, storage_key: &str) -> Option<[u32; 2]> {
    let (_, _, session) = s.transcript_display.scope()?;
    s.session_snapshots.saved_size_in(session, storage_key)
}

/// Records `place`, and the sizes of the pictures its message holds.
fn record(s: &mut State, place: Place) {
    // For an undone message only the position stays.
    let sized = held_message(&place.bookmark)
        .filter(|_| !place.history_changed)
        .map(|message| {
            let sizes = s.transcript_display.pictures.sizes_of(message);
            (place.scope.clone(), sizes)
        });
    record_rows(s, place);
    if let Some((scope, sizes)) = sized {
        s.session_snapshots.keep_sizes(&scope, sizes);
    }
}

fn record_rows(s: &mut State, place: Place) {
    if place.history_changed {
        s.session_snapshots.keep_position_only(
            &place.scope,
            Some(&place.workspace),
            place.bookmark,
        );
        return;
    }
    if !place.with_rows {
        s.session_snapshots.keep_position(
            &place.scope,
            &place.workspace,
            &place.fence,
            place.bookmark,
        );
        return;
    }
    let rows: Vec<_> = s
        .messages
        .iter()
        .filter(|row| !s.composer.is_optimistic(&row.id))
        .cloned()
        .collect();
    let avail = s.shell.context_avail_tokens(s);
    let filter_header = shown_filter(s);
    // Kept with the copy: read back from disk, it has no fence to say where it was cut.
    let history = &s.transcript_display.messages;
    let cut_at = history
        .confirmed_revert()
        .filter(|_| history.visible(&s.messages).len() == s.messages.len())
        .map(str::to_owned);
    s.session_snapshots.save_filtered(
        place.scope,
        &place.workspace,
        Some(place.fence),
        &rows,
        s.can_older,
        avail,
        place.bookmark,
        filter_header,
        cut_at,
        s.history_detached,
    );
}
pub(super) fn invalidate_current(s: &mut State) {
    let mut read = None;
    if let Some(reader) = &mut s.reader {
        reader.history_changed = true;
        reader.clear_sync_undo();
        read = reader.snapshot_scope.as_deref().map(|(scope, _)| scope);
    }
    if let Some((_, workspace, session)) = s.transcript_display.scope() {
        let read = read.filter(|scope| scope.session == session);
        s.session_snapshots.drop_rows(workspace, session, read);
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
