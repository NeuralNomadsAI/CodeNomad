use super::{FrameRestoreTarget, InnerScrollRegion, Reading, ReplayDelta, ScrollObserved};
use crate::State;
use rune::Tx;
use std::rc::Rc;

mod active_restore;
mod sync_undo;

#[derive(Clone, Copy)]
struct WheelContext {
    dx: f32,
    dy: f32,
    ev_dy: f32,
    ev_x: f32,
    ev_y: f32,
    ended: bool,
    clock: f64,
    vertical_locked: bool,
}

pub(super) fn effective_wheel_delta_for(
    ev: &rune::WheelEvent,
    shift_turns_wheel: bool,
) -> (f32, f32) {
    if ev.mods.shift
        && !ev.mods.ctrl
        && ev.dx == 0.0
        && ev.dy != 0.0
        && (shift_turns_wheel || !ev.precise)
    {
        (ev.dy, 0.0)
    } else {
        (ev.dx, ev.dy)
    }
}

pub(crate) fn effective_wheel_delta(ev: &rune::WheelEvent) -> (f32, f32) {
    const SHIFT_TURNS_WHEEL: bool = !cfg!(target_os = "macos");
    effective_wheel_delta_for(ev, SHIFT_TURNS_WHEEL)
}

pub(super) fn handle_reading_wheel(
    s: &mut State,
    wheel_scope: &Rc<()>,
    ev: &rune::WheelEvent,
    (inner_can_x, inner_can_y): (bool, bool),
    tx: &mut Tx,
) -> bool {
    let clock = tx.clock();
    if !wheel_event_eligible(s, wheel_scope, ev, clock) {
        return false;
    }
    let (dx, dy) = effective_wheel_delta(ev);
    let ctx = WheelContext {
        dx,
        dy,
        ev_dy: ev.dy,
        ev_x: ev.x,
        ev_y: ev.y,
        ended: ev.phase == rune_theme_codenomad::timeline::GesturePhase::Ended,
        clock,
        vertical_locked: s
            .transcript_display
            .reading()
            .vertical_wheel_gesture_claimed(clock),
    };
    let has_sync_undo_now = reader_has_sync_undo(s);
    let active_frame_restore = has_active_frame_restore(s, clock);

    if ctx.dy.abs() <= 0.001 {
        return handle_negligible_vertical_wheel(s, ctx, has_sync_undo_now, active_frame_restore);
    }
    if !ctx.vertical_locked && ctx.dx.abs() > ctx.dy.abs() {
        if active_frame_restore {
            record_diagonal_wheel_probe(s, wheel_scope, ctx, inner_can_x || inner_can_y, tx);
        }
        return false;
    }
    let fresh_or_unphased = ev.phase != rune_theme_codenomad::timeline::GesturePhase::Moved;
    if inner_can_y && (!ctx.vertical_locked || fresh_or_unphased) {
        return false;
    }
    if active_frame_restore {
        return active_restore::handle_active_frame_restore(s, ctx, tx);
    }
    let cur = s.transcript_display.reading().scroll_state.get();
    if let Some((saved_seq, _saved_offset, _saved_max, bookmark)) = s
        .reader
        .as_ref()
        .and_then(crate::chat::reader::Reader::sync_undo_anchor)
    {
        return sync_undo::handle_sync_undo_wheel(s, ctx, cur, saved_seq, bookmark, tx);
    }
    handle_plain_wheel_scroll(s, cur, ctx.ev_dy);
    false
}

fn wheel_event_eligible(
    s: &State,
    wheel_scope: &Rc<()>,
    ev: &rune::WheelEvent,
    clock: f64,
) -> bool {
    if s.screen.is_launcher() || !ev.dy.is_finite() || !ev.dx.is_finite() {
        return false;
    }
    let reading = s.transcript_display.reading();
    reading.same_scope(wheel_scope)
        && reading.paging_key_clock != Some(clock)
        && !reading
            .frame_restore
            .as_ref()
            .is_some_and(|fr| fr.superseded_by_key)
}

fn has_active_frame_restore(s: &State, clock: f64) -> bool {
    let reading = s.transcript_display.reading();
    reading
        .frame_restore
        .as_ref()
        .is_some_and(|fr| reading.frame_restore_matches(fr, clock))
}

fn reader_has_sync_undo(s: &State) -> bool {
    s.reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_sync_undo)
}

fn reader_has_pending_scroll(s: &State) -> bool {
    s.reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_pending_scroll)
}

fn try_undo_sync_for_wheel(s: &mut State, ev_dy: f32, min_seq: u64, tx: &mut Tx) -> bool {
    let wants_older = ev_dy > 0.0;
    let wants_newer = ev_dy < 0.0;
    s.reader
        .as_ref()
        .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
        && crate::chat::reader::undo_sync_for_manual_scroll(s, min_seq, tx)
}

fn is_at_bottom(offset: f32, max: f32) -> bool {
    max <= 0.5 || offset >= max - 0.5
}

