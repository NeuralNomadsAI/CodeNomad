use super::super::{
    Bookmark, FrameRestore, FrameRestoreTarget, Reading, ReplayDelta, ScrollObserved,
};
use super::{
    WheelContext, commit_scroll_position, is_at_bottom, reader_has_pending_scroll,
    record_manual_scroll, scroll_history_instant, try_undo_sync_for_wheel,
};
use crate::State;
use rune::Tx;
use std::cell::Cell;

pub(super) fn handle_sync_undo_wheel(
    s: &mut State,
    ctx: WheelContext,
    cur: ScrollObserved,
    saved_seq: u64,
    bookmark: Bookmark,
    tx: &mut Tx,
) -> bool {
    let pending_scroll = reader_has_pending_scroll(s);
    if cur.seq > 0 && cur.seq == saved_seq {
        handle_sync_undo_same_layout(s, ctx, cur, bookmark, pending_scroll, tx)
    } else {
        handle_sync_undo_trimmed_layout(s, ctx, cur, bookmark, pending_scroll, tx)
    }
}

fn handle_sync_undo_same_layout(
    s: &mut State,
    ctx: WheelContext,
    cur: ScrollObserved,
    bookmark: Bookmark,
    pending_scroll: bool,
    tx: &mut Tx,
) -> bool {
    let target = (cur.offset - ctx.ev_dy).clamp(0.0, cur.max);
    let delta = cur.offset - target;
    let moved_history = delta.abs() > 0.5;
    if !moved_history {
        // Claim the gesture while sync_undo is armed so a later reversal in the same
        // vertical gesture still enters handle_reading_wheel instead of Rune's scroller.
        s.transcript_display
            .reading_mut()
            .arm_sync_undo_gesture(ctx.clock, false);
        return true;
    }
    let undid = try_undo_sync_for_wheel(s, ctx.ev_dy, cur.seq + 1, tx);
    let (fr_target, scroll_anchor) = same_layout_restore_target(undid, bookmark, delta);
    let from_bottom = matches!(fr_target, FrameRestoreTarget::FromBottom);
    {
        let reading = s.transcript_display.reading_mut();
        reading.claim_vertical_wheel_gesture(ctx.clock);
        if !undid {
            reading.arm_sync_undo_gesture(ctx.clock, true);
        }
        install_frame_restore(reading, cur, target, cur.max, fr_target, from_bottom);
        reading.resize_anchor = None;
        record_manual_scroll(reading, pending_scroll, undid);
    }
    if from_bottom {
        s.revision += 1;
        return true;
    }
    commit_scroll_position(s, is_at_bottom(target, cur.max));
    scroll_history_instant(tx, scroll_anchor, target);
    true
}

fn same_layout_restore_target(
    undid: bool,
    bookmark: Bookmark,
    delta: f32,
) -> (FrameRestoreTarget, Option<(String, f32)>) {
    if undid {
        return (FrameRestoreTarget::Offset, None);
    }
    match bookmark {
        Bookmark::Message { id, offset } => {
            let next_offset = offset + delta;
            (
                FrameRestoreTarget::Anchor(id.clone(), next_offset),
                Some((id, next_offset)),
            )
        }
        Bookmark::Latest => (FrameRestoreTarget::FromBottom, None),
    }
}

fn handle_sync_undo_trimmed_layout(
    s: &mut State,
    ctx: WheelContext,
    cur: ScrollObserved,
    bookmark: Bookmark,
    pending_scroll: bool,
    tx: &mut Tx,
) -> bool {
    // The trimmed page has already laid out (cur.seq != saved_seq), so cur.offset/cur.max are
    // in the trimmed coordinate space. Restore the pre-sync anchor (or the live scrolled row
    // from an earlier frame of this same gesture) and replay wheel deltas against the real
    // laid-out extent so clamping and reversals match Rune's scroller.
    let anchor = resolve_trimmed_sync_undo_anchor(s, bookmark);
    let undid = try_undo_sync_for_wheel(s, ctx.ev_dy, cur.seq + 2, tx);
    let skip_bottom_noop = !undid && matches!(anchor, Bookmark::Latest) && ctx.ev_dy < 0.0;
    if skip_bottom_noop {
        let reading = s.transcript_display.reading_mut();
        reading.arm_sync_undo_gesture(ctx.clock, false);
        install_frame_restore(
            reading,
            cur,
            0.0,
            0.0,
            FrameRestoreTarget::ReplayDeltas {
                anchor,
                deltas: Vec::new(),
                restored_anchor: false,
                anchor_retargeted: false,
                content_clamped_retried: false,
            },
            false,
        );
        return true;
    }
    {
        let reading = s.transcript_display.reading_mut();
        reading.claim_vertical_wheel_gesture(ctx.clock);
        if !undid {
            reading.arm_sync_undo_gesture(ctx.clock, true);
        }
        install_frame_restore(
            reading,
            cur,
            0.0,
            0.0,
            FrameRestoreTarget::ReplayDeltas {
                anchor: anchor.clone(),
                deltas: vec![ReplayDelta::Vertical(ctx.ev_dy)],
                restored_anchor: true,
                anchor_retargeted: false,
                content_clamped_retried: false,
            },
            true,
        );
        reading.resize_anchor = None;
        record_manual_scroll(reading, pending_scroll, undid);
    }
    s.revision += 1;
    tx.instant();
    Reading::restore(&anchor, tx);
    true
}

fn resolve_trimmed_sync_undo_anchor(s: &State, bookmark: Bookmark) -> Bookmark {
    if !s.transcript_display.reading().sync_undo_gesture_moved {
        return bookmark;
    }
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let cached_gap = s.history_detached
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_gap);
    s.transcript_display
        .reading()
        .live_bookmark_fresh(history_bounds, cached_gap)
        .filter(|live| live_bookmark_valid_for_sync_undo(s, live))
        .unwrap_or(bookmark)
}

fn live_bookmark_valid_for_sync_undo(s: &State, live: &Bookmark) -> bool {
    let Some(reader) = s.reader.as_ref() else {
        return false;
    };
    match live {
        Bookmark::Latest => !reader.can_undo_sync(false, true),
        Bookmark::Message { id, .. } => {
            reader.sync_undo_contains(id, s.transcript_display.queue.items())
        }
    }
}

fn install_frame_restore(
    reading: &mut Reading,
    cur: ScrollObserved,
    obs_offset: f32,
    obs_max: f32,
    target: FrameRestoreTarget,
    probe_live: bool,
) {
    reading.frame_restore_epoch += 1;
    let checked = if probe_live {
        Some(Some(obs_offset))
    } else {
        Some(None)
    };
    reading.frame_restore = Some(FrameRestore {
        epoch: reading.frame_restore_epoch,
        obs_offset,
        obs_max,
        obs_rows_height: reading.rows_bounds.get()[3],
        obs_seq: cur.seq,
        direct_seq: cur.last_direct_seq,
        queue_layout_seq: reading.queue_layout_seq,
        content_layout_seq: reading.content_layout_seq,
        target,
        probe_live,
        probe_ready: None,
        input_poll_clock: None,
        defer_for_input_clock: None,
        superseded_by_key: false,
        had_press_defer: false,
        diagonal_fallback_base_offset: None,
        handled: !probe_live,
        post_probe: None,
        checked: Cell::new(checked),
    });
}
