//! Suspend, resume, reconnect, latest, retry and activity transitions.

use super::{ManualProbeWait, Reader, cancel_backfill, cancel_page, pages, settle_discarded_inbox};
use crate::{
    State,
    chat::reading::{Bookmark, Reading},
};
use codenomad_client::recovery::demand::Target;
use rune::Tx;

impl Reader {
    pub(in crate::chat) fn resume_from(
        &mut self,
        previous: &Self,
        reading: &Reading,
        current_width: f32,
        history_bounds: [f32; 4],
    ) {
        let (bookmark, manual_seq) = if previous.defers_scroll() {
            self.bookmark_width = previous.bookmark_width;
            self.width_grew_while_deferred = previous.width_grew_while_deferred
                || (previous.bookmark_width > 0.0
                    && current_width.is_finite()
                    && current_width > previous.bookmark_width + 0.5);
            (previous.bookmark.clone(), previous.resume_manual_seq)
        } else {
            self.bookmark_width = current_width;
            self.width_grew_while_deferred = false;
            (
                previous.bookmark_at(reading, history_bounds),
                Some(reading.manual_scroll_seq()),
            )
        };
        if previous.resuming_oldest() {
            self.resume_at(bookmark, Target::Oldest);
        } else {
            self.resume(bookmark);
        }
        self.resume_manual_seq = manual_seq;
    }

    pub(in crate::chat) fn resume(&mut self, current: Bookmark) {
        let target = Self::target(&current);
        self.resume_at(current, target);
    }

    fn target(current: &Bookmark) -> Target {
        match current {
            Bookmark::Latest => Target::Latest,
            Bookmark::Message { id, .. } => Target::Around(id.clone()),
        }
    }

    pub(super) fn resume_at(&mut self, current: Bookmark, target: Target) {
        self.hidden = false;
        self.parked = false;
        self.resume_pending = true;
        self.filter_target = None;
        self.resume_oldest = matches!(target, Target::Oldest);
        self.resume_latest = matches!(target, Target::JumpLatest);
        self.awaiting_anchor = matches!(target, Target::AwaitAnchor);
        self.pending_scroll = false;
        self.last_taken = None;
        self.discard_deferred_sync();
        self.sync_undo = None;
        self.awaiting_manual_probe = ManualProbeWait::Idle;
        self.resume_manual_seq = None;
        self.reconciled_manual_scroll = false;
        // A new demand: the live reader holds none of the rows on screen.
        self.live_rows.clear();
        self.bookmark = current;
        self.drain();
        self.generation = self.request.publish_over(Some(target), self.gap);
    }

    pub(crate) fn resuming_latest(&self) -> bool {
        self.resume_pending && self.resume_latest
    }

    pub(in crate::chat) fn resuming_oldest(&self) -> bool {
        self.resume_pending && self.resume_oldest
    }

    pub(super) fn resume_oldest(&mut self, reading: &Reading) {
        let manual_seq = reading.manual_scroll_seq();
        self.resume_at(Bookmark::Latest, Target::Oldest);
        self.resume_manual_seq = Some(manual_seq);
    }

    pub(super) fn jump_latest(&mut self, reading: &Reading) {
        let manual_seq = reading.manual_scroll_seq();
        self.resume_at(Bookmark::Latest, Target::JumpLatest);
        self.resume_manual_seq = Some(manual_seq);
    }

    pub(in crate::chat) fn start_configured_history(&mut self) {
        self.resume_at(Bookmark::Latest, Target::JumpLatest);
    }

    pub(in crate::chat) fn restart_resume(&mut self) {
        let manual_seq = self.resume_manual_seq;
        if self.resuming_oldest() {
            self.resume_at(self.bookmark.clone(), Target::Oldest);
        } else if self.resuming_latest() {
            self.resume_at(self.bookmark.clone(), Target::JumpLatest);
        } else {
            self.resume(self.bookmark.clone());
        }
        self.resume_manual_seq = manual_seq;
    }

    pub(crate) fn release_pending_anchor(&mut self) {
        if self.resume_pending && self.awaiting_anchor {
            self.restart_resume();
        }
    }

