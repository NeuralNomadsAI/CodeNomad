use rune::Tx;
use rune_theme_codenomad::{layout::DrawnRect, timeline::ScrollPosition};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

mod anchor;
mod frame_restore;
mod long_reply;
mod navigation;
mod replay;
mod viewport;
mod wheel;

#[cfg(test)]
mod passage_tests;
#[cfg(test)]
mod tests;

pub(crate) use crate::session_snapshot::Bookmark;
pub(super) use anchor::row;
pub(crate) use anchor::{preserve_on_resize, restore_position};
pub(crate) use frame_restore::probe_resuming_scroll;
pub(super) use long_reply::{
    observe as observe_long_reply, release as release_long_reply, streaming_text,
};
pub(crate) use long_reply::{poll as poll_long_reply, probe as long_reply_probe};
pub(super) use navigation::passage;
pub(crate) use navigation::{can_jump_user, jump_commit_probe, jump_user, poll_jump};
#[cfg(test)]
pub(crate) use navigation::{keep_passage, passage_target};
pub(crate) use replay::{flush_wheel_replay, rearm_replay_on_layout_change, wheel_restore_probe};
pub(crate) use viewport::{
    InnerScrollRegion, handle_forwarded_history_wheel, history_paging_key, inner_diff_scroller,
    inner_scroller, viewport,
};
pub(crate) use wheel::effective_wheel_delta;

const ROTATION_VISIBLE_FLOOR: f32 = 24.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ScrollObserved {
    offset: f32,
    prev_offset: f32,
    max: f32,
    viewport_w: f32,
    viewport_h: f32,
    seq: u64,
    last_resize_seq: u64,
    last_direct_seq: u64,
    manual_seq: u64,
    ignore_manual_once: bool,
    ignore_remount_bottom: bool,
    pending_scroll_commit: bool,
}

impl ScrollObserved {
    fn at_bottom(self) -> bool {
        self.max <= 0.5 || self.offset >= self.max - 0.5
    }

    fn coasting(self) -> bool {
        self.seq > 1 && (self.offset - self.prev_offset).abs() > 0.5
    }

    fn user_moved_from(self, prev: Self) -> bool {
        prev.seq > 0
            && !prev.ignore_manual_once
            && !(prev.ignore_remount_bottom && self.at_bottom())
            && (self.viewport_w - prev.viewport_w).abs() <= 0.5
            && self.viewport_h <= prev.viewport_h + 0.5
            && (self.offset - prev.offset).abs() > 0.5
            && !(prev.at_bottom() && self.at_bottom())
            && !(self.max < prev.max - 0.5 && self.at_bottom())
            && !((self.max - prev.max).abs() > 0.5
                && ((self.offset - prev.offset) - (self.max - prev.max)).abs() <= 0.5)
    }

