use super::reading::Bookmark;
use crate::transport::Event;
use codenomad_client::{
    Receiver, bounded,
    recovery::{
        ReadingLane,
        demand::{self, Demand},
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64},
};

pub(crate) const FIRST_DRAW_ROWS: usize = 12;

struct SyncUndo {
    generation: u64,
    connection: u64,
    page: crate::history::Page,
    version: u64,
    bookmark: Bookmark,
    bookmark_width: f32,
    width_grew_while_deferred: bool,
    resume_manual_seq: Option<u64>,
    gap: bool,
    messages: Vec<crate::history::Row>,
    can_older: bool,
    history_detached: bool,
    trimmed_older: bool,
    trimmed_newer: bool,
    saved_seq: u64,
    saved_offset: f32,
    saved_max: f32,
    age: u8,
    last_clock: Option<f64>,
}

struct DeferredSync {
    generation: u64,
    connection: u64,
    event: Event,
    stage: u8,
    min_seq: u64,
    last_clock: Option<f64>,
    last_seq: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum ManualProbeWait {
    Idle,
    Armed,
    Waiting {
        clock: f64,
        scroll_seq: u64,
        manual_seq: u64,
    },
    Settled(u64),
}

pub(crate) struct Reader {
    request: Demand,
    events: Receiver<(u64, u64, Event)>,
    connection: Arc<AtomicU64>,
    #[cfg(target_arch = "wasm32")]
    revoked: Arc<AtomicBool>,
    generation: u64,
    prefetched: Option<Box<PrefetchedWindow>>,
    fast_tail: Option<Box<FastTailWindow>>,
    /// `Some(None)`: its fence closed, and the rows it showed are still on screen.
    provisional: Option<Option<codenomad_client::backend::HistoryFence>>,
    provisional_window: Option<Box<codenomad_client::backend::WindowFence>>,
    provisional_empty: bool,
    cached_preview: bool,
    unhydrated_preview: bool,
    fast_tail_preview: bool,
    /// The last messages were asked for once, the window having given up.
    asked_last_messages: bool,
    /// A read of them was lost, or none was made.
    read_again: bool,
    /// A lost read of them was already made again.
    retried_last_messages: bool,
    /// Rows with live text before a window: a reading does not overwrite them.
    live_rows: std::collections::HashSet<String>,
    tail_fallback: Option<(Vec<crate::history::Row>, bool)>,
    pub(crate) pending_placement: bool,
    cold_initial: bool,
    first_draw: Option<rune::Live<[f32; 4]>>,
    /// The demand under which the saved copy was dropped: nothing is recorded until the rows of
    /// a later one are installed.
    pub(crate) copy_dropped: Option<u64>,
    pub(crate) snapshot_scope: Option<
        Box<(
            super::session_cache::Scope,
            codenomad_client::backend::HistoryFence,
        )>,
    >,
    pub(crate) cached_context_avail: Option<u64>,
    selection_suspended: bool,
    bookmark: Bookmark,
    bookmark_width: f32,
    width_grew_while_deferred: bool,
    resume_manual_seq: Option<u64>,
    reconciled_manual_scroll: bool,
    last_taken: Option<(u64, u64)>,
    deferred_sync: Option<Box<DeferredSync>>,
    sync_undo: Option<Box<SyncUndo>>,
    awaiting_manual_probe: ManualProbeWait,
    installed: bool,
    hidden: bool,
    resume_pending: bool,
    filter_target: Option<demand::Target>,
    resume_oldest: bool,
    resume_latest: bool,
    awaiting_anchor: bool,
    offline_send: bool,
    reconnect_sync_pending: bool,
    pending_scroll: bool,
    /// A conversation is opened on its saved place, with no row on screen yet.
    opening_place: bool,
    gap: bool,
    parked: bool,
    /// The history can never be read: the conversation is what is sent and received from now on.
    unreadable: bool,
    activity: Option<(bool, u64)>,
    settling: bool,
    settled_inbox: Vec<String>,
    settled_confirmations: Vec<String>,
    requested_filter: Option<String>,
    installed_filter: Option<Option<String>>,
}

struct PrefetchedWindow {
    stamp: String,
    response: Receiver<(String, crate::history::Page)>,
    fence: codenomad_client::backend::WindowFence,
}

struct FastTailWindow {
    response: Receiver<codenomad_client::backend::PrefetchedTailPage>,
    fence: codenomad_client::backend::WindowFence,
    revert_boundary: Option<String>,
    /// The demand and connection it was asked for.
    asked_at: (u64, u64),
}

impl Reader {
    #[cfg(test)]
    pub(crate) fn fixture_open() -> (Self, ReadingLane) {
        Self::open()
    }