    pub(in crate::chat) fn resume_watching(&mut self, current: Bookmark, reading: &Reading) {
        let manual_seq = reading.manual_scroll_seq();
        self.resume(current);
        self.resume_manual_seq = Some(manual_seq);
    }

    /// Reads the history around the saved place of a conversation being opened; rows already
    /// `shown` there hold it meanwhile.
    pub(crate) fn resume_place(&mut self, place: Bookmark, reading: &Reading, shown: bool) {
        self.resume_watching(place, reading);
        self.pending_scroll = shown;
        self.opening_place = !shown;
    }

    pub(crate) fn reuse_search_resume(
        &mut self,
        message: &str,
        reading: &Reading,
        filter_header: Option<String>,
    ) -> bool {
        if !self.is_resuming()
            || self.parked
            || self.awaiting_anchor
            || self.resuming_oldest()
            || self.resuming_latest()
            || (self.filter_target.is_none()
                && !matches!(&self.bookmark, Bookmark::Message { id, .. } if id == message))
            || self.requested_filter != filter_header
        {
            return false;
        }
        // A filtered window may cover the new hit. Decide from its rows at admission.
        self.bookmark = Bookmark::Message {
            id: message.into(),
            offset: 0.0,
        };
        self.resume_manual_seq = Some(reading.manual_scroll_seq());
        true
    }

    pub(crate) fn keep_search_position(&mut self, reading: &Reading, top: f32) {
        if self.is_resuming()
            && !self.user_scrolled_while_resuming(reading)
            && let Bookmark::Message { id, offset } = &mut self.bookmark
            && let Some(y) = reading.live_row_offset(id, top)
        {
            *offset = y;
        }
    }

    pub(super) fn user_scrolled_while_resuming(&self, reading: &Reading) -> bool {
        self.resume_manual_seq
            .is_some_and(|seq| reading.manual_scroll_seq() != seq)
    }

    pub(crate) fn install(&mut self, gap: bool) {
        self.cached_context_avail = None;
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.provisional = None;
        self.provisional_window = None;
        self.provisional_empty = false;
        self.cached_preview = false;
        self.unhydrated_preview = false;
        self.tail_fallback = None;
        self.live_rows = Default::default();
        self.installed = true;
        self.opening_place = false;
        self.read_again = false;
        self.unreadable = false;
        self.pending_placement = false;
        self.cold_initial = false;
        self.gap = gap;
        self.parked = false;
        self.pending_scroll |= self.resume_pending;
        self.resume_pending = false;
        self.filter_target = None;
        self.offline_send = false;
        self.reconnect_sync_pending = false;
    }

    pub(crate) fn stream_reconnected(&mut self) {
        self.offline_send = false;
    }

    pub(super) fn clear_scroll_restore_state(&mut self) {
        self.bookmark_width = 0.0;
        self.width_grew_while_deferred = false;
        self.resume_manual_seq = None;
        self.reconciled_manual_scroll = false;
        self.awaiting_manual_probe = ManualProbeWait::Idle;
    }

    pub(crate) fn anchor_in_place(&mut self, bookmark: Bookmark) {
        self.bookmark = bookmark;
        self.clear_scroll_restore_state();
        self.pending_scroll = true;
    }

    /// `unreadable`: the cause is lasting, so no window is coming and nothing waits for one.
    pub(crate) fn failed(&mut self, unreadable: bool) {
        self.parked = true;
        self.settling = false;
        self.offline_send = false;
        self.unreadable = unreadable;
        // An older page still on screen stays owed its read, as the client holds live rows for it.
        if unreadable && !self.gap {
            // A resume left pending would reload, and hold the view, on the next message.
            self.resume_pending = false;
            self.filter_target = None;
            self.pending_placement = false;
            self.cold_initial = false;
            self.reconnect_sync_pending = false;
        }
        if self.provisional_empty {
            self.revoke_prefetch();
        }
    }

    pub(crate) fn observed_running(&mut self, running: bool, version: u64, was_streaming: bool) {
        self.settling = !running
            && !self.independent_status()
            && (was_streaming || self.settling || self.running() == Some(true));
        self.activity = Some((running, version));
    }