    fn user_scrolled_from(self, observed: ObservedAnchor) -> bool {
        if self.seq == 0 {
            return false;
        }
        if observed.at_bottom && self.at_bottom() {
            return false;
        }
        if self.manual_seq == observed.manual_seq
            && (self.max - observed.max).abs() > 0.5
            && ((self.offset - observed.offset) - (self.max - observed.max)).abs() <= 0.5
        {
            return false;
        }
        (self.offset - observed.offset.min(self.max)).abs() > 0.5
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ObservedAnchor {
    offset: f32,
    max: f32,
    at_bottom: bool,
    manual_seq: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct ResizeAnchor {
    id: String,
    offset: f32,
    height: Option<f32>,
    may_rescue: bool,
    rescued: bool,
    clamped: bool,
    settling: bool,
    observed: Option<ObservedAnchor>,
    settle_seq: Option<u64>,
    manual_seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ReplayDelta {
    Vertical(f32),
    Diagonal {
        dy: f32,
        confirmed: bool,
        token: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum FrameRestoreTarget {
    Offset,
    Anchor(String, f32),
    FromBottom,
    ReplayDeltas {
        anchor: Bookmark,
        deltas: Vec<ReplayDelta>,
        restored_anchor: bool,
        anchor_retargeted: bool,
        content_clamped_retried: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PostProbe {
    clock: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct FrameRestore {
    epoch: u64,
    obs_offset: f32,
    obs_max: f32,
    obs_rows_height: f32,
    obs_seq: u64,
    direct_seq: u64,
    queue_layout_seq: u64,
    content_layout_seq: u64,
    target: FrameRestoreTarget,
    probe_live: bool,
    probe_ready: Option<f32>,
    input_poll_clock: Option<f64>,
    defer_for_input_clock: Option<f64>,
    superseded_by_key: bool,
    had_press_defer: bool,
    diagonal_fallback_base_offset: Option<f32>,
    handled: bool,
    post_probe: Option<PostProbe>,
    checked: Cell<Option<Option<f32>>>,
}

const SYNC_UNDO_GESTURE_IDLE_SECS: f64 = 1.0;

pub(crate) struct Reading {
    scope: Rc<()>,
    following: bool,
    at_bottom: bool,
    released_reply: Option<String>,
    measured_reply: Option<long_reply::Measurement>,
    reply_hold_probe: u64,
    reply_hold_armed: bool,
    reply_input_clock: Option<f64>,
    receipt_shift: Option<(u64, f32)>,
    top: Option<(String, f32, f32)>,
    top_manual_seq: u64,
    min_record_revision: u64,
    queue_layout_seq: u64,
    content_layout_seq: u64,
    resize_anchor: Option<ResizeAnchor>,
    frame_restore_epoch: u64,
    diagonal_token: u64,
    frame_restore: Option<FrameRestore>,
    phased_wheel_active: bool,
    phased_vertical_claimed_clock: Option<f64>,
    inner_wheel_can_scroll: Option<(f64, bool, bool)>,
    paging_key_clock: Option<f64>,
    history_hovered: bool,
    sync_undo_gesture_clock: Option<f64>,
    sync_undo_gesture_moved: bool,
    last_touch_probe_seq: Cell<u64>,
    scroll_state: Rc<Cell<ScrollObserved>>,
    rows_bounds: DrawnRect,
    live_rows: Rc<RefCell<HashMap<String, (Weak<()>, DrawnRect)>>>,
    passage: Option<Passage>,
    pub(crate) deferred_passage: Option<(String, f32)>,
    deferred_passage_manual_seq: Option<u64>,
    jump: Option<String>,
    jump_manual_seq: u64,
    jump_flight_seq: u64,
    jump_in_flight: Option<JumpInFlight>,
    lookup: Option<Jump>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct JumpInFlight {
    id: u64,
    scroll_seq: u64,
    manual_seq: u64,
}

struct Passage {
    message: String,
    key: String,
    offset: f32,
    mode: Option<crate::settings::TranscriptRow>,
}

struct Jump {
    scope: std::rc::Rc<()>,
    position: Option<String>,
    manual_seq: u64,
    steps: Vec<bool>,
    result: codenomad_client::Receiver<Option<codenomad_client::timeline::Outline>>,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            scope: Rc::new(()),
            following: true,
            at_bottom: true,
            released_reply: None,
            measured_reply: None,
            reply_hold_probe: 0,
            reply_hold_armed: false,
            reply_input_clock: None,
            receipt_shift: None,
            top: None,
            top_manual_seq: 0,
            min_record_revision: 0,
            queue_layout_seq: 0,
            content_layout_seq: 0,
            resize_anchor: None,
            frame_restore_epoch: 0,
            diagonal_token: 0,
            frame_restore: None,
            phased_wheel_active: false,
            phased_vertical_claimed_clock: None,
            inner_wheel_can_scroll: None,
            paging_key_clock: None,
            history_hovered: false,
            sync_undo_gesture_clock: None,
            sync_undo_gesture_moved: false,
            last_touch_probe_seq: Cell::new(0),
            scroll_state: Rc::new(Cell::new(ScrollObserved::default())),
            rows_bounds: DrawnRect::new([0.0; 4]),
            live_rows: Rc::new(RefCell::new(HashMap::new())),
            passage: None,
            deferred_passage: None,
            deferred_passage_manual_seq: None,
            jump: None,
            jump_manual_seq: 0,
            jump_flight_seq: 0,
            jump_in_flight: None,
            lookup: None,
        }
    }
}

impl Reading {
    pub(super) fn scope(&self) -> Rc<()> {
        self.scope.clone()
    }

    pub(super) fn same_scope(&self, scope: &Rc<()>) -> bool {
        Rc::ptr_eq(&self.scope, scope)
    }

    fn scroll_state(&self) -> Rc<Cell<ScrollObserved>> {
        self.scroll_state.clone()
    }

    pub(crate) fn rows_bounds(&self) -> &DrawnRect {
        &self.rows_bounds
    }

    pub(crate) fn manual_scroll_seq(&self) -> u64 {
        self.scroll_state.get().manual_seq
    }

    pub(super) fn unreported_scroll(&self, at: Option<ScrollPosition>) -> bool {
        let last = self.scroll_state.get();
        at.is_some_and(|p| {
            (p.offset[1] - last.offset).abs() > 0.5
                || p.target.is_some_and(|t| (t[1] - p.offset[1]).abs() > 0.5)
        })
    }

    pub(super) fn scroll_seq(&self) -> u64 {
        self.scroll_state.get().seq
    }

    pub(crate) fn scroll_snapshot(&self) -> (u64, f32, f32) {
        let cur = self.scroll_state.get();
        (cur.seq, cur.offset, cur.max)
    }

    // A directed jump supersedes the last drawn passage and any queued rail reflow.
    pub(crate) fn discard_passage(&mut self) {
        self.receipt_shift = None;
        self.passage = None;
        self.deferred_passage = None;
        self.deferred_passage_manual_seq = None;
    }

    pub(crate) fn clear_deferred_passage(&mut self) {
        self.deferred_passage = None;
        self.deferred_passage_manual_seq = None;
    }

    pub(crate) fn arm_deferred_passage(&mut self, target: (String, f32)) {
        self.deferred_passage = Some(target);
        self.deferred_passage_manual_seq = Some(self.scroll_state.get().manual_seq);
    }

    pub(crate) fn take_deferred_passage_manual_seq(&mut self) -> Option<u64> {
        self.deferred_passage_manual_seq.take()
    }

    pub(crate) fn restore_deferred_passage_manual_seq(&mut self, seq: Option<u64>) {
        self.deferred_passage_manual_seq = seq;
    }

    pub(crate) fn has_pending_user_jump(&self) -> bool {
        let cur = self.scroll_state.get();
        self.lookup
            .as_ref()
            .is_some_and(|jump| jump.manual_seq == cur.manual_seq)
            || self.jump_in_flight.is_some_and(|flight| {
                cur.seq == flight.scroll_seq && cur.manual_seq == flight.manual_seq
            })
    }

    pub(crate) fn has_paging_key_at(&self, clock: f64) -> bool {
        self.paging_key_clock == Some(clock)
    }

    fn resize_anchor_fresh(&self) -> bool {
        self.resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.manual_seq == self.scroll_state.get().manual_seq)
    }

    /// A restored place is still being laid out: the screen does not show it yet.
    pub(crate) fn restore_settling(&self) -> bool {
        self.resize_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.settling && anchor.manual_seq == self.manual_scroll_seq())
    }

    pub(super) fn set_jump(&mut self, id: String) {
        self.discard_passage();
        self.jump = Some(id);
        self.jump_manual_seq = self.scroll_state.get().manual_seq;
        self.jump_in_flight = None;
    }

    pub(super) fn mark_jump_in_flight(&mut self) {
        let cur = self.scroll_state.get();
        self.jump_flight_seq = self.jump_flight_seq.wrapping_add(1);
        self.jump_in_flight = Some(JumpInFlight {
            id: self.jump_flight_seq,
            scroll_seq: cur.seq,
            manual_seq: cur.manual_seq,
        });
    }

    pub(crate) fn clear_jump_in_flight(&mut self) {
        self.jump_in_flight = None;
    }

    pub(crate) fn cancel_user_lookup(&mut self) {
        self.lookup = None;
    }

    pub(crate) fn clear_active_jump(&mut self) {
        self.jump = None;
        self.jump_in_flight = None;
    }

    pub(crate) fn active_jump(&self) -> Option<&str> {
        self.jump
            .as_deref()
            .filter(|_| self.jump_manual_seq == self.scroll_state.get().manual_seq)
    }

    #[cfg(test)]
    pub(crate) fn jump_target(&self) -> Option<&str> {
        self.active_jump()
    }

    #[cfg(test)]
    pub(crate) fn passage_message(&self) -> Option<&str> {
        self.passage.as_ref().map(|p| p.message.as_str())
    }

    pub(super) fn pending_scroll_commit(&self) -> bool {
        self.scroll_state.get().pending_scroll_commit
    }

    pub(super) fn live_row_offset(&self, id: &str, history_top: f32) -> Option<f32> {
        if !history_top.is_finite() {
            return None;
        }
        let rows = self.live_rows.borrow();
        let (weak, live) = rows.get(id)?;
        if weak.strong_count() == 0 {
            return None;
        }
        let rect = live.get();
        (rect[3] > 0.0 && rect[1].is_finite()).then_some(rect[1] - history_top)
    }

    pub(super) fn trims_passage(
        &self,
        id: &str,
        resident: &[crate::history::Row],
        page: &crate::history::Page,
        [_, top, _, height]: [f32; 4],
    ) -> bool {
        if page.older.is_none() && page.newer.is_none() {
            return false;
        }
        let position = |edge: &crate::history::Row| resident.iter().position(|r| r.id == edge.id);
        let first = page.rows.first().and_then(position);
        let last = page.rows.last().and_then(position);
        if !page.rows.iter().any(|row| row.id == id) {
            let current = resident.iter().position(|row| row.id == id);
            return match (current, first, last) {
                (Some(i), Some(start), _) if i < start => page.older.is_some(),
                (Some(i), _, Some(end)) if i > end => page.newer.is_some(),
                (_, Some(_), Some(_)) => false,
                _ => true,
            };
        }
        // A newly revealed edge has no position in the old window. Until the hit is
        // drawn, the old viewport cannot prove that the new one fits either.
        let rows = self.live_rows.borrow();
        let visible = |row: &crate::history::Row| {
            rows.get(&row.id).is_some_and(|(alive, rect)| {
                let [_, y, _, h] = rect.get();
                alive.strong_count() > 0 && h > 0.0 && y < top + height && y + h > top
            })
        };
        let hit_visible = resident
            .iter()
            .find(|row| row.id == id)
            .is_some_and(visible);
        let trimmed = |cut: &[crate::history::Row]| {
            !cut.is_empty() && (!hit_visible || cut.iter().any(visible))
        };
        (page.older.is_some() && first.is_none_or(|i| trimmed(&resident[..i])))
            || (page.newer.is_some() && last.is_none_or(|i| trimmed(&resident[i + 1..])))
    }

    pub(super) fn row_end_is_visible(&self, id: &str, [_, top, _, height]: [f32; 4]) -> bool {
        let rows = self.live_rows.borrow();
        rows.get(id).is_some_and(|(alive, rect)| {
            let [_, y, _, h] = rect.get();
            alive.strong_count() > 0
                && h > 0.0
                && height > 0.0
                && y + h <= top + height
                && y + h > top
        })
    }

    pub(super) fn top_is_fresh(&self) -> bool {
        self.top_manual_seq == self.scroll_state.get().manual_seq
    }

    fn live_row_handle(&self, id: &str) -> (Rc<()>, DrawnRect) {
        let mut rows = self.live_rows.borrow_mut();
        if let Some((weak, live)) = rows.get(id)
            && let Some(alive) = weak.upgrade()
        {
            return (alive, live.clone());
        }
        if rows.len() > 64 {
            rows.retain(|_, (weak, _)| weak.strong_count() > 0);
        }
        let alive = Rc::new(());
        let live = DrawnRect::new([0.0; 4]);
        rows.insert(id.into(), (Rc::downgrade(&alive), live.clone()));
        (alive, live)
    }

    pub(crate) fn live_bookmark_fresh(
        &self,
        history_bounds: [f32; 4],
        gap: bool,
    ) -> Option<Bookmark> {
        if self.top_is_fresh() || self.resize_anchor_fresh() {
            let bookmark = self.bookmark(gap);
            if !gap || !matches!(bookmark, Bookmark::Latest) {
                return Some(bookmark);
            }
        }
        let cur = self.scroll_state.get();
        if cur.pending_scroll_commit {
            return None;
        }
        if !gap && cur.seq > 0 && cur.at_bottom() {
            return Some(Bookmark::Latest);
        }
        if history_bounds[3] > 0.0 && history_bounds[1].is_finite() {
            let rows = self.live_rows.borrow();
            let mut hit: Option<(String, f32)> = None;
            let mut below: Option<(String, f32)> = None;
            let bottom = history_bounds[1] + history_bounds[3];
            for (id, (weak, live)) in rows.iter() {
                if weak.strong_count() == 0 {
                    continue;
                }
                let rect = live.get();
                if Self::hits_probe(history_bounds[1], rect) {
                    let offset = rect[1] - history_bounds[1];
                    if hit.as_ref().is_none_or(|(_, best)| offset > *best) {
                        hit = Some((id.clone(), offset));
                    }
                } else if rect[1].is_finite()
                    && rect[3].is_finite()
                    && rect[3] > 0.0
                    && rect[1] > history_bounds[1] + 0.5
                    && rect[1] < bottom
                {
                    let offset = rect[1] - history_bounds[1];
                    if below.as_ref().is_none_or(|(_, best)| offset < *best) {
                        below = Some((id.clone(), offset));
                    }
                }
            }
            if let Some((id, offset)) = hit.or(below) {
                return Some(Bookmark::Message { id, offset });
            }
        }
        None
    }

    pub(crate) fn live_bookmark(&self, history_bounds: [f32; 4], gap: bool) -> Bookmark {
        self.live_bookmark_fresh(history_bounds, gap)
            .unwrap_or_else(|| self.bookmark(gap))
    }

    /// Freezes the live drawn bookmark into `self.top` before the active conversation view
    /// unmounts (e.g. while `pending_selection_view` takes over the reading surface) so
    /// `restore_position` retains the current passage after `live_rows` weak handles drop.
    pub(crate) fn snapshot_for_unmount(&mut self, history_bounds: [f32; 4], gap: bool) {
        match self.live_bookmark_fresh(history_bounds, gap) {
            Some(Bookmark::Message { id, offset }) => {
                let height = self
                    .top
                    .as_ref()
                    .filter(|(top_id, _, _)| top_id == &id)
                    .map_or(0.0, |(_, _, height)| *height);
                self.following = false;
                self.top = Some((id, offset, height));
                self.top_manual_seq = self.scroll_state.get().manual_seq;
            }
            Some(Bookmark::Latest) if !gap => {
                self.following = true;
                self.top = None;
                self.top_manual_seq = self.scroll_state.get().manual_seq;
            }
            Some(Bookmark::Latest) | None => {}
        }
    }

    pub(crate) fn note_programmatic_scroll(&self) {
        let mut cur = self.scroll_state.get();
        cur.ignore_manual_once = true;
        self.scroll_state.set(cur);
    }

    pub(super) fn note_suspend_remount(&self) {
        let mut cur = self.scroll_state.get();
        cur.ignore_remount_bottom = true;
        self.scroll_state.set(cur);
    }

    pub(super) fn at_top_settled(&self) -> bool {
        let cur = self.scroll_state.get();
        cur.seq > 0 && cur.offset <= 0.5 && !cur.pending_scroll_commit
    }

    pub(super) fn bump_manual_scroll(&self) {
        let mut cur = self.scroll_state.get();
        cur.manual_seq += 1;
        cur.ignore_remount_bottom = false;
        self.scroll_state.set(cur);
    }

    pub(crate) fn note_pending_manual_scroll(&self) {
        let mut cur = self.scroll_state.get();
        cur.manual_seq += 1;
        cur.ignore_remount_bottom = false;
        cur.pending_scroll_commit = true;
        self.scroll_state.set(cur);
    }

    pub(super) fn reset_to_latest(&mut self, min_revision: u64) {
        self.following = true;
        self.at_bottom = true;
        self.top = None;
        self.discard_passage();
        self.jump = None;
        self.jump_in_flight = None;
        self.top_manual_seq = self.scroll_state.get().manual_seq;
        self.min_record_revision = self.min_record_revision.max(min_revision);
        self.resize_anchor = None;
        self.frame_restore = None;
        self.end_wheel_gesture();
        self.note_programmatic_scroll();
    }

    pub(super) fn go_to_top(&mut self) {
        self.following = false;
        self.top = None;
        self.discard_passage();
        self.jump = None;
        self.jump_in_flight = None;
        self.resize_anchor = None;
        self.frame_restore = None;
        self.end_wheel_gesture();
        if !self.at_top_settled() {
            self.note_programmatic_scroll();
        }
    }

    pub(crate) fn hold(&mut self, message: String) {
        self.discard_passage();
        self.following = false;
        self.top = Some((message, 0.0, 0.0));
        self.jump = None;
        self.jump_in_flight = None;
        self.top_manual_seq = self.scroll_state.get().manual_seq;
        self.resize_anchor = None;
        self.frame_restore = None;
    }
    pub(super) fn settle(&mut self, attempted: &str, confirmed: Option<&str>) {
        let mut live_rows = self.live_rows.borrow_mut();
        if let Some(entry) = live_rows.remove(attempted)
            && let Some(id) = confirmed
        {
            live_rows.insert(id.into(), entry);
        }
        drop(live_rows);
        if let Some((id, offset, height)) = &self.top
            && id == attempted
        {
            self.top = confirmed.map(|id| (id.into(), *offset, *height));
        }
        if let Some(anchor) = &self.resize_anchor
            && anchor.id == attempted
        {
            self.resize_anchor = confirmed.map(|id| ResizeAnchor {
                id: id.into(),
                offset: anchor.offset,
                height: anchor.height,
                may_rescue: anchor.may_rescue,
                rescued: anchor.rescued,
                clamped: anchor.clamped,
                settling: anchor.settling,
                observed: anchor.observed,
                settle_seq: anchor.settle_seq,
                manual_seq: anchor.manual_seq,
            });
        }
    }

    pub(crate) fn bookmark(&self, gap: bool) -> Bookmark {
        if gap || !self.following {
            if let Some(anchor) = &self.resize_anchor
                && anchor.manual_seq == self.scroll_state.get().manual_seq
            {
                return Bookmark::Message {
                    id: anchor.id.clone(),
                    offset: anchor.offset,
                };
            }
            if let Some((id, offset, _)) = &self.top {
                return Bookmark::Message {
                    id: id.clone(),
                    offset: *offset,
                };
            }
        }
        Bookmark::Latest
    }

    pub(crate) fn restore(bookmark: &Bookmark, tx: &mut Tx) {
        bookmark.restore(tx);
    }
}
