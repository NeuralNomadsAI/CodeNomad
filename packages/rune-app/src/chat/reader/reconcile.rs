//! Bookmark reconciliation, anchor preservation and scroll restoration.

use super::{ManualProbeWait, Reader, demand::Target};
use crate::{
    State,
    chat::reading::{Bookmark, Reading},
};
use rune::Tx;

pub(crate) enum Reconcile {
    Refetch,
    Keep,
    FallbackBookmark(Bookmark),
}

impl Reader {
    pub(in crate::chat) fn take_manual_probe_wait(
        &mut self,
        clock: f64,
        scroll_seq: u64,
        manual_seq: u64,
        pending_manual_commit: bool,
    ) -> bool {
        match self.awaiting_manual_probe {
            ManualProbeWait::Armed => {
                self.awaiting_manual_probe = ManualProbeWait::Waiting {
                    clock,
                    scroll_seq,
                    manual_seq,
                };
                true
            }
            ManualProbeWait::Idle if pending_manual_commit => {
                self.awaiting_manual_probe = ManualProbeWait::Waiting {
                    clock,
                    scroll_seq,
                    manual_seq,
                };
                true
            }
            ManualProbeWait::Settled(settled_manual)
                if pending_manual_commit && manual_seq != settled_manual =>
            {
                self.awaiting_manual_probe = ManualProbeWait::Waiting {
                    clock,
                    scroll_seq,
                    manual_seq,
                };
                true
            }
            ManualProbeWait::Waiting {
                clock: armed_clock,
                scroll_seq: armed_seq,
                ..
            } if scroll_seq == armed_seq && clock == armed_clock => {
                self.awaiting_manual_probe = ManualProbeWait::Waiting {
                    clock,
                    scroll_seq,
                    manual_seq,
                };
                true
            }
            ManualProbeWait::Waiting {
                manual_seq: armed_manual,
                ..
            } => {
                if pending_manual_commit && manual_seq != armed_manual {
                    self.awaiting_manual_probe = ManualProbeWait::Waiting {
                        clock,
                        scroll_seq,
                        manual_seq,
                    };
                    true
                } else {
                    self.awaiting_manual_probe = if pending_manual_commit {
                        ManualProbeWait::Settled(armed_manual)
                    } else {
                        ManualProbeWait::Idle
                    };
                    false
                }
            }
            ManualProbeWait::Settled(_) if !pending_manual_commit => {
                self.awaiting_manual_probe = ManualProbeWait::Idle;
                false
            }
            ManualProbeWait::Idle | ManualProbeWait::Settled(_) => false,
        }
    }

    pub(crate) fn awaiting_manual_probe(&self) -> bool {
        matches!(
            self.awaiting_manual_probe,
            ManualProbeWait::Armed | ManualProbeWait::Waiting { .. }
        )
    }

    pub(crate) fn bookmark_at(&self, reading: &Reading, history_bounds: [f32; 4]) -> Bookmark {
        if self.defers_scroll() && (self.hidden || !self.user_scrolled_while_resuming(reading)) {
            self.bookmark.clone()
        } else {
            reading.live_bookmark(history_bounds, self.gap)
        }
    }

    pub(crate) fn note_width_growth(&mut self) {
        self.width_grew_while_deferred = true;
    }