    pub(crate) fn running(&self) -> Option<bool> {
        self.activity.map(|(running, _)| running)
    }

    pub(crate) fn is_settling(&self) -> bool {
        self.settling
    }

    pub(crate) fn activity_after(&self, version: u64) -> bool {
        self.activity
            .is_some_and(|(_, observed)| observed > version)
    }

    pub(crate) fn sync_activity(&mut self, stale: bool, page_running: bool) {
        self.settling = stale
            && !self.independent_status()
            && self.running() == Some(false)
            && (self.settling || page_running);
    }

    fn reconnecting(
        &mut self,
        reading: &Reading,
        paging: bool,
        history_bounds: [f32; 4],
        stream_lost: bool,
    ) {
        self.activity = None;
        // Another OpenCode or CodeNomad may answer: a passing failure waits again.
        self.unreadable = false;
        // A settled historical window keeps its page and does not request a live sync.
        self.reconnect_sync_pending = !self.gap || self.resume_pending;
        self.settling = false;
        self.last_taken = None;
        self.discard_deferred_sync();
        self.sync_undo = None;
        if !self.hidden && (self.resume_pending || paging) {
            if self.resume_pending {
                self.restart_resume();
            } else {
                self.resume_watching(self.bookmark_at(reading, history_bounds), reading);
            }
        }
        if stream_lost {
            self.offline_send = true;
        }
    }
}

pub(crate) fn reconnecting(s: &mut State, stream_lost: bool) {
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let preserve_historical_page =
        s.history_detached && s.transcript_display.timeline.paging.is_some();
    if let Some(reader) = &mut s.reader {
        reader.reconnecting(
            s.transcript_display.reading_mut(),
            s.paging && !preserve_historical_page,
            history_bounds,
            stream_lost,
        );
    }

    pages::fail_pending_page(s);
    cancel_backfill(s, false);
    s.paging = false;
}

pub(crate) fn invalidate(s: &mut State) {
    s.transcript_display
        .reading_mut()
        .reset_to_latest(s.revision);
    if let Some(reader) = &mut s.reader {
        reader.offline_send = false;
        reader.bookmark = Bookmark::Latest;
        if !reader.hidden {
            reader.resume(Bookmark::Latest);
        }
    }
}

pub(in crate::chat) fn refresh_after_message_action(s: &mut State) {
    cancel_page(s);
    s.history_error = false;
    if let Some(reader) = &mut s.reader {
        reader.resume(Bookmark::Latest);
        s.paging = false;
    } else if let Some(command) = &s.commands {
        let _ = command.try_send(crate::transport::Command::Latest);
    }
}

pub(crate) fn refresh_for_filter_change(s: &mut State) {
    let filter = crate::settings::window_filter_header(s);
    if let Some(reader) = &mut s.reader {
        reader.set_requested_filter(filter);
        reader.clear_prefetched();
    }
    if s.screen.is_launcher()
        || s.transcript_display.messages.backend().is_none()
        || !matches!(
            s.phase,
            crate::Phase::Loading
                | crate::Phase::Reconnecting
                | crate::Phase::Ready
                | crate::Phase::Streaming
        )
    {
        return;
    }
    refresh_window_for(s, true);
}

pub(in crate::chat) fn refresh_window(s: &mut State) {
    refresh_window_for(s, false);
}

fn refresh_window_for(s: &mut State, filter_changed: bool) {
    let Some(reader) = s.reader.as_mut().filter(|reader| !reader.hidden) else {
        return;
    };
    if reader.has_visible_window() {
        let display = &mut s.transcript_display;
        let bounds = s.tool_diff_preferences.history_bounds.get();
        let target = if filter_changed
            && let Some(hit) = &display.search_highlight
            && display.timeline.resume_centering(hit.id)
        {
            Bookmark::Message {
                id: hit.message.clone(),
                offset: 0.0,
            }
        } else {
            reader.bookmark_at(display.reading(), bounds)
        };
        reader.resume_watching(target, display.reading());
    } else {
        reader.restart_resume();
    }
    if filter_changed && reader.installed && !reader.resuming_oldest() && !reader.resuming_latest()
    {
        reader.filter_target = Some(Reader::target(&reader.bookmark));
    }
    // A cut request stays on offer: the read drops it if nothing is left on that side.
    // A new filter reads another view, which that request was not for.
    if filter_changed || s.transcript_display.timeline.page_retry.is_none() {
        cancel_page(s);
        s.paging = false;
        s.history_error = false;
    }
}

