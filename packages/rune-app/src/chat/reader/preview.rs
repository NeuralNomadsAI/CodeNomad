//! Prefetched windows, provisional previews and first-draw placement.

use super::{FastTailWindow, PrefetchedWindow, Reader};
use crate::{
    State,
    chat::reading::{Bookmark, Reading},
};
use codenomad_client::Receiver;
use std::sync::atomic::Ordering::SeqCst;

impl Reader {
    pub(crate) fn prefetch(
        &mut self,
        stamp: String,
        window: Receiver<(String, crate::history::Page)>,
        fence: codenomad_client::backend::WindowFence,
    ) {
        self.prefetched = Some(Box::new(PrefetchedWindow {
            stamp,
            response: window,
            fence,
        }));
    }

    pub(crate) fn prefetch_fast_tail(
        &mut self,
        response: Receiver<codenomad_client::backend::PrefetchedTailPage>,
        fence: codenomad_client::backend::WindowFence,
        revert_boundary: Option<String>,
    ) {
        self.fast_tail = Some(Box::new(FastTailWindow {
            response,
            fence,
            revert_boundary,
            asked_at: (self.generation, self.connection.load(SeqCst)),
        }));
    }

    /// The last messages can catch a reply under way, whose following text the live reader cannot
    /// place: it does not have the row. They are read again when the next failed read reports.
    pub(in crate::chat) fn read_unfinished_reply(
        &mut self,
        shown: &[crate::history::Row],
        backend: &crate::backend::Backend,
        wake: &codenomad_client::Wake,
    ) {
        if self.fast_tail_preview
            && shown
                .iter()
                .any(|row| row.role == "assistant" && !row.completed)
        {
            self.asked_last_messages = false;
            self.read_last_messages(backend, wake);
        }
    }

    /// A conversation switch left the screen with no row and no read on its way.
    pub(crate) fn want_last_messages(&mut self) {
        self.read_again = true;
    }

    /// A read of them was lost: the empty screen asks once more, never again after that.
    fn lose_last_messages(&mut self) {
        self.fast_tail = None;
        if !std::mem::replace(&mut self.retried_last_messages, true) {
            self.asked_last_messages = false;
            self.read_again = true;
        }
    }

    /// The screen has no row, and the window gave up or an earlier read was lost: the preview of a
    /// conversation switch, once.
    pub(in crate::chat) fn read_last_messages(
        &mut self,
        backend: &crate::backend::Backend,
        wake: &codenomad_client::Wake,
    ) {
        if (self.parked || self.read_again) && !self.asked_last_messages && self.fast_tail.is_none()
        {
            self.ask_last_messages(backend, wake, None);
        }
    }

    /// OpenCode answers again and the screen has no row: the last messages do not wait for the
    /// window, whose placement proof can be slow. A read asked while it was away is dropped.
    pub(in crate::chat) fn read_last_messages_on_reconnect(
        &mut self,
        backend: &crate::backend::Backend,
        wake: &codenomad_client::Wake,
    ) {
        self.fast_tail = None;
        self.retried_last_messages = false;
        self.ask_last_messages(backend, wake, None);
    }

    /// Not for a reader who was at an older message, unless the read around it failed with nothing
    /// on screen. `behind` is a staged undo already known to take most of the fast tail.
    fn ask_last_messages(
        &mut self,
        backend: &crate::backend::Backend,
        wake: &codenomad_client::Wake,
        behind: Option<String>,
    ) {
        if self.installed
            || self.hidden
            || !matches!(self.bookmark, Bookmark::Latest) && !(self.opening_place && self.parked)
            || self.resuming_oldest()
        {
            return;
        }
        self.asked_last_messages = true;
        let fence = backend.history_fence().prefetched_window_fence();
        let (send, receive) = codenomad_client::bounded(1);
        let (backend, wake, current) = (backend.clone(), wake.clone(), fence.clone());
        crate::platform::spawn(async move {
            let read = async {
                match behind {
                    Some(boundary) => backend.prefetch_behind_undo(boundary, &current).await,
                    None => backend.prefetch_last_messages(&current).await,
                }
            };
            if let Some(Some(tail)) = codenomad_client::runtime::until_closed(&send, read).await {
                let _ = send.try_send(tail);
            }
            // A failed read is seen as closed by the frame this wakes.
            drop(send);
            wake();
        });
        self.prefetch_fast_tail(receive, fence, None);
    }

