use super::super::{
    Bookmark, FrameRestore, FrameRestoreTarget, Reading, ReplayDelta,
    frame_restore::replay_anchor_present,
};
use super::{
    WheelContext, commit_scroll_position, is_at_bottom, reader_has_pending_scroll,
    reader_has_sync_undo, record_manual_scroll, scroll_history_instant, try_undo_sync_for_wheel,
};
use crate::State;
use rune::Tx;

#[derive(Clone, Copy)]
struct PostProbeReplay {
    cur_seq: u64,
    obs_offset: f32,
    obs_max: f32,
    pending_scroll: bool,
    has_sync_undo: bool,
}

struct ReplayUndoState {
    undid: bool,
    anchor_valid: bool,
    undo_bookmark: Option<Bookmark>,
    pending_scroll: bool,
    has_sync_undo: bool,
}

#[derive(Clone, Copy)]
struct DirectRestoreStep {
    target: f32,
    obs_max: f32,
    delta: f32,
    moved_history: bool,
    has_sync_undo: bool,
}

pub(super) fn handle_active_frame_restore(s: &mut State, ctx: WheelContext, tx: &mut Tx) -> bool {
    let cur_seq = s.transcript_display.reading().scroll_state.get().seq;
    let is_replay = s
        .transcript_display
        .reading()
        .frame_restore
        .as_ref()
        .is_some_and(|fr| matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. }));
    if is_replay {
        handle_active_replay_wheel(s, ctx, cur_seq, tx)
    } else {
        handle_active_direct_restore_wheel(s, ctx, cur_seq, tx)
    }
}

fn handle_active_replay_wheel(s: &mut State, ctx: WheelContext, cur_seq: u64, tx: &mut Tx) -> bool {
    let (obs_offset, obs_max, post_probe) = {
        let Some(fr) = s.transcript_display.reading().frame_restore.as_ref() else {
            return true;
        };
        let post_probe = fr.handled
            && !fr.probe_live
            && matches!(
                &fr.target,
                FrameRestoreTarget::ReplayDeltas { deltas, .. } if !deltas.is_empty()
            );
        (fr.obs_offset, fr.obs_max, post_probe)
    };
    let undo_bookmark = s
        .reader
        .as_ref()
        .and_then(crate::chat::reader::Reader::sync_undo_anchor)
        .map(|(_, _, _, bookmark)| bookmark);
    let undid = try_undo_sync_for_wheel(s, ctx.ev_dy, cur_seq + 2, tx);
    let pending_scroll = reader_has_pending_scroll(s);
    let has_sync_undo = reader_has_sync_undo(s);
    if post_probe && !undid {
        return apply_post_probe_replay_wheel(
            s,
            ctx,
            PostProbeReplay {
                cur_seq,
                obs_offset,
                obs_max,
                pending_scroll,
                has_sync_undo,
            },
            tx,
        );
    }
    let anchor_valid = !undid || replay_target_anchor_valid(s);
    queue_replay_wheel_delta(
        s,
        ctx,
        cur_seq,
        ReplayUndoState {
            undid,
            anchor_valid,
            undo_bookmark,
            pending_scroll,
            has_sync_undo,
        },
        tx,
    )
}

fn replay_target_anchor_valid(s: &State) -> bool {
    s.transcript_display
        .reading()
        .frame_restore
        .as_ref()
        .is_some_and(|fr| match &fr.target {
            FrameRestoreTarget::ReplayDeltas { anchor, .. } => replay_anchor_present(s, anchor),
            _ => false,
        })
}