pub(crate) fn suspend(s: &mut State) {
    suspend_inner(s, false);
}

pub(in crate::chat) fn suspend_unbound(s: &mut State) {
    suspend_inner(s, true);
}

fn suspend_inner(s: &mut State, unbind_pictures: bool) {
    let width = s.tool_diff_preferences.history_width();
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    cancel_page(s);
    cancel_backfill(s, false);
    s.history_error = false;
    crate::timeline::suspend(s);
    crate::settings::transcript_filters::close(s);
    if let Some(reader) = &mut s.reader {
        reader.discard_deferred_sync();
        if reader.has_confirmed_fallback() {
            (s.messages, s.can_older) = reader.drop_preview();
            s.transcript_display.note_session_candidates_changed();
            crate::timeline::structure_changed(s);
        }
    }
    if let Some(reader) = &mut s.reader {
        let reading = s.transcript_display.reading();
        if !reader.defers_scroll()
            || (!reader.hidden && reader.user_scrolled_while_resuming(reading))
        {
            reader.bookmark = reader.bookmark_at(reading, history_bounds);
            reader.bookmark_width = width;
            reader.width_grew_while_deferred = false;
            reader.resume_manual_seq = None;
            reader.awaiting_manual_probe = ManualProbeWait::Idle;
        } else if reader.bookmark_width > 0.0
            && width.is_finite()
            && width > reader.bookmark_width + 0.5
        {
            reader.width_grew_while_deferred = true;
        }
        reading.note_suspend_remount();
        reader.stop_content();
        if reader.running() == Some(false) && s.phase == crate::Phase::Streaming {
            s.phase = crate::Phase::Ready;
        }
        s.paging = false;
    }
    s.transcript_display.reading_mut().clear_sync_undo_gesture();
    let _ = settle_discarded_inbox(s);
    if unbind_pictures {
        s.transcript_display.suspend_rendered_unbound();
    } else {
        s.transcript_display.suspend_rendered();
    }
}

pub(crate) fn resume(s: &mut State, tx: &mut Tx) {
    if s.reader
        .as_ref()
        .is_some_and(|reader| reader.hidden && (!reader.installed || s.messages.is_empty()))
    {
        s.status_services.hide_goal();
        if s.goal_read_drain.defer_resume() {
            return;
        }
    }
    let reading_visible = !s.screen.is_launcher()
        && !crate::git::has_preview(s)
        && !crate::files::has_preview(s)
        && !crate::chat::mission_has_reader(s);
    if let Some(reader) = &mut s.reader {
        if reader.hidden {
            reader.resume_watching(reader.bookmark.clone(), s.transcript_display.reading());
            if reading_visible {
                let target = match &reader.bookmark {
                    Bookmark::Message { id, offset }
                        if s.messages.iter().any(|row| row.id == *id)
                            || (!s.history_detached
                                && s.transcript_display
                                    .queue
                                    .items()
                                    .iter()
                                    .any(|item| item.id == *id)) =>
                    {
                        Bookmark::Message {
                            id: id.clone(),
                            offset: *offset,
                        }
                    }
                    _ => Bookmark::Latest,
                };
                s.transcript_display.reading().note_programmatic_scroll();
                Reading::restore(&target, tx);
            }
        }
    } else if reading_visible {
        Reading::restore(&Bookmark::Latest, tx);
    }
}

pub(crate) fn latest_local(s: &mut State, tx: &mut Tx) {
    crate::chat::reading::release_long_reply(s);
    crate::timeline::cancel_jump(s);
    s.transcript_display
        .reading_mut()
        .reset_to_latest(s.revision);
    Reading::restore(&Bookmark::Latest, tx);
}

