use super::{
    Bookmark, ObservedAnchor, ROTATION_VISIBLE_FLOOR, Reading, ResizeAnchor, ScrollObserved,
    rearm_replay_on_layout_change,
};
use crate::State;
use rune::{El, Tx};
use std::{cell::Cell, rc::Rc};

impl Reading {
    pub(crate) fn restore_position(
        &mut self,
        reader: Option<&crate::chat::reader::Reader>,
        history_bounds: [f32; 4],
        tx: &mut Tx,
    ) {
        tx.instant();
        self.frame_restore = None;
        self.note_programmatic_scroll();
        let bookmark = reader.map_or_else(
            || self.live_bookmark(history_bounds, false),
            |reader| reader.bookmark_at(self, history_bounds),
        );
        Self::restore(&bookmark, tx);
    }

    pub(crate) fn apply_restored(&mut self, bookmark: &Bookmark, revision: u64, width_grew: bool) {
        match bookmark {
            Bookmark::Latest => self.reset_to_latest(revision),
            Bookmark::Message { id, offset } => {
                self.discard_passage();
                self.jump_in_flight = None;
                let prev_height = self
                    .top
                    .as_ref()
                    .filter(|(top_id, _, height)| top_id == id && *height > 0.0)
                    .map(|(_, _, height)| *height);
                let cur = self.scroll_state.get();
                self.following = false;
                self.top = Some((id.clone(), *offset, prev_height.unwrap_or(0.0)));
                self.top_manual_seq = cur.manual_seq;
                self.min_record_revision = self.min_record_revision.max(revision);
                self.frame_restore = None;
                self.note_programmatic_scroll();
                self.resize_anchor = Some(ResizeAnchor {
                    id: id.clone(),
                    offset: *offset,
                    height: prev_height,
                    may_rescue: width_grew && *offset < 0.0,
                    rescued: false,
                    clamped: false,
                    settling: true,
                    observed: None,
                    settle_seq: Some(cur.seq + 1),
                    manual_seq: cur.manual_seq,
                });
            }
        }
    }

