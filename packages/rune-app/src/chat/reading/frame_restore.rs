use super::{Bookmark, FrameRestore, FrameRestoreTarget, Reading, SYNC_UNDO_GESTURE_IDLE_SECS};
use crate::State;
use std::cell::Cell;

impl Reading {
    pub(crate) fn queue_replay_replacement(
        &self,
        old_items: &[codenomad_client::inbox::QueuedPrompt],
        next_items: &[codenomad_client::inbox::QueuedPrompt],
    ) -> Option<Bookmark> {
        let Some(FrameRestore {
            target:
                FrameRestoreTarget::ReplayDeltas {
                    anchor: Bookmark::Message { id, .. },
                    ..
                },
            ..
        }) = self.frame_restore.as_ref()
        else {
            return None;
        };
        let idx = old_items.iter().position(|item| item.id == *id)?;
        if next_items.iter().any(|item| item.id == *id) {
            return None;
        }
        Some(
            old_items[idx + 1..]
                .iter()
                .find(|item| next_items.iter().any(|cand| cand.id == item.id))
                .map_or(Bookmark::Latest, |item| Bookmark::Message {
                    id: item.id.clone(),
                    offset: 0.0,
                }),
        )
    }

    pub(crate) fn note_queue_layout_change(&mut self, replacement: Option<Bookmark>) {
        self.queue_layout_seq = self.queue_layout_seq.wrapping_add(1);
        if let Some(next_anchor) = replacement
            && let Some(fr) = self.frame_restore.as_mut()
            && let FrameRestoreTarget::ReplayDeltas {
                anchor,
                anchor_retargeted,
                ..
            } = &mut fr.target
        {
            *anchor = next_anchor;
            *anchor_retargeted = true;
        }
    }

    pub(crate) fn note_content_layout_change(&mut self) {
        self.content_layout_seq = self.content_layout_seq.wrapping_add(1);
    }

    pub(super) fn on_history_input_pending(
        &mut self,
        clock: f64,
        supersede: bool,
        from_press: bool,
    ) -> bool {
        if let Some(fr) = self.frame_restore.as_mut()
            && !fr.handled
            && fr.probe_live
            && matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
        {
            fr.defer_for_input_clock = Some(clock);
            if supersede {
                fr.superseded_by_key = true;
            }
            if from_press {
                fr.had_press_defer = true;
            }
            return true;
        }
        false
    }

    #[cfg(test)]
    pub(in crate::chat) fn has_pending_restore_probe(&self) -> bool {
        self.frame_restore.as_ref().is_some_and(|fr| {
            !fr.handled && fr.probe_live && matches!(fr.checked.get(), None | Some(Some(_)))
        })
    }

    pub(super) fn frame_restore_matches(&self, fr: &FrameRestore, clock: f64) -> bool {
        let cur_seq = self.scroll_state.get().seq;
        if cur_seq == fr.obs_seq {
            return true;
        }
        if !fr.handled
            && fr.probe_live
            && matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
        {
            return true;
        }
        fr.post_probe.as_ref().is_some_and(|p| p.clock == clock) && cur_seq == fr.obs_seq + 1
    }

    pub(super) fn pending_resize_wheel_replay(&self) -> bool {
        let cur = self.scroll_state.get();
        self.frame_restore.as_ref().is_some_and(|fr| {
            fr.handled
                && !fr.probe_live
                && fr.post_probe.is_some()
                && matches!(
                    &fr.target,
                    FrameRestoreTarget::ReplayDeltas { deltas, .. } if !deltas.is_empty()
                )
                && cur.last_resize_seq == cur.seq
                && cur.seq == fr.obs_seq + 1
        })
    }

    pub(in crate::chat) fn keeps_sync_undo_alive(&self) -> bool {
        self.pending_resize_wheel_replay()
            || self.frame_restore.as_ref().is_some_and(|fr| {
                !fr.handled
                    || (matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
                        && self.scroll_state.get().seq == fr.obs_seq)
            })
    }

    pub(crate) fn awaiting_wheel_replay(&self) -> bool {
        self.pending_resize_wheel_replay()
            || self.frame_restore.as_ref().is_some_and(|fr| {
                !fr.handled
                    && fr.probe_live
                    && matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
            })
    }