    pub(in crate::chat) fn renderer_ready(
        &mut self,
        reading: &mut Reading,
        (messages, live_in_queue): (&[crate::history::Row], bool),
        revision: &mut u64,
        current_width: f32,
        history_bounds: [f32; 4],
        tx: &mut Tx,
    ) -> bool {
        if std::mem::take(&mut self.pending_scroll) {
            self.awaiting_manual_probe = ManualProbeWait::Idle;
            if reading.awaiting_wheel_replay() {
                self.reconciled_manual_scroll = false;
                self.bookmark_width = 0.0;
                self.width_grew_while_deferred = false;
                self.resume_manual_seq = None;
                return false;
            }
            let trimmed_laid_out = self
                .sync_undo
                .as_ref()
                .is_some_and(|undo| undo.saved_seq != reading.scroll_seq());
            let had_manual_scroll = std::mem::take(&mut self.reconciled_manual_scroll);
            if self.user_scrolled_while_resuming(reading) {
                if let Some(live) = reading.live_bookmark_fresh(history_bounds, self.gap) {
                    let live_valid = match &live {
                        Bookmark::Latest => !self.gap,
                        Bookmark::Message { id, .. } => {
                            messages.iter().any(|row| &row.id == id) || live_in_queue
                        }
                    };
                    if live_valid {
                        self.bookmark = live;
                        self.bookmark_width = 0.0;
                        self.width_grew_while_deferred = false;
                        self.resume_manual_seq = None;
                        *revision += 1;
                        reading.apply_restored(&self.bookmark, *revision, false);
                        reading.arm_frame_restore_for(&self.bookmark, true, trimmed_laid_out);
                        reading.note_programmatic_scroll();
                        Reading::restore(&self.bookmark, tx);
                        return true;
                    }
                }
            }
            let width_grew = std::mem::take(&mut self.width_grew_while_deferred)
                || (self.bookmark_width > 0.0
                    && current_width.is_finite()
                    && current_width > self.bookmark_width + 0.5);
            self.bookmark_width = 0.0;
            self.resume_manual_seq = self.resume_pending.then(|| reading.manual_scroll_seq());
            *revision += 1;
            reading.apply_restored(&self.bookmark, *revision, width_grew);
            let rescued = reading.rescue_target_if_evicted(messages, history_bounds);
            let restore = rescued.clone().unwrap_or_else(|| self.bookmark.clone());
            if rescued.is_none() {
                reading.arm_frame_restore_for(&restore, had_manual_scroll, trimmed_laid_out);
            }
            reading.note_programmatic_scroll();
            Reading::restore(&restore, tx);
            return true;
        }
        false
    }
}

pub(crate) fn renderer_ready(s: &mut State, tx: &mut Tx) -> bool {
    let current_width = s.tool_diff_preferences.history_width();
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let Some(reader) = &mut s.reader else {
        return false;
    };
    let live_in_queue = reader.pending_scroll
        && reader.user_scrolled_while_resuming(s.transcript_display.reading())
        && !reader.gap
        && s.transcript_display
            .reading()
            .live_bookmark_fresh(history_bounds, reader.gap)
            .is_some_and(|live| match live {
                Bookmark::Message { id, .. } => s
                    .transcript_display
                    .queue
                    .items()
                    .iter()
                    .any(|item| item.id == id),
                Bookmark::Latest => false,
            });
    reader.renderer_ready(
        s.transcript_display.reading_mut(),
        (&s.messages, live_in_queue),
        &mut s.revision,
        current_width,
        history_bounds,
        tx,
    )
}

pub(crate) fn settle_bookmark(s: &mut State, attempted: &str, confirmed: Option<&str>) {
    s.transcript_display
        .reading_mut()
        .settle(attempted, confirmed);
    let Some(reader) = &mut s.reader else { return };
    let Bookmark::Message { id, offset } = &reader.bookmark else {
        return;
    };
    if id != attempted {
        return;
    }
    let bookmark = confirmed.map_or(Bookmark::Latest, |id| Bookmark::Message {
        id: id.into(),
        offset: *offset,
    });
    if reader.resume_pending && !reader.hidden {
        let manual_seq = reader.resume_manual_seq;
        reader.resume(bookmark);
        reader.resume_manual_seq = manual_seq;
    } else {
        reader.bookmark = bookmark;
    }
}

pub(crate) fn take_manual_probe_wait(s: &mut State, tx: &Tx) -> bool {
    let reading = s.transcript_display.reading();
    let scroll_seq = reading.scroll_seq();
    let manual_seq = reading.manual_scroll_seq();
    let pending_commit = reading.pending_scroll_commit();
    let clock = tx.clock();
    s.reader.as_mut().is_some_and(|reader| {
        let pending_manual =
            reader.pending_scroll && pending_commit && reader.user_scrolled_while_resuming(reading);
        reader.take_manual_probe_wait(clock, scroll_seq, manual_seq, pending_manual)
    })
}

#[cfg(test)]
pub(crate) fn reconcile_bookmark(s: &mut State, page: &crate::history::Page) -> bool {
    matches!(reconcile_bookmark_for_sync(s, page), Reconcile::Refetch)
}