    // Rune suppresses `on_drawn_layout_tx` when a rebuilt
    // row keeps the same drawn rect; remove once `on_drawn_layout_tx` can re-fire on revision bumps.
    pub(in crate::chat) fn rescue_target_if_evicted(
        &mut self,
        messages: &[crate::history::Row],
        history_bounds: [f32; 4],
    ) -> Option<Bookmark> {
        if !(history_bounds[3] > 0.0 && history_bounds[1].is_finite()) {
            return None;
        }
        let manual_seq = self.scroll_state.get().manual_seq;
        if self
            .resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.manual_seq != manual_seq)
        {
            self.resize_anchor = None;
            return None;
        }
        let anchor = self.resize_anchor.as_mut()?;
        if !anchor.may_rescue || anchor.offset >= 0.0 || anchor.rescued || anchor.clamped {
            return None;
        }
        let anchor_pos = messages.iter().position(|row| row.id == anchor.id)?;
        let mut evicted_past_anchor = false;
        {
            let rows = self.live_rows.borrow();
            for (id, (weak, live)) in rows.iter() {
                if weak.strong_count() == 0 {
                    continue;
                }
                if !Self::hits_probe(history_bounds[1], live.get()) {
                    continue;
                }
                if id == &anchor.id {
                    return None;
                }
                if messages
                    .iter()
                    .position(|row| row.id == *id)
                    .is_some_and(|pos| pos > anchor_pos)
                {
                    evicted_past_anchor = true;
                }
            }
        }
        if !evicted_past_anchor {
            return None;
        }
        anchor.rescued = true;
        anchor.may_rescue = false;
        anchor.settling = false;
        anchor.settle_seq = None;
        anchor.observed = None;
        Some(Bookmark::Message {
            id: anchor.id.clone(),
            offset: 0.0,
        })
    }

    pub(super) fn let_down_by_resize(&self) -> bool {
        let cur = self.scroll_state.get();
        self.resize_anchor
            .as_ref()
            .and_then(|anchor| anchor.observed)
            .is_some_and(|observed| {
                observed.at_bottom
                    && cur.max > observed.max + 0.5
                    && cur.manual_seq == observed.manual_seq
                    && !cur.user_scrolled_from(observed)
            })
    }

    pub(super) fn on_at_bottom(&mut self, at_bottom: bool, pending_resize: bool, gap: bool) {
        let cur = self.scroll_state.get();
        if self
            .resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.manual_seq != cur.manual_seq)
        {
            self.resize_anchor = None;
        }
        let seq = cur.seq;
        if let Some(anchor) = &mut self.resize_anchor
            && anchor.settling
            && anchor.settle_seq.is_some_and(|limit| seq > limit)
        {
            anchor.settling = false;
            anchor.settle_seq = None;
        }
        let in_flight = self
            .resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.rescued || anchor.settling);
        self.at_bottom = at_bottom;
        if !at_bottom {
            self.following = false;
            let keep_anchor = self
                .resize_anchor
                .as_ref()
                .is_some_and(|anchor| anchor.rescued || anchor.may_rescue)
                || (pending_resize && self.let_down_by_resize());
            if !keep_anchor {
                self.resize_anchor = None;
            }
        } else if !pending_resize && !in_flight {
            self.following = true;
            if !gap {
                self.top_manual_seq = self.scroll_state.get().manual_seq;
            }
            self.resize_anchor = None;
        } else if !pending_resize
            && let Some(anchor) = &mut self.resize_anchor
            && anchor.settling
        {
            anchor.settling = false;
            anchor.settle_seq = None;
        }
    }

    pub(super) fn arm_resize_anchor(
        &mut self,
        revision: u64,
        id: String,
        offset: f32,
        width_grew: bool,
    ) {
        self.receipt_shift = None;
        self.min_record_revision = self.min_record_revision.max(revision);
        let cur = self.scroll_state.get();
        let keep_rescue = self
            .resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.id == id && anchor.may_rescue);
        let keep_rescued = self
            .resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.id == id && anchor.rescued);
        let height = self
            .resize_anchor
            .as_ref()
            .filter(|anchor| anchor.id == id)
            .and_then(|anchor| anchor.height)
            .or_else(|| {
                self.top
                    .as_ref()
                    .filter(|(top_id, _, height)| top_id == &id && *height > 0.0)
                    .map(|(_, _, height)| *height)
            });
        self.resize_anchor = Some(ResizeAnchor {
            id,
            offset,
            height,
            may_rescue: !keep_rescued && (width_grew || keep_rescue),
            rescued: keep_rescued,
            clamped: false,
            settling: false,
            observed: (!keep_rescued && cur.seq > 0).then_some(ObservedAnchor {
                offset: cur.offset,
                max: cur.max,
                at_bottom: self.at_bottom || cur.at_bottom(),
                manual_seq: cur.manual_seq,
            }),
            settle_seq: None,
            manual_seq: cur.manual_seq,
        });
    }

    pub(in crate::chat) fn advance_row_guard(&mut self, revision: u64) {
        self.min_record_revision = self.min_record_revision.max(revision);
    }

    pub(in crate::chat) fn clear_row_guard(&mut self) {
        self.scope = Rc::new(());
        self.discard_passage();
        self.clear_active_jump();
        self.lookup = None;
        self.resize_anchor = None;
        self.measured_reply = None;
        self.reply_hold_armed = false;
        self.paging_key_clock = None;
        self.reply_input_clock = None;
        self.min_record_revision = 0;
        self.frame_restore = None;
        self.end_wheel_gesture();
        // The cached rows can be a shorter window. Comparing their offset to the old
        // viewport before the new one reports a scroll would replay a phantom gesture.
        self.scroll_state = Rc::new(Cell::new(ScrollObserved {
            manual_seq: self.manual_scroll_seq(),
            ..Default::default()
        }));
        self.last_touch_probe_seq.set(0);
        // A row drawn again starts shorter than it ends: a height kept from before would read as a
        // narrower row and move the place.
        if let Some((_, _, height)) = &mut self.top {
            *height = 0.0;
        }
        self.rows_bounds = rune_theme_codenomad::layout::DrawnRect::new([0.0; 4]);
        self.live_rows.borrow_mut().clear();
    }

    fn depth_in(&self, id: &str) -> Option<f32> {
        let (top, offset, _) = self.top.as_ref()?;
        (id == top && *offset < 0.0 && !self.following && self.top_is_fresh()).then_some(-offset)
    }

    pub(in crate::chat) fn measure_reply(&mut self, id: &str, revision: u64, frame: u64) {
        if let Some(depth) = self.depth_in(id) {
            self.arm_resize_anchor(revision, id.to_owned(), -depth, false);
            self.receipt_shift = Some((frame, 0.0));
            if let Some(anchor) = &mut self.resize_anchor {
                anchor.settling = true;
            }
        }
    }

    pub(super) fn hits_probe(top: f32, [_, y, _, height]: [f32; 4]) -> bool {
        let probe = top + 0.5;
        top.is_finite()
            && y.is_finite()
            && height.is_finite()
            && height > 0.0
            && y <= probe
            && y + height > probe
    }

    pub(super) fn record_for_revision(
        &mut self,
        revision: u64,
        id: &str,
        top: f32,
        rect: [f32; 4],
        is_after_anchor: impl FnOnce(&str, &str) -> bool,
    ) -> Option<(String, f32)> {
        let cur = self.scroll_state.get();
        if let Some(anchor) = &self.resize_anchor
            && (cur.manual_seq != anchor.manual_seq
                || anchor
                    .observed
                    .is_some_and(|observed| cur.user_scrolled_from(observed)))
        {
            self.resize_anchor = None;
        }
        if let Some(anchor) = &mut self.resize_anchor
            && anchor.id == id
            && (!anchor.rescued || revision >= self.min_record_revision)
            && rect[3].is_finite()
            && rect[3] > 0.0
        {
            anchor.may_rescue = false;
            if revision >= self.min_record_revision {
                anchor.settling = false;
                anchor.settle_seq = None;
            }
            if anchor.offset < 0.0 {
                let target_visible = match anchor.height {
                    // A loading row may have held just one pixel past the bookmark.
                    // If the passage is gone, leave the last line in view.
                    _ if rect[3] + anchor.offset <= 0.5 => Some(ROTATION_VISIBLE_FLOOR),
                    Some(prev_h) if rect[3] < prev_h - 0.5 => Some(
                        (prev_h + anchor.offset)
                            .max(0.0)
                            .min(ROTATION_VISIBLE_FLOOR),
                    ),
                    _ => None,
                };
                let actual = rect[1] - top;
                if let Some(target_visible) = target_visible {
                    let floor = -(rect[3] - rect[3].min(target_visible)).max(0.0);
                    if anchor.offset < floor - 0.5 || anchor.rescued {
                        anchor.offset = floor;
                        anchor.height = Some(rect[3]);
                        anchor.rescued = false;
                        anchor.clamped = true;
                        anchor.observed = None;
                        if self.at_bottom && floor <= actual + 0.5 {
                            self.top = Some((id.into(), actual, rect[3]));
                            self.top_manual_seq = cur.manual_seq;
                            return None;
                        }
                        anchor.settling = true;
                        anchor.settle_seq = Some(cur.seq + 1);
                        self.top = Some((id.into(), floor, rect[3]));
                        self.top_manual_seq = cur.manual_seq;
                        return Some((id.into(), floor));
                    }
                } else if anchor.rescued {
                    let target = anchor.offset;
                    anchor.rescued = false;
                    anchor.clamped = true;
                    anchor.observed = None;
                    if self.at_bottom && target <= actual + 0.5 {
                        self.top = Some((id.into(), actual, rect[3]));
                        self.top_manual_seq = cur.manual_seq;
                        return None;
                    }
                    anchor.settling = true;
                    anchor.settle_seq = Some(cur.seq + 1);
                    return Some((id.into(), target));
                }
            }
        }
        if let Some(anchor) = &mut self.resize_anchor
            && anchor.may_rescue
            && anchor.id != id
            && anchor.offset < 0.0
            && !anchor.rescued
            && !anchor.clamped
            && Self::hits_probe(top, rect)
            && is_after_anchor(&anchor.id, id)
        {
            anchor.rescued = true;
            anchor.may_rescue = false;
            anchor.settling = false;
            anchor.settle_seq = None;
            anchor.observed = None;
            return Some((anchor.id.clone(), 0.0));
        }
        if revision < self.min_record_revision {
            return None;
        }
        if !Self::hits_probe(top, rect) {
            return None;
        }
        let let_down = self.let_down_by_resize();
        if let Some(anchor) = &mut self.resize_anchor {
            anchor.settling = false;
            anchor.settle_seq = None;
            if self.at_bottom || let_down {
                return None;
            }
        }
        self.resize_anchor = None;
        self.record(id, top, rect);
        None
    }

    pub(super) fn record_first_below_top(
        &mut self,
        revision: u64,
        id: &str,
        bounds: [f32; 4],
        rect: [f32; 4],
    ) {
        if revision < self.min_record_revision {
            return;
        }
        let top = bounds[1];
        let bottom = top + bounds[3];
        if top.is_finite()
            && bottom.is_finite()
            && rect[1].is_finite()
            && rect[3].is_finite()
            && rect[3] > 0.0
            && rect[1] > top + 0.5
            && rect[1] < bottom
        {
            let cur = self.scroll_state.get();
            if let Some(anchor) = &self.resize_anchor
                && (cur.manual_seq != anchor.manual_seq
                    || anchor
                        .observed
                        .is_some_and(|observed| cur.user_scrolled_from(observed)))
            {
                self.resize_anchor = None;
            }
            let let_down = self.let_down_by_resize();
            if let Some(anchor) = &mut self.resize_anchor {
                anchor.settling = false;
                anchor.settle_seq = None;
                if self.at_bottom || let_down {
                    return;
                }
            }
            self.resize_anchor = None;
            self.jump_in_flight = None;
            self.top = Some((id.into(), rect[1] - top, rect[3]));
            self.top_manual_seq = self.scroll_state.get().manual_seq;
        }
    }

    pub(super) fn record(&mut self, id: &str, top: f32, [_, y, _, height]: [f32; 4]) {
        self.jump_in_flight = None;
        if Self::hits_probe(top, [0.0, y, 0.0, height]) {
            self.top = Some((id.into(), y - top, height));
            self.top_manual_seq = self.scroll_state.get().manual_seq;
        }
        if self.jump.as_deref() == Some(id) && height > 0.0 && y <= top + 1.0 && y + height > top {
            self.jump = None;
        }
    }
}