pub(crate) fn latest(s: &mut State, tx: &mut Tx) {
    release_position(s);
    // An unreadable history has nothing to reload, only an older page to leave.
    if let Some(reader) = &mut s.reader
        && (reader.needs_latest() || s.history_error)
        && (!reader.unreadable || s.history_detached)
    {
        reader.jump_latest(s.transcript_display.reading());
        s.history_error = false;
        s.paging = false;
        tx.instant();
    } else {
        settle_at_tail(s, tx);
    }
}

/// Returns to the end after a local send. Sending needs the live end in memory, so this never
/// reloads history: a reload could drop the message that was just added. An offline send can
/// find a resume already waiting for the connection; that one is pointed at the end instead.
pub(crate) fn follow_sent(s: &mut State, tx: &mut Tx) {
    if s.transcript_display.timeline.page_retry.is_some() {
        s.history_error = false;
    }
    release_position(s);
    settle_at_tail(s, tx);
    if let Some(reader) = &mut s.reader
        && reader.resume_pending
    {
        reader.resume_watching(Bookmark::Latest, s.transcript_display.reading());
    }
}

pub(crate) fn release_position(s: &mut State) {
    crate::chat::reading::release_long_reply(s);
    cancel_page(s);
    crate::timeline::cancel_jump(s);
    s.transcript_display
        .reading_mut()
        .reset_to_latest(s.revision);
}

fn settle_at_tail(s: &mut State, tx: &mut Tx) {
    let covered = crate::preview::has_active_preview(s)
        || crate::files::has_preview(s)
        || crate::git::has_preview(s)
        || crate::chat::mission_has_reader(s);
    if covered && let Some(reader) = &mut s.reader {
        reader.bookmark = Bookmark::Latest;
        reader.pending_scroll = true;
        reader.bookmark_width = 0.0;
        reader.width_grew_while_deferred = false;
        reader.resume_manual_seq = None;
        reader.discard_deferred_sync();
        reader.sync_undo = None;
        reader.awaiting_manual_probe = ManualProbeWait::Idle;
    } else {
        if let Some(reader) = &mut s.reader {
            reader.bookmark = Bookmark::Latest;
            reader.pending_scroll = false;
            reader.bookmark_width = 0.0;
            reader.width_grew_while_deferred = false;
            reader.resume_manual_seq = None;
            reader.discard_deferred_sync();
            reader.sync_undo = None;
            reader.awaiting_manual_probe = ManualProbeWait::Idle;
        }
        Reading::restore(&Bookmark::Latest, tx);
    }
}

pub(crate) fn retry(s: &mut State, tx: &mut Tx) {
    let width = s.tool_diff_preferences.history_width();
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    if let Some(reader) = &mut s.reader
        && reader.can_retry()
    {
        reader.asked_last_messages = false;
        if reader.resume_pending {
            if reader.bookmark_width > 0.0
                && width.is_finite()
                && width > reader.bookmark_width + 0.5
            {
                reader.width_grew_while_deferred = true;
            }
            // Kept rows may have been scrolled further: retry from where the reader is.
            let shown = |place: &Bookmark| matches!(place, Bookmark::Message { id, .. } if s.messages.iter().any(|row| &row.id == id));
            if !reader.resume_oldest
                && !reader.resume_latest
                && !reader.awaiting_anchor
                && shown(&reader.bookmark)
                && let Some(live) = s
                    .transcript_display
                    .reading()
                    .live_bookmark_fresh(history_bounds, reader.gap)
                && shown(&live)
            {
                reader.bookmark = live;
                reader.bookmark_width = width;
                reader.width_grew_while_deferred = false;
            }
            reader.restart_resume();
        } else {
            reader.bookmark = s
                .transcript_display
                .reading()
                .live_bookmark(history_bounds, reader.gap);
            reader.bookmark_width = width;
            reader.width_grew_while_deferred = false;
            reader.resume_watching(reader.bookmark.clone(), s.transcript_display.reading());
        }
        cancel_page(s);
        s.history_error = false;
        s.paging = false;
        tx.instant();
    }
}