pub(crate) fn reconcile_bookmark_for_sync(s: &mut State, page: &crate::history::Page) -> Reconcile {
    let rows = &page.rows;
    if s.reader.as_ref().is_some_and(Reader::resuming_oldest) {
        let bookmark = crate::chat::anchors::visible_slice(s, rows)
            .iter()
            .find(|row| crate::chat::transcript::paints_message(s, row))
            .map(|row| Bookmark::Message {
                id: row.id.clone(),
                offset: 0.0,
            });
        if let Some(reader) = &mut s.reader {
            reader.bookmark = bookmark.unwrap_or(Bookmark::Latest);
        }
    }
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let cached_gap = s.history_detached || s.reader.as_ref().is_some_and(|reader| reader.gap);
    let reading = s.transcript_display.reading();
    let user_scrolled = s.reader.as_ref().is_some_and(|reader| {
        reader.resume_pending && reader.user_scrolled_while_resuming(reading)
    });
    if user_scrolled {
        if let Some(reader) = &mut s.reader {
            reader.reconciled_manual_scroll = true;
        }
        let reading = s.transcript_display.reading();
        if let Some(live) = reading.live_bookmark_fresh(history_bounds, cached_gap) {
            let live_valid = match &live {
                Bookmark::Latest => page.newer.is_none(),
                Bookmark::Message { id, .. } => {
                    rows.iter().any(|row| &row.id == id)
                        || (page.newer.is_none()
                            && s.transcript_display
                                .queue
                                .items()
                                .iter()
                                .any(|item| &item.id == id))
                }
            };
            if live_valid {
                if let Some(reader) = &mut s.reader {
                    reader.bookmark = live;
                    reader.bookmark_width = 0.0;
                    reader.width_grew_while_deferred = false;
                    reader.resume_manual_seq = Some(reading.manual_scroll_seq());
                    reader.awaiting_manual_probe = ManualProbeWait::Idle;
                }
                return Reconcile::Keep;
            }
            let outside_window = match &live {
                Bookmark::Latest => page.newer.is_some(),
                Bookmark::Message { id, .. } => {
                    let live_pos = s.messages.iter().position(|row| &row.id == id);
                    let first_pos = rows
                        .first()
                        .and_then(|first| s.messages.iter().position(|row| row.id == first.id));
                    let last_pos = rows
                        .last()
                        .and_then(|last| s.messages.iter().position(|row| row.id == last.id));
                    match (live_pos, first_pos, last_pos) {
                        (Some(l), Some(f), _) if l < f => page.older.is_some(),
                        (Some(l), _, Some(e)) if l > e => page.newer.is_some(),
                        _ => page.older.is_some() || page.newer.is_some(),
                    }
                }
            };
            if outside_window {
                if let Some(reader) = &mut s.reader {
                    reader.bookmark_width = 0.0;
                    reader.width_grew_while_deferred = false;
                    reader.resume_watching(live, reading);
                }
                return Reconcile::Refetch;
            }
            if let Some(reader) = &mut s.reader {
                reader.resume_manual_seq = Some(reading.manual_scroll_seq());
                reader.awaiting_manual_probe = ManualProbeWait::Idle;
            }
        } else if let Some(reader) = &mut s.reader {
            reader.awaiting_manual_probe = ManualProbeWait::Armed;
        }
    }
    // Closing search leaves the measured bookmark in charge. The around read clears
    // filter_target, so a truncated reply can trigger at most one recovery.
    if !user_scrolled
        && let Some(reader) = &mut s.reader
        && reader.is_resuming()
        && let Some(target) = &reader.filter_target
        && let Bookmark::Message { id, .. } = &reader.bookmark
        && !matches!(target, Target::Around(anchor) if anchor == id)
        && s.transcript_display
            .search_highlight
            .as_ref()
            .is_none_or(|hit| {
                hit.message == *id && s.transcript_display.timeline.resuming_search(hit.id)
            })
        && reading.trims_passage(id, &s.messages, page, history_bounds)
    {
        reader.resume_watching(reader.bookmark.clone(), reading);
        return Reconcile::Refetch;
    }
    if let Some(reader) = &mut s.reader
        && reader.resume_pending
        && let Bookmark::Message { id, .. } = &reader.bookmark
        && !rows.iter().any(|row| &row.id == id)
    {
        if page.newer.is_none()
            && s.transcript_display
                .queue
                .items()
                .iter()
                .any(|item| &item.id == id)
        {
            return Reconcile::Keep;
        }
        let displaced = std::mem::replace(&mut reader.bookmark, Bookmark::Latest);
        if !reader.awaiting_manual_probe() {
            s.transcript_display
                .reading_mut()
                .reset_to_latest(s.revision);
            reader.resume_manual_seq = Some(s.transcript_display.reading().manual_scroll_seq());
        }
        return Reconcile::FallbackBookmark(displaced);
    }
    Reconcile::Keep
}