    pub(super) fn begin_wheel_gesture(&mut self) {
        self.phased_wheel_active = true;
        self.phased_vertical_claimed_clock = None;
        self.sync_undo_gesture_clock = None;
        self.sync_undo_gesture_moved = false;
    }

    pub(crate) fn end_wheel_gesture(&mut self) {
        self.phased_wheel_active = false;
        self.phased_vertical_claimed_clock = None;
        self.sync_undo_gesture_clock = None;
        self.sync_undo_gesture_moved = false;
    }

    pub(super) fn claim_vertical_wheel_gesture(&mut self, clock: f64) {
        if self.phased_wheel_active {
            self.phased_vertical_claimed_clock = Some(clock);
        }
    }

    pub(super) fn arm_sync_undo_gesture(&mut self, clock: f64, moved: bool) {
        if self.phased_wheel_active {
            self.phased_vertical_claimed_clock = Some(clock);
            self.sync_undo_gesture_clock = Some(clock);
            self.sync_undo_gesture_moved |= moved;
        }
    }

    pub(in crate::chat) fn clear_sync_undo_gesture(&mut self) {
        self.sync_undo_gesture_clock = None;
        self.sync_undo_gesture_moved = false;
    }

    pub(super) fn vertical_wheel_gesture_claimed(&self, clock: f64) -> bool {
        self.phased_vertical_claimed_clock.is_some_and(|at| {
            clock.is_finite() && at.is_finite() && (clock - at) < SYNC_UNDO_GESTURE_IDLE_SECS
        })
    }

    pub(super) fn note_inner_wheel(&mut self, clock: f64, can_x: bool, can_y: bool) {
        match self.inner_wheel_can_scroll {
            Some((at, x, y)) if at == clock => {
                self.inner_wheel_can_scroll = Some((clock, x || can_x, y || can_y));
            }
            _ => {
                self.inner_wheel_can_scroll = Some((clock, can_x, can_y));
            }
        }
    }

    pub(super) fn take_inner_wheel(&mut self, clock: f64) -> (bool, bool) {
        match self.inner_wheel_can_scroll.take() {
            Some((at, x, y)) if at == clock => (x, y),
            _ => (false, false),
        }
    }

    pub(super) fn sync_undo_gesture_active(&self) -> bool {
        self.sync_undo_gesture_clock.is_some()
    }

    pub(in crate::chat) fn keeps_sync_undo_for_gesture(&self, clock: f64) -> bool {
        self.sync_undo_gesture_clock.is_some_and(|at| {
            clock.is_finite() && at.is_finite() && (clock - at) < SYNC_UNDO_GESTURE_IDLE_SECS
        })
    }

    pub(in crate::chat) fn arm_frame_restore(&mut self) {
        self.arm_frame_restore_target(FrameRestoreTarget::Offset, true);
    }

    pub(in crate::chat) fn arm_frame_restore_for(
        &mut self,
        bookmark: &Bookmark,
        had_manual_scroll: bool,
        trimmed_laid_out: bool,
    ) {
        let cur = self.scroll_state.get();
        if trimmed_laid_out {
            if cur.seq > 0 {
                self.frame_restore_epoch += 1;
                self.frame_restore = Some(FrameRestore {
                    epoch: self.frame_restore_epoch,
                    obs_offset: cur.offset,
                    obs_max: cur.max,
                    obs_rows_height: self.rows_bounds.get()[3],
                    obs_seq: cur.seq,
                    direct_seq: cur.last_direct_seq,
                    queue_layout_seq: self.queue_layout_seq,
                    content_layout_seq: self.content_layout_seq,
                    target: FrameRestoreTarget::ReplayDeltas {
                        anchor: bookmark.clone(),
                        deltas: Vec::new(),
                        restored_anchor: false,
                        anchor_retargeted: false,
                        content_clamped_retried: false,
                    },
                    probe_live: false,
                    probe_ready: None,
                    input_poll_clock: None,
                    defer_for_input_clock: None,
                    superseded_by_key: false,
                    had_press_defer: false,
                    diagonal_fallback_base_offset: None,
                    handled: true,
                    post_probe: None,
                    checked: Cell::new(Some(None)),
                });
            } else {
                self.frame_restore = None;
            }
            return;
        }
        let probe_live = !had_manual_scroll && self.top_is_fresh() && !cur.coasting();
        let target = match bookmark {
            Bookmark::Latest => FrameRestoreTarget::FromBottom,
            Bookmark::Message { id, offset } => FrameRestoreTarget::Anchor(id.clone(), *offset),
        };
        self.arm_frame_restore_target(target, probe_live);
    }