    pub(crate) fn has_fast_tail_preview(&self) -> bool {
        self.fast_tail_preview
    }

    /// The last messages are still on their way; rows may arrive live before them.
    pub(in crate::chat) fn reading_last_messages(&self) -> bool {
        self.asked_last_messages && !self.fast_tail_preview && self.fast_tail.is_some()
    }

    /// The live reader holds this row and writes to it.
    pub(in crate::chat) fn note_live(&mut self, id: &str) {
        if !self.installed && !self.live_rows.contains(id) {
            self.live_rows.insert(id.into());
        }
    }

    /// An entry leaves with its row, or once the reply is complete.
    pub(in crate::chat) fn forget_finished_live(&mut self, rows: &[crate::history::Row]) {
        self.live_rows
            .retain(|id| rows.iter().any(|row| row.id == *id && !row.completed));
    }

    pub(in crate::chat) fn holds_live(&self, id: &str) -> bool {
        self.live_rows.contains(id)
    }

    pub(crate) fn has_unhydrated_preview(&self) -> bool {
        self.unhydrated_preview
    }

    pub(crate) fn take_fast_tail(
        &mut self,
        backend: &crate::backend::Backend,
        wake: &codenomad_client::Wake,
        has_visible: impl FnOnce(&[crate::history::Row]) -> bool,
    ) -> Option<(Vec<crate::history::Row>, bool)> {
        let pending = self.fast_tail.as_ref()?;
        if self.installed {
            self.fast_tail = None;
            return None;
        }
        // Outdated by a reconnection or a change of the conversation.
        if pending.asked_at != (self.generation, self.connection.load(SeqCst))
            || !pending.fence.boundary().is_current()
        {
            self.lose_last_messages();
            return None;
        }
        let tail = match pending.response.try_recv() {
            Err(codenomad_client::TryRecvError::Empty) => return None,
            Ok(tail) => tail,
            Err(codenomad_client::TryRecvError::Closed) => {
                self.lose_last_messages();
                return None;
            }
        };
        let pending = self.fast_tail.take()?;
        // The boundary came with the bind and leaves too little of this tail: the last messages
        // are read again, further back.
        if let Some(boundary) = pending.revert_boundary.as_deref()
            && tail.short_of_undo(Some(boundary))
        {
            self.ask_last_messages(backend, wake, Some(boundary.to_owned()));
            if self.fast_tail.is_some() {
                return None;
            }
        }
        let (rows, has_older) =
            tail.apply_revert_and_publish(backend, pending.revert_boundary.as_deref())?;
        if has_older && !has_visible(&rows) {
            return None;
        }
        self.provisional = Some(Some(pending.fence.boundary()));
        // Keep the Stage-1 tail preview visible across normal streaming deltas until the live
        // reader installs the authoritative window; HistoryFence still expires it on revert,
        // prune, move or disconnect.
        self.provisional_window = None;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        self.provisional_empty = false;
        self.fast_tail_preview = true;
        Some((rows, has_older))
    }

    pub(in crate::chat) fn cold_start(&mut self) {
        self.pending_placement = true;
        self.cold_initial = true;
    }

    pub(crate) fn prioritize_first_draw(&mut self) {
        self.first_draw = Some(rune::Live::new([0.0; 4]));
    }

    pub(crate) fn awaiting_first_draw(&self) -> Option<&rune::Live<[f32; 4]>> {
        self.first_draw.as_ref().filter(|rect| rect.get()[3] <= 0.0)
    }