pub(crate) fn preserve_anchor_on_displacement(
    s: &mut State,
    previous: &[crate::history::Row],
    next: &[crate::history::Row],
) {
    if previous.is_empty()
        || s.transcript_display.timeline.has_pending_jump()
        || s.transcript_display.reading().has_pending_user_jump()
        || s.reader
            .as_ref()
            .is_none_or(|reader| reader.is_resuming() || reader.has_pending_scroll())
    {
        return;
    }
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let cached_gap = s.history_detached || s.reader.as_ref().is_some_and(|reader| reader.gap);
    let Bookmark::Message { id, offset } = s
        .transcript_display
        .reading()
        .live_bookmark(history_bounds, cached_gap)
    else {
        return;
    };
    let Some(next_pos) = next.iter().position(|row| row.id == id) else {
        return;
    };
    let prev_pos = previous.iter().position(|row| row.id == id);
    let prefix_changed = match prev_pos {
        Some(prev_pos) => {
            prev_pos != next_pos
                || previous[..prev_pos]
                    .iter()
                    .zip(&next[..next_pos])
                    .any(|(a, b)| a.id != b.id || (!std::sync::Arc::ptr_eq(a, b) && **a != **b))
        }
        None => true,
    };
    let displaced = prefix_changed || !codenomad_client::history::order_consistent(previous, next);
    if displaced && let Some(reader) = &mut s.reader {
        reader.anchor_in_place(Bookmark::Message { id, offset });
    }
}

pub(crate) fn preserve_anchor_on_inbox_change(
    s: &mut State,
    next: &[codenomad_client::inbox::QueuedPrompt],
) {
    if s.history_detached
        || s.transcript_display.timeline.has_pending_jump()
        || s.transcript_display.reading().has_pending_user_jump()
        || s.reader
            .as_ref()
            .is_none_or(|reader| reader.is_resuming() || reader.has_pending_scroll())
    {
        return;
    }
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let cached_gap = s.reader.as_ref().is_some_and(|reader| reader.gap);
    let Bookmark::Message { id, offset } = s
        .transcript_display
        .reading()
        .live_bookmark(history_bounds, cached_gap)
    else {
        return;
    };
    if next.iter().any(|item| item.id == id)
        && let Some(reader) = &mut s.reader
    {
        reader.anchor_in_place(Bookmark::Message { id, offset });
    }
}

pub(crate) fn preserve_anchor_in_place(s: &mut State) {
    if s.transcript_display.timeline.has_pending_jump()
        || s.transcript_display.reading().has_pending_user_jump()
        || s.reader
            .as_ref()
            .is_none_or(|reader| reader.is_resuming() || reader.has_pending_scroll())
    {
        return;
    }
    // While a restored place is being laid out, the screen is not where the reader is: the
    // same place is applied again.
    if s.transcript_display.reading().restore_settling() {
        if let Some(reader) = &mut s.reader {
            reader.anchor_in_place(reader.bookmark.clone());
        }
        return;
    }
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let cached_gap = s.history_detached || s.reader.as_ref().is_some_and(|reader| reader.gap);
    let Bookmark::Message { id, offset } = s
        .transcript_display
        .reading()
        .live_bookmark(history_bounds, cached_gap)
    else {
        return;
    };
    let present = s.messages.iter().any(|row| row.id == id)
        || (!s.history_detached
            && s.transcript_display
                .queue
                .items()
                .iter()
                .any(|item| item.id == id));
    if present && let Some(reader) = &mut s.reader {
        reader.anchor_in_place(Bookmark::Message { id, offset });
    }
}

pub(crate) fn reconcile_queued_bookmark(
    s: &mut State,
    items: &[codenomad_client::inbox::QueuedPrompt],
) {
    if let Some(reader) = &mut s.reader
        && !reader.resume_pending
        && reader.pending_scroll
        && let Bookmark::Message { id, .. } = &reader.bookmark
        && !s.messages.iter().any(|row| row.id == *id)
        && !items.iter().any(|item| item.id == *id)
    {
        reader.bookmark = Bookmark::Latest;
        if !reader.awaiting_manual_probe() {
            s.transcript_display
                .reading_mut()
                .reset_to_latest(s.revision);
            reader.resume_manual_seq = Some(s.transcript_display.reading().manual_scroll_seq());
        }
    }
}