fn apply_post_probe_replay_wheel(
    s: &mut State,
    ctx: WheelContext,
    replay: PostProbeReplay,
    tx: &mut Tx,
) -> bool {
    let next_dest = (replay.obs_offset - ctx.ev_dy).clamp(0.0, replay.obs_max);
    let moved_history = (replay.obs_offset - next_dest).abs() > 0.5;
    let pin_bottom = {
        let reading = s.transcript_display.reading_mut();
        let Some(fr) = reading.frame_restore.as_mut() else {
            return true;
        };
        let FrameRestoreTarget::ReplayDeltas { anchor, deltas, .. } = &mut fr.target else {
            return true;
        };
        deltas.push(ReplayDelta::Vertical(ctx.ev_dy));
        let pin_bottom = matches!(anchor, Bookmark::Latest)
            && replay.obs_max > 0.5
            && next_dest >= replay.obs_max - 0.5;
        fr.obs_offset = next_dest;
        fr.obs_seq = replay.cur_seq;
        reading.resize_anchor = None;
        reading.claim_vertical_wheel_gesture(ctx.clock);
        if replay.has_sync_undo {
            reading.arm_sync_undo_gesture(ctx.clock, moved_history);
        }
        if moved_history {
            record_manual_scroll(reading, replay.pending_scroll, false);
            reading.note_programmatic_scroll();
        }
        pin_bottom
    };
    let at_bottom = pin_bottom || is_at_bottom(next_dest, replay.obs_max);
    commit_scroll_position(s, at_bottom);
    if pin_bottom {
        Reading::restore(&Bookmark::Latest, tx);
    } else {
        tx.instant();
        tx.scroll_to_y("history", next_dest);
    }
    true
}

fn queue_replay_wheel_delta(
    s: &mut State,
    ctx: WheelContext,
    cur_seq: u64,
    undo: ReplayUndoState,
    tx: &mut Tx,
) -> bool {
    let restore_now = {
        let reading = s.transcript_display.reading_mut();
        let Some(fr) = reading.frame_restore.as_mut() else {
            return true;
        };
        let FrameRestoreTarget::ReplayDeltas {
            anchor,
            deltas,
            restored_anchor,
            anchor_retargeted,
            content_clamped_retried,
        } = &mut fr.target
        else {
            return true;
        };
        if undo.undid {
            if (deltas.is_empty() || !undo.anchor_valid)
                && let Some(bookmark) = undo.undo_bookmark
            {
                *anchor = bookmark;
            }
            *restored_anchor = false;
            *anchor_retargeted = false;
            *content_clamped_retried = false;
        }
        let skip_bottom_noop = !undo.undid
            && deltas.is_empty()
            && matches!(anchor, Bookmark::Latest)
            && ctx.ev_dy < 0.0;
        if skip_bottom_noop {
            reading.claim_vertical_wheel_gesture(ctx.clock);
            if undo.has_sync_undo {
                reading.arm_sync_undo_gesture(ctx.clock, false);
            }
            return true;
        }
        deltas.push(ReplayDelta::Vertical(ctx.ev_dy));
        let restore_now = if !*restored_anchor {
            *restored_anchor = true;
            *anchor_retargeted = false;
            *content_clamped_retried = false;
            Some(anchor.clone())
        } else {
            None
        };
        if restore_now.is_some() {
            let cur = reading.scroll_state.get();
            reading.frame_restore_epoch += 1;
            reset_replay_probe_metadata(
                fr,
                reading.frame_restore_epoch,
                cur_seq,
                cur.last_direct_seq,
                reading.queue_layout_seq,
                reading.content_layout_seq,
            );
        }
        fr.post_probe = None;
        fr.probe_live = true;
        fr.handled = false;
        fr.checked.set(Some(Some(0.0)));
        reading.resize_anchor = None;
        reading.claim_vertical_wheel_gesture(ctx.clock);
        if undo.has_sync_undo {
            reading.arm_sync_undo_gesture(ctx.clock, true);
        }
        record_manual_scroll(reading, undo.pending_scroll, undo.undid);
        restore_now
    };
    s.revision += 1;
    if let Some(anchor) = restore_now {
        tx.instant();
        Reading::restore(&anchor, tx);
    }
    true
}

fn reset_replay_probe_metadata(
    fr: &mut FrameRestore,
    epoch: u64,
    obs_seq: u64,
    direct_seq: u64,
    queue_layout_seq: u64,
    content_layout_seq: u64,
) {
    fr.epoch = epoch;
    fr.obs_seq = obs_seq;
    fr.direct_seq = direct_seq;
    fr.queue_layout_seq = queue_layout_seq;
    fr.content_layout_seq = content_layout_seq;
    fr.probe_ready = None;
    fr.input_poll_clock = None;
    fr.defer_for_input_clock = None;
    fr.superseded_by_key = false;
    fr.had_press_defer = false;
    fr.diagonal_fallback_base_offset = None;
}