pub(crate) fn preserve_on_resize(
    s: &mut State,
    tx: &mut Tx,
    width_changed: bool,
    width_grew: bool,
) {
    if s.messages.is_empty()
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::is_hidden)
    {
        return;
    }
    if rearm_replay_on_layout_change(s, tx) {
        return;
    }
    if s.transcript_display.reading().awaiting_wheel_replay() {
        return;
    }
    if s.reader
        .as_ref()
        .is_some_and(|reader| reader.defers_scroll())
        || s.transcript_display.timeline.has_pending_alignment()
    {
        return;
    }
    let keep_sync_undo = s
        .reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_sync_undo)
        && s.transcript_display.reading().frame_restore.is_some();
    let revision = s.revision;
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let reading = s.transcript_display.reading_mut();
    let bookmark = s.reader.as_ref().map_or_else(
        || reading.live_bookmark(history_bounds, false),
        |reader| reader.bookmark_at(reading, history_bounds),
    );
    match &bookmark {
        Bookmark::Latest => {}
        Bookmark::Message { id, offset } => {
            if reading.resize_anchor.is_some()
                && (reading.at_bottom || reading.let_down_by_resize())
            {
                let cur = reading.scroll_state.get();
                let user_scrolled = reading.resize_anchor.as_ref().is_some_and(|anchor| {
                    cur.manual_seq != anchor.manual_seq
                        || anchor
                            .observed
                            .is_some_and(|observed| cur.user_scrolled_from(observed))
                });
                if user_scrolled {
                    reading.resize_anchor = None;
                    reading.frame_restore = None;
                    let at_bottom = cur.at_bottom();
                    reading.at_bottom = at_bottom;
                    reading.following = at_bottom;
                    return;
                }
                s.revision += 1;
                let next = s.revision;
                let reading = s.transcript_display.reading_mut();
                reading.arm_resize_anchor(next, id.clone(), *offset, width_grew);
                if !keep_sync_undo {
                    reading.arm_frame_restore();
                }
                if let Some(anchor) = &mut reading.resize_anchor {
                    anchor.observed = None;
                    anchor.settling = true;
                    anchor.settle_seq = Some(cur.seq + 1);
                }
                reading.note_programmatic_scroll();
                tx.instant();
                Reading::restore(&bookmark, tx);
            } else if width_changed {
                if !keep_sync_undo {
                    reading.frame_restore = None;
                }
                reading.arm_resize_anchor(revision, id.clone(), *offset, width_grew);
            } else if reading.at_bottom {
                if !keep_sync_undo {
                    reading.frame_restore = None;
                }
                reading.arm_resize_anchor(revision, id.clone(), *offset, false);
            }
        }
    }
}