fn record_manual_scroll(reading: &Reading, pending_scroll: bool, immediate: bool) {
    if immediate || !pending_scroll {
        reading.bump_manual_scroll();
    } else {
        reading.note_pending_manual_scroll();
    }
}

fn commit_scroll_position(s: &mut State, at_bottom: bool) {
    s.revision += 1;
    let revision = s.revision;
    let reading = s.transcript_display.reading_mut();
    reading.at_bottom = at_bottom;
    reading.following = at_bottom;
    reading.advance_row_guard(revision);
}

fn scroll_history_instant(tx: &mut Tx, anchor: Option<(String, f32)>, target_y: f32) {
    tx.instant();
    if let Some((id, anchor_offset)) = anchor {
        tx.scroll_key_to(id, anchor_offset);
    } else {
        tx.scroll_to_y("history", target_y);
    }
}

fn handle_negligible_vertical_wheel(
    s: &mut State,
    ctx: WheelContext,
    has_sync_undo: bool,
    active_frame_restore: bool,
) -> bool {
    if ctx.ended || !ctx.vertical_locked || !(has_sync_undo || active_frame_restore) {
        return false;
    }
    let reading = s.transcript_display.reading_mut();
    reading.claim_vertical_wheel_gesture(ctx.clock);
    if has_sync_undo {
        reading.arm_sync_undo_gesture(ctx.clock, false);
    }
    true
}

fn record_diagonal_wheel_probe(
    s: &mut State,
    wheel_scope: &Rc<()>,
    ctx: WheelContext,
    inner_can_consume: bool,
    tx: &mut Tx,
) {
    let cur_offset = s.transcript_display.reading().scroll_state.get().offset;
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    let Some(token) = queue_diagonal_delta(s.transcript_display.reading_mut(), cur_offset, ctx, tx)
    else {
        return;
    };
    if !(history_bounds[2] > 0.0 && history_bounds[3] > 0.0) {
        return;
    }
    let scope = wheel_scope.clone();
    let (dx, dy) = (ctx.dx, ctx.dy);
    tx.element_at_in(
        "history",
        history_bounds[0] + ctx.ev_x,
        history_bounds[1] + ctx.ev_y,
        move |s: &mut State, picked, tx| {
            let over_inner_scroller = inner_can_consume
                || picked.as_ref().is_some_and(|p| {
                    p.data::<InnerScrollRegion>().is_some_and(|r| {
                        let (cx, cy) = r.can_scroll(dx, dy);
                        cx || cy
                    }) || p.path().split('/').any(|seg| seg == "scroll")
                });
            if !over_inner_scroller {
                confirm_diagonal_wheel_probe(s, &scope, token);
            }
            tx.live_only();
        },
    );
}

fn queue_diagonal_delta(
    reading: &mut Reading,
    cur_offset: f32,
    ctx: WheelContext,
    tx: &mut Tx,
) -> Option<u64> {
    let fr = reading.frame_restore.as_mut()?;
    if fr.handled || !fr.probe_live {
        return None;
    }
    let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &mut fr.target else {
        return None;
    };
    if fr.diagonal_fallback_base_offset.is_none() {
        fr.diagonal_fallback_base_offset = Some(cur_offset);
    }
    reading.diagonal_token = reading.diagonal_token.wrapping_add(1);
    let token = reading.diagonal_token;
    deltas.push(ReplayDelta::Diagonal {
        dy: ctx.dy,
        confirmed: false,
        token,
    });
    fr.defer_for_input_clock = Some(ctx.clock);
    tx.wake_after(std::time::Duration::ZERO);
    Some(token)
}

fn confirm_diagonal_wheel_probe(s: &mut State, scope: &Rc<()>, token: u64) {
    if s.screen.is_launcher() || !s.transcript_display.reading().same_scope(scope) {
        return;
    }
    let Some(fr) = s.transcript_display.reading_mut().frame_restore.as_mut() else {
        return;
    };
    if fr.handled || !fr.probe_live {
        return;
    }
    let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &mut fr.target else {
        return;
    };
    if let Some(ReplayDelta::Diagonal { confirmed, .. }) = deltas
        .iter_mut()
        .find(|d| matches!(d, ReplayDelta::Diagonal { token: t, .. } if *t == token))
    {
        *confirmed = true;
    }
}

fn handle_plain_wheel_scroll(s: &mut State, cur: ScrollObserved, ev_dy: f32) {
    if cur.seq == 0 {
        return;
    }
    let target = (cur.offset - ev_dy).clamp(0.0, cur.max);
    let moved = (target - cur.offset).abs() > 0.5;
    if !moved && !(ev_dy < 0.0 && cur.at_bottom()) {
        return;
    }
    let reading = s.transcript_display.reading_mut();
    if moved {
        reading.note_pending_manual_scroll();
    }
    reading.resize_anchor = None;
    reading.frame_restore = None;
}