    pub(crate) fn suspend_initial_for_selection(&mut self) {
        if self.installed || self.hidden {
            return;
        }
        self.stop_content();
        self.selection_suspended = true;
    }

    pub(in crate::chat) fn resume_after_selection(&mut self) {
        if std::mem::take(&mut self.selection_suspended) {
            self.resume(self.bookmark.clone());
        }
    }

    pub(crate) fn take_prefetched(&mut self) -> Option<crate::history::Page> {
        if self.generation != 0 || self.connection.load(SeqCst) != 0 || self.installed {
            self.prefetched = None;
        }
        let pending = self.prefetched.as_ref()?;
        if !pending.fence.boundary().is_current() {
            self.prefetched = None;
            return None;
        }
        let result = match pending.response.try_recv() {
            Err(codenomad_client::TryRecvError::Empty) => return None,
            Ok((stamp, page))
                if stamp == pending.stamp
                    && (!page.rows.is_empty()
                        || (page.older.is_none() && page.newer.is_none())) =>
            {
                self.fast_tail = None;
                self.fast_tail_preview = false;
                self.provisional = Some(Some(pending.fence.boundary()));
                // Keep the prefetched preview visible across normal live SSE updates until the
                // live reader installs the authoritative window; HistoryFence still expires it on
                // revert, prune, move or disconnect.
                self.provisional_window = None;
                self.cached_preview = false;
                self.unhydrated_preview = false;
                self.provisional_empty = page.rows.is_empty();
                Some(page)
            }
            _ => None,
        };
        self.prefetched = None;
        result
    }

    pub(crate) fn provisional(&self) -> bool {
        self.pending_placement || self.provisional.is_some()
    }

    pub(crate) fn has_empty_preview(&self) -> bool {
        self.provisional_empty && self.provisional.is_some()
    }

    pub(super) fn has_latest_preview(&self) -> bool {
        self.resuming_latest() && self.provisional.is_some()
    }

    pub(in crate::chat) fn preview_initial(
        &mut self,
        fence: codenomad_client::backend::HistoryFence,
        page: &crate::history::Page,
    ) -> bool {
        if self.installed
            || self.resuming_oldest()
            || (page.rows.is_empty() && (page.older.is_some() || page.newer.is_some()))
        {
            return false;
        }
        self.pending_placement = false;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.provisional = Some(Some(fence));
        // A live preview supersedes any prefetched or cached one: its watch must not expire it.
        self.provisional_window = None;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        self.provisional_empty = page.rows.is_empty();
        self.pending_scroll = !self.provisional_empty;
        true
    }

    pub(in crate::chat) fn preview_latest(
        &mut self,
        fence: codenomad_client::backend::HistoryFence,
        reading: &Reading,
        displayed: (&mut Vec<crate::history::Row>, &mut bool),
        preview: crate::history::Page,
    ) -> bool {
        if !self.resuming_latest() || self.user_scrolled_while_resuming(reading) {
            return false;
        }
        let previous = (
            std::mem::replace(displayed.0, preview.rows),
            std::mem::replace(displayed.1, preview.older.is_some()),
        );
        if self.installed && self.provisional.is_none() {
            self.tail_fallback = Some(previous);
        }
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.provisional = Some(Some(fence));
        self.provisional_window = None;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        self.provisional_empty = false;
        self.pending_scroll = true;
        true
    }

    pub(in crate::chat) fn provisional_expired(&self) -> bool {
        self.provisional
            .as_ref()
            .and_then(Option::as_ref)
            .is_some_and(|fence| !fence.is_current())
            || self
                .provisional_window
                .as_ref()
                .is_some_and(|fence| !fence.preview_current())
    }

    pub(in crate::chat) fn revoke_prefetch(&mut self) -> bool {
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.provisional_window = None;
        self.provisional_empty = false;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        self.cached_context_avail = None;
        self.tail_fallback = None;
        // The rows are going: the last messages may be read again.
        self.asked_last_messages = false;
        self.retried_last_messages = false;
        self.read_again = false;
        self.live_rows.clear();
        self.provisional.take().is_some()
    }