fn handle_active_direct_restore_wheel(
    s: &mut State,
    ctx: WheelContext,
    cur_seq: u64,
    tx: &mut Tx,
) -> bool {
    let (obs_max, target, delta, is_from_bottom) = {
        let reading = s.transcript_display.reading_mut();
        let Some(fr) = reading.frame_restore.as_mut() else {
            return false;
        };
        fr.obs_seq = cur_seq;
        let obs_max = fr.obs_max;
        let target = (fr.obs_offset - ctx.ev_dy).clamp(0.0, obs_max);
        let delta = fr.obs_offset - target;
        let is_from_bottom = matches!(fr.target, FrameRestoreTarget::FromBottom);
        (obs_max, target, delta, is_from_bottom)
    };
    let moved_history = delta.abs() > 0.5;
    let has_sync_undo = reader_has_sync_undo(s);
    if !moved_history && is_from_bottom {
        let keep_gesture = !ctx.ended && ctx.vertical_locked;
        let reading = s.transcript_display.reading_mut();
        if has_sync_undo {
            reading.arm_sync_undo_gesture(ctx.clock, false);
        } else if keep_gesture {
            reading.claim_vertical_wheel_gesture(ctx.clock);
        }
        return has_sync_undo || keep_gesture;
    }
    if moved_history && try_undo_sync_for_wheel(s, ctx.ev_dy, cur_seq + 1, tx) {
        apply_direct_restore_undo(s, ctx.clock, target, obs_max, tx);
        return true;
    }
    apply_direct_restore_scroll(
        s,
        ctx,
        DirectRestoreStep {
            target,
            obs_max,
            delta,
            moved_history,
            has_sync_undo,
        },
        tx,
    )
}

fn apply_direct_restore_undo(s: &mut State, clock: f64, target: f32, obs_max: f32, tx: &mut Tx) {
    {
        let reading = s.transcript_display.reading_mut();
        reading.claim_vertical_wheel_gesture(clock);
        if let Some(fr) = reading.frame_restore.as_mut() {
            fr.target = FrameRestoreTarget::Offset;
            fr.obs_offset = target;
            fr.handled = true;
            fr.checked.set(Some(None));
        }
        reading.resize_anchor = None;
        reading.bump_manual_scroll();
    }
    commit_scroll_position(s, is_at_bottom(target, obs_max));
    scroll_history_instant(tx, None, target);
}

fn apply_direct_restore_scroll(
    s: &mut State,
    ctx: WheelContext,
    step: DirectRestoreStep,
    tx: &mut Tx,
) -> bool {
    let pending_scroll = reader_has_pending_scroll(s);
    let handled = step.moved_history || step.has_sync_undo || (!ctx.ended && ctx.vertical_locked);
    let (from_bottom, anchor) = {
        let reading = s.transcript_display.reading_mut();
        if handled {
            reading.claim_vertical_wheel_gesture(ctx.clock);
        }
        if step.has_sync_undo {
            reading.arm_sync_undo_gesture(ctx.clock, step.moved_history);
        }
        let Some(fr) = reading.frame_restore.as_mut() else {
            return handled;
        };
        fr.obs_offset = step.target;
        if matches!(fr.target, FrameRestoreTarget::FromBottom) {
            fr.probe_live = true;
            fr.handled = false;
            fr.checked.set(Some(Some(step.target)));
            reading.resize_anchor = None;
            record_manual_scroll(reading, pending_scroll, false);
            (true, None)
        } else {
            fr.handled = true;
            let anchor = match &mut fr.target {
                FrameRestoreTarget::Anchor(id, anchor_offset) => {
                    *anchor_offset += step.delta;
                    Some((id.clone(), *anchor_offset))
                }
                FrameRestoreTarget::ReplayDeltas { .. }
                | FrameRestoreTarget::Offset
                | FrameRestoreTarget::FromBottom => None,
            };
            reading.resize_anchor = None;
            if step.moved_history {
                record_manual_scroll(reading, pending_scroll, false);
            }
            (false, anchor)
        }
    };
    if from_bottom {
        s.revision += 1;
        return true;
    }
    commit_scroll_position(s, is_at_bottom(step.target, step.obs_max));
    scroll_history_instant(tx, anchor, step.target);
    handled
}