pub(crate) fn restore_position(s: &mut State, tx: &mut Tx) {
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    s.transcript_display
        .reading_mut()
        .restore_position(s.reader.as_ref(), history_bounds, tx);
}

fn place_row(s: &mut State, tx: &mut Tx, key: String, offset: f32) {
    s.revision += 1;
    let reading = s.transcript_display.reading_mut();
    reading.advance_row_guard(s.revision);
    reading.note_programmatic_scroll();
    tx.instant();
    tx.scroll_key_to(key, offset);
}

pub(in crate::chat) fn row(s: &State, id: String, view: El, nonempty: bool) -> El {
    let reading = s.transcript_display.reading();
    let reading_scope = reading.scope();
    let (row_alive, row_rect) = reading.live_row_handle(&id);
    let revision = s.revision;
    let scope = s.input_scope.clone();
    // Only assistant messages anchor per-message permission receipts (#1781); user,
    // shell, compaction, queued prompts, and pending warm previews never carry tool permissions.
    let can_have_receipts = crate::launcher::pending_selection(s).is_none()
        && s.messages
            .iter()
            .any(|m| m.id == id && m.role == "assistant");
    let lease = can_have_receipts.then(|| super::super::receipts::Receipts::lease(s, &id));
    let receipt = can_have_receipts
        .then(|| super::super::receipts::for_message(s, &id))
        .flatten();
    // A place inside a decision would put the shorter reply above the viewport,
    // cancelling the very read that brings the decision back.
    let depth = reading
        .depth_in(&id)
        .filter(|_| nonempty && can_have_receipts);
    let reserved = (can_have_receipts && nonempty && receipt.is_none())
        .then(|| s.transcript_display.receipts.reserved_depth(&id, depth))
        .flatten();
    let measured = depth
        .filter(|_| {
            reserved.is_none() && reading.restore_settling() && reading.receipt_shift.is_some()
        })
        .map(|depth| (depth, id.clone(), reading_scope.clone()));
    let view = if let Some(depth) = reserved {
        rune_theme_codenomad::transcript::reserve_reading_depth(view, depth)
    } else {
        view
    };
    let row = view
        .drawn_rect_into(&row_rect)
        .children(receipt)
        .on_drawn_layout_tx(move |s: &mut State, rect, tx| {
            let _alive = &row_alive;
            if !s.screen.is_launcher() && s.transcript_display.reading().same_scope(&reading_scope)
            {
                let bounds = s.tool_diff_preferences.history_bounds.get();
                if s.current_scope(&scope)
                    && let Some(lease) = &lease
                {
                    let visible = bounds[3] > 0.0
                        && rect[3] > 0.0
                        && rect[1] < bounds[1] + bounds[3]
                        && rect[1] + rect[3] > bounds[1] + 0.5;
                    let held = reserved.filter(|depth| rect[3] <= depth + 1.5);
                    if super::super::receipts::Receipts::demand(s, &id, visible, held, lease) {
                        tx.wake_after(std::time::Duration::ZERO);
                    }
                }
                if bounds[3] > 0.0 {
                    let messages = &s.messages;
                    let is_first = messages.first().is_some_and(|m| m.id == id);
                    if let Some((anchor_id, offset)) = s
                        .transcript_display
                        .reading_mut()
                        .record_for_revision(revision, &id, bounds[1], rect, |anchor_id, row_id| {
                            let anchor_pos = messages.iter().position(|m| m.id == anchor_id);
                            let row_pos = messages.iter().position(|m| m.id == row_id);
                            matches!((anchor_pos, row_pos), (Some(a), Some(r)) if r > a)
                        })
                    {
                        place_row(s, tx, anchor_id, offset);
                        return;
                    }
                    if is_first && !Reading::hits_probe(bounds[1], rect) {
                        s.transcript_display
                            .reading_mut()
                            .record_first_below_top(revision, &id, bounds, rect);
                    }
                }
            }
            tx.live_only();
        });
    let Some((depth, id, scope)) = measured else {
        return row;
    };
    // Measure the reply inside its reservation before drawing. A correction
    // left for the next layout callback would cancel a new wheel gesture.
    let row = row
        .key("measured-reply")
        .on_mount(move |_: &mut State, tx| {
            tx.live_only();
            let scope = scope.clone();
            let id = id.clone();
            tx.read_layout("measured-reply", move |s: &mut State, rect, tx| {
                let top = s.tool_diff_preferences.history_bounds.get()[1];
                let reading = s.transcript_display.reading_mut();
                let Some(rect) = rect.filter(|_| {
                    reading.same_scope(&scope)
                        && reading.receipt_shift.is_some()
                        && reading.depth_in(&id) == Some(depth)
                }) else {
                    tx.live_only();
                    return;
                };
                let target = reading.record_for_revision(revision, &id, top, rect, |_, _| false);
                if let Some((_, shift)) = &mut reading.receipt_shift {
                    // The reservation showed one point of the reply above the following text.
                    *shift = rect[3] + target.as_ref().map_or(-depth, |(_, y)| *y) - 1.0;
                }
                if let Some((key, offset)) = target {
                    place_row(s, tx, key, offset);
                } else {
                    tx.live_only();
                }
            });
        });
    rune_theme_codenomad::transcript::reserve_reading_depth(rune::col().child(row), depth)
}