    /// A preview whose fence closed loses its authority, not its display: its rows stay,
    /// provisional, until something replaces them. Returns what to show instead, if anything:
    /// the confirmed rows set aside for it, or nothing for an empty preview.
    pub(in crate::chat) fn expire_preview(&mut self) -> Option<(Vec<crate::history::Row>, bool)> {
        if self.tail_fallback.is_some() || self.provisional_empty {
            return Some(self.drop_preview());
        }
        self.prefetched = None;
        self.fast_tail = None;
        self.provisional_window = None;
        if let Some(fence) = &mut self.provisional {
            *fence = None;
        }
        None
    }

    /// For rows which must not stay.
    pub(in crate::chat) fn drop_preview(&mut self) -> (Vec<crate::history::Row>, bool) {
        let prior = self.tail_fallback.take().unwrap_or_default();
        self.revoke_prefetch();
        prior
    }

    /// Whether the rows painted stop before the latest message, as an older page read does.
    pub(crate) fn set_history_gap(&mut self, gap: bool) {
        self.gap = gap;
    }

    /// The rows are cleared: until a read installs a window again, a preview may take their place.
    pub(in crate::chat) fn forget_window(&mut self) {
        self.installed = false;
    }

    pub(in crate::chat) fn has_confirmed_fallback(&self) -> bool {
        self.tail_fallback.is_some()
    }

    pub(in crate::chat) fn refresh_stale_initial_window(&mut self) {
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        if !self.hidden && !self.installed {
            self.resume(self.bookmark.clone());
        }
    }

    pub(crate) fn mark_cached_preview(
        &mut self,
        boundary: codenomad_client::backend::HistoryFence,
    ) -> bool {
        self.cached_preview = self.mark_initial_preview(boundary);
        self.unhydrated_preview = false;
        self.cached_preview
    }

    pub(crate) fn mark_unhydrated_cached_preview(
        &mut self,
        boundary: codenomad_client::backend::HistoryFence,
    ) -> bool {
        self.cached_preview = self.mark_initial_preview(boundary);
        self.unhydrated_preview = self.cached_preview;
        self.cached_preview
    }

    pub(crate) fn mark_cached_empty_preview(
        &mut self,
        boundary: codenomad_client::backend::HistoryFence,
    ) -> bool {
        if !self.mark_cached_preview(boundary) {
            return false;
        }
        self.provisional_empty = true;
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn forget_cached_preview(&mut self) -> bool {
        self.snapshot_scope = None;
        if self.cached_preview {
            self.revoke_prefetch();
            return true;
        }
        false
    }

    /// Rows kept in memory across a lost connection: shown, without authority.
    pub(crate) fn mark_lost_preview(
        &mut self,
        boundary: &codenomad_client::backend::HistoryFence,
        hydrated: bool,
    ) -> bool {
        self.cached_preview = boundary.content_current() && self.begin_preview(None);
        self.unhydrated_preview = self.cached_preview && !hydrated;
        self.cached_preview
    }

    pub(in crate::chat) fn mark_initial_preview(
        &mut self,
        boundary: codenomad_client::backend::HistoryFence,
    ) -> bool {
        boundary.is_current() && self.begin_preview(Some(boundary))
    }

    fn begin_preview(&mut self, fence: Option<codenomad_client::backend::HistoryFence>) -> bool {
        if self.hidden || self.installed {
            return false;
        }
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.provisional_empty = false;
        self.provisional = Some(fence);
        // This preview supersedes any earlier one: the replaced watch must not expire it.
        // `mark_cached_preview` sets `cached_preview` again for a cached snapshot.
        self.provisional_window = None;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        true
    }
}

pub(crate) fn placement_pending(s: &State) -> bool {
    s.placement_pending()
}