    fn arm_frame_restore_target(&mut self, target: FrameRestoreTarget, probe_live: bool) {
        let cur = self.scroll_state.get();
        if cur.seq > 0 {
            self.frame_restore_epoch += 1;
            self.frame_restore = Some(FrameRestore {
                epoch: self.frame_restore_epoch,
                obs_offset: cur.offset,
                obs_max: cur.max,
                obs_rows_height: self.rows_bounds.get()[3],
                obs_seq: cur.seq,
                direct_seq: cur.last_direct_seq,
                queue_layout_seq: self.queue_layout_seq,
                content_layout_seq: self.content_layout_seq,
                target,
                probe_live,
                probe_ready: None,
                input_poll_clock: None,
                defer_for_input_clock: None,
                superseded_by_key: false,
                had_press_defer: false,
                diagonal_fallback_base_offset: None,
                handled: false,
                post_probe: None,
                checked: Cell::new(None),
            });
        } else {
            self.frame_restore = None;
        }
    }
}

pub(super) fn replay_deltas_checked(start: f32, max: f32, deltas: &[f32]) -> (f32, bool) {
    let mut dest = start.clamp(0.0, max);
    let mut clamped = (dest - start).abs() > 0.5;
    for &dy in deltas {
        let raw = dest - dy;
        let next = raw.clamp(0.0, max);
        if (next - raw).abs() > 0.5 {
            clamped = true;
        }
        dest = next;
    }
    (dest, clamped)
}