    #[cfg(test)]
    pub(crate) fn bookmark(&self) -> &Bookmark {
        &self.bookmark
    }

    #[cfg(test)]
    pub(crate) fn open() -> (Self, ReadingLane) {
        Self::open_inner()
    }

    #[cfg(not(test))]
    pub(super) fn open() -> (Self, ReadingLane) {
        Self::open_inner()
    }

    fn open_inner() -> (Self, ReadingLane) {
        let (request, demand) = demand::open();
        let (out, events) = bounded(8);
        let connection = Arc::new(AtomicU64::new(0));
        let revoked = Arc::new(AtomicBool::new(false));
        (
            Self {
                request,
                events,
                connection: connection.clone(),
                #[cfg(target_arch = "wasm32")]
                revoked: revoked.clone(),
                generation: 0,
                prefetched: None,
                fast_tail: None,
                provisional: None,
                provisional_window: None,
                provisional_empty: false,
                cached_preview: false,
                unhydrated_preview: false,
                fast_tail_preview: false,
                asked_last_messages: false,
                read_again: false,
                retried_last_messages: false,
                live_rows: Default::default(),
                tail_fallback: None,
                pending_placement: false,
                cold_initial: false,
                first_draw: None,
                copy_dropped: None,
                snapshot_scope: None,
                cached_context_avail: None,
                selection_suspended: false,
                bookmark: Bookmark::Latest,
                bookmark_width: 0.0,
                width_grew_while_deferred: false,
                resume_manual_seq: None,
                reconciled_manual_scroll: false,
                last_taken: None,
                deferred_sync: None,
                sync_undo: None,
                awaiting_manual_probe: ManualProbeWait::Idle,
                installed: false,
                hidden: false,
                resume_pending: false,
                filter_target: None,
                resume_oldest: false,
                resume_latest: false,
                awaiting_anchor: false,
                offline_send: false,
                reconnect_sync_pending: false,
                pending_scroll: false,
                opening_place: false,
                gap: false,
                parked: false,
                unreadable: false,
                activity: None,
                settling: false,
                settled_inbox: Vec::new(),
                settled_confirmations: Vec::new(),
                requested_filter: None,
                installed_filter: None,
            },
            ReadingLane {
                demand,
                events: out,
                connection,
                on_session_deleted: None,
                revoked,
            },
        )
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn revoke(&self) {
        self.revoked
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The history changed under the reader: its saved copy goes, its scope stays.
    pub(crate) fn drop_copy(&mut self) {
        self.copy_dropped = Some(self.generation);
    }

    /// Rows of a read asked since are on screen: they may be saved, under the identity the
    /// history has now.
    pub(crate) fn record_again(&mut self) {
        if self.copy_dropped.is_none_or(|at| self.generation <= at) {
            return;
        }
        self.copy_dropped = None;
        if let Some((scope, fence)) = self.snapshot_scope.as_deref_mut() {
            if let Some(stamp) = fence.history_stamp() {
                scope.placement = stamp;
            }
            if fence.placement_current() {
                *fence = fence.renewed();
            }
        }
    }

    pub(crate) fn set_requested_filter(&mut self, filter: Option<String>) {
        self.requested_filter = filter;
    }

    pub(crate) fn note_filter_installed(&mut self) {
        self.installed_filter = Some(self.requested_filter.clone());
    }

    pub(crate) fn installed_filter(&self) -> Option<Option<String>> {
        self.installed_filter.clone()
    }

    pub(crate) fn clear_prefetched(&mut self) {
        self.prefetched = None;
        self.fast_tail = None;
    }

    pub(crate) fn is_resuming(&self) -> bool {
        !self.hidden && self.resume_pending
    }

    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn has_gap(&self) -> bool {
        self.gap
    }

    pub(crate) fn blocks_send(&self) -> bool {
        self.blocks_send_while(false)
    }

    pub(crate) fn blocks_send_while(&self, stream_offline: bool) -> bool {
        // Nothing is waited for when no window will ever come.
        self.hidden
            || !self.unreadable
                && (self.cold_initial
                    || self.pending_placement
                    || (!self.installed && self.provisional.is_some())
                    || self.gap
                    || self.parked
                    || self.settling
                    || (self.resume_pending
                        && (!self.installed || !(stream_offline && self.offline_send))))
    }

    /// Whether the rows on screen cannot be forked after or edited from. Both name one message, so
    /// a window short of the end, or a read of the end that failed or is not settled, holds back a
    /// send but not them. A window being read again may be out of date.
    pub(crate) fn blocks_message_actions(&self) -> bool {
        self.hidden || self.cold_initial || self.resume_pending || (self.parked && !self.installed)
    }

    pub(crate) fn unreadable(&self) -> bool {
        self.unreadable
    }

    pub(crate) fn is_installed(&self) -> bool {
        self.installed
    }

    pub(crate) fn has_visible_window(&self) -> bool {
        self.installed && !self.hidden && !self.resume_pending
    }

    pub(crate) fn reconnect_sync_pending(&self) -> bool {
        self.reconnect_sync_pending
    }

    pub(crate) fn needs_latest(&self) -> bool {
        self.gap || self.resume_pending
    }

    pub(crate) fn independent_status(&self) -> bool {
        self.hidden || self.gap || self.resume_pending || self.parked
    }

    pub(crate) fn can_retry(&self) -> bool {
        !self.hidden && self.parked
    }

    pub(crate) fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub(crate) fn defers_scroll(&self) -> bool {
        self.resume_pending || self.pending_scroll || self.hidden
    }

    pub(crate) fn has_pending_scroll(&self) -> bool {
        self.pending_scroll
    }

    pub(crate) fn awaits_history_width(&self) -> bool {
        self.pending_scroll && self.bookmark_width > 0.0
    }
}

mod lifecycle;
mod pages;
mod preview;
mod reconcile;
mod sync;

pub(crate) use lifecycle::{
    follow_sent, invalidate, latest, latest_local, reconnecting, refresh_for_filter_change,
    release_position, resume, retry, suspend,
};
pub(super) use lifecycle::{refresh_after_message_action, refresh_window, suspend_unbound};
pub(crate) use pages::install_page;
pub(crate) use pages::{
    admit_page, announce_paging, cancel_page, fail_pending_page, install_anchor, older, oldest,
    request_page, retarget_pending_resume,
};
pub(crate) use preview::placement_pending;
#[cfg(test)]
pub(crate) use reconcile::reconcile_bookmark;
pub(crate) use reconcile::{
    Reconcile, preserve_anchor_in_place, preserve_anchor_on_displacement,
    preserve_anchor_on_inbox_change, reconcile_bookmark_for_sync, reconcile_queued_bookmark,
    renderer_ready, settle_bookmark, take_manual_probe_wait,
};
pub(crate) use sync::{expire_sync_undo, settle_discarded_inbox, undo_sync_for_manual_scroll};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod reconnect_receipt_tests;

#[cfg(test)]
mod reconnect_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod resume_tests;