pub(super) fn replay_anchor_present(s: &State, anchor: &Bookmark) -> bool {
    match anchor {
        Bookmark::Latest => !s.history_detached,
        Bookmark::Message { id, .. } => {
            s.messages.iter().any(|row| row.id == *id)
                || (!s.history_detached
                    && s.transcript_display
                        .queue
                        .items()
                        .iter()
                        .any(|item| item.id == *id))
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct LiveHistoryMetrics {
    pub(super) offset: f32,
    pub(super) max: f32,
    pub(super) rows_height: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

pub(super) fn live_history_metrics(cx: &rune::Cx<State>) -> Option<LiveHistoryMetrics> {
    // Query all four layout subscriptions unconditionally so Rune registers them in one frame.
    let rows_unscrolled = rune_theme_codenomad::layout::layout_rect(cx, "rows");
    let rows_scrolled = rune_theme_codenomad::layout::window_layout(cx, "rows");
    let hist_unscrolled = rune_theme_codenomad::layout::layout_rect(cx, "history");
    let hist_scrolled = rune_theme_codenomad::layout::window_layout(cx, "history");
    let (Some(rows_unscrolled), Some(rows_scrolled), Some(hist_unscrolled), Some(hist_scrolled)) = (
        rows_unscrolled,
        rows_scrolled,
        hist_unscrolled,
        hist_scrolled,
    ) else {
        return None;
    };
    let offset = (rows_unscrolled[1] - rows_scrolled[1]) - (hist_unscrolled[1] - hist_scrolled[1]);
    let max = ((rows_unscrolled[1] + rows_unscrolled[3])
        - (hist_unscrolled[1] + hist_unscrolled[3]))
        .max(0.0);
    let rows_height = rows_unscrolled[3];
    let (width, height) = (hist_unscrolled[2], hist_unscrolled[3]);
    (offset.is_finite()
        && max.is_finite()
        && rows_height.is_finite()
        && width.is_finite()
        && height.is_finite())
    .then_some(LiveHistoryMetrics {
        offset,
        max,
        rows_height,
        width,
        height,
    })
}

// Prepending or measuring virtual rows shifts the offset by the height change of `rows`, which
// equals total scrollport growth unless a sibling above `rows` (such as a session banner) also
// changed height during the same commit pass.
pub(super) fn layout_compensated(delta: f32, growth: f32, rows_growth: Option<f32>) -> bool {
    (growth.abs() > 0.5 && (delta - growth).abs() <= 0.5)
        || rows_growth.is_some_and(|rg| rg.abs() > 0.5 && (delta - rg).abs() <= 0.5)
}

pub(crate) fn probe_resuming_scroll(s: &State, cx: &rune::Cx<State>) {
    if s.screen.is_launcher()
        || !s
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::is_resuming)
    {
        return;
    }
    let reading = s.transcript_display.reading();
    let cur = reading.scroll_state.get();
    if cur.seq <= 1
        || cur.ignore_manual_once
        || cur.coasting()
        || reading.last_touch_probe_seq.get() == cur.seq
    {
        return;
    }
    let Some(live) = live_history_metrics(cx) else {
        return;
    };
    let obs_rows_height = reading.rows_bounds.get()[3];
    let rows_growth = (obs_rows_height > 0.5).then_some(live.rows_height - obs_rows_height);
    if (live.width - cur.viewport_w).abs() > 0.5
        || live.height > cur.viewport_h + 0.5
        || layout_compensated(live.offset - cur.offset, live.max - cur.max, rows_growth)
    {
        return;
    }
    let live_at_bottom = live.max <= 0.5 || live.offset >= live.max - 0.5;
    if live_at_bottom && (cur.at_bottom() || cur.offset > live.max + 0.5) {
        return;
    }
    if (live.offset - cur.offset).abs() > 0.5 {
        reading.last_touch_probe_seq.set(cur.seq);
        reading.note_pending_manual_scroll();
    }
}

pub(super) fn fallback_replay_anchor(s: &State, missing: &Bookmark) -> Option<Bookmark> {
    let reading = s.transcript_display.reading();
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let vanished_y = match missing {
        Bookmark::Message { id, offset } => {
            let rows = reading.live_rows.borrow();
            rows.get(id)
                .and_then(|(weak, live)| {
                    (weak.strong_count() > 0)
                        .then(|| live.get())
                        .and_then(|r| (r[3] > 0.0 && r[1].is_finite()).then_some(r[1]))
                })
                .or_else(|| {
                    (history_bounds[3] > 0.0 && history_bounds[1].is_finite())
                        .then_some(history_bounds[1] + *offset)
                })
        }
        Bookmark::Latest => None,
    };
    if let Some(target_y) = vanished_y {
        let rows = reading.live_rows.borrow();
        let mut next_below: Option<(String, f32)> = None;
        let mut prev_above: Option<(String, f32)> = None;
        for (id, (weak, live)) in rows.iter() {
            if weak.strong_count() == 0 {
                continue;
            }
            let alive = s.messages.iter().any(|row| row.id == *id)
                || (!s.history_detached
                    && s.transcript_display
                        .queue
                        .items()
                        .iter()
                        .any(|item| item.id == *id));
            if !alive {
                continue;
            }
            let rect = live.get();
            if rect[3] <= 0.0 || !rect[1].is_finite() {
                continue;
            }
            if rect[1] >= target_y - 0.5 {
                if next_below.as_ref().is_none_or(|(_, best)| rect[1] < *best) {
                    next_below = Some((id.clone(), rect[1]));
                }
            } else if prev_above.as_ref().is_none_or(|(_, best)| rect[1] > *best) {
                prev_above = Some((id.clone(), rect[1]));
            }
        }
        if let Some((id, _)) = next_below {
            return Some(Bookmark::Message { id, offset: 0.0 });
        }
        if !s.history_detached {
            return Some(Bookmark::Latest);
        }
        if let Some((id, _)) = prev_above {
            return Some(Bookmark::Message { id, offset: 0.0 });
        }
    }
    if !s.history_detached {
        Some(Bookmark::Latest)
    } else {
        s.messages.last().map(|row| Bookmark::Message {
            id: row.id.clone(),
            offset: 0.0,
        })
    }
}
