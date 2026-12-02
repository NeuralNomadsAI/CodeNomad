use super::{
    Bookmark, FrameRestore, FrameRestoreTarget, InnerScrollRegion, Reading, ReplayDelta,
    frame_restore::replay_anchor_present,
};
use crate::State;
use rune::Tx;
use std::{cell::Cell, rc::Rc};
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
    if s.screen.is_launcher()
        || !s.transcript_display.reading().same_scope(&wheel_scope)
        || !ev.dy.is_finite()
        || !ev.dx.is_finite()
    {
        return false;
    }
    let (dx, dy) = effective_wheel_delta(ev);
    let ended = ev.phase == rune_theme_codenomad::timeline::GesturePhase::Ended;
    let clock = tx.clock();
    if s.transcript_display.reading().paging_key_clock == Some(clock)
        || s.transcript_display
            .reading()
            .frame_restore
            .as_ref()
            .is_some_and(|fr| fr.superseded_by_key)
    {
        return false;
    }
    let vertical_locked = s
        .transcript_display
        .reading()
        .vertical_wheel_gesture_claimed(clock);
    let has_sync_undo_now = s
        .reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_sync_undo);
    let active_frame_restore = s
        .transcript_display
        .reading()
        .frame_restore
        .as_ref()
        .is_some_and(|fr| {
            s.transcript_display
                .reading()
                .frame_restore_matches(fr, clock)
        });
    if dy.abs() <= 0.001 {
        if !ended && vertical_locked && (has_sync_undo_now || active_frame_restore) {
            let reading = s.transcript_display.reading_mut();
            reading.claim_vertical_wheel_gesture(clock);
            if has_sync_undo_now {
                reading.arm_sync_undo_gesture(clock, false);
            }
            return true;
        }
        return false;
    }
    if !vertical_locked && dx.abs() > dy.abs() {
        if active_frame_restore {
            let cur_offset = s.transcript_display.reading().scroll_state.get().offset;
            let history_bounds = s.tool_diff_preferences.history_bounds.get();
            let reading = s.transcript_display.reading_mut();
            let pick_token = if let Some(fr) = reading.frame_restore.as_mut()
                && !fr.handled
                && fr.probe_live
                && let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &mut fr.target
            {
                if fr.diagonal_fallback_base_offset.is_none() {
                    fr.diagonal_fallback_base_offset = Some(cur_offset);
                }
                reading.diagonal_token = reading.diagonal_token.wrapping_add(1);
                let token = reading.diagonal_token;
                deltas.push(ReplayDelta::Diagonal {
                    dy,
                    confirmed: false,
                    token,
                });
                fr.defer_for_input_clock = Some(clock);
                tx.wake_after(std::time::Duration::ZERO);
                Some(token)
            } else {
                None
            };
            if let Some(token) = pick_token
                && history_bounds[2] > 0.0
                && history_bounds[3] > 0.0
            {
                let scope = wheel_scope.clone();
                let inner_can_consume = inner_can_x || inner_can_y;
                tx.element_at_in(
                    "history",
                    history_bounds[0] + ev.x,
                    history_bounds[1] + ev.y,
                    move |s: &mut State, picked, tx| {
                        let over_inner_scroller = inner_can_consume
                            || picked.as_ref().is_some_and(|p| {
                                p.data::<InnerScrollRegion>().is_some_and(|r| {
                                    let (cx, cy) = r.can_scroll(dx, dy);
                                    cx || cy
                                }) || p.path().split('/').any(|seg| seg == "scroll")
                            });
                        if !over_inner_scroller
                            && !s.screen.is_launcher()
                            && s.transcript_display.reading().same_scope(&scope)
                            && let Some(fr) =
                                s.transcript_display.reading_mut().frame_restore.as_mut()
                            && !fr.handled
                            && fr.probe_live
                            && let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &mut fr.target
                            && let Some(ReplayDelta::Diagonal { confirmed, .. }) =
                                deltas.iter_mut().find(|d| {
                                    matches!(d, ReplayDelta::Diagonal { token: t, .. } if *t == token)
                                })
                        {
                            *confirmed = true;
                        }
                        tx.live_only();
                    },
                );
            }
        }
        return false;
    }
    let fresh_or_unphased = ev.phase != rune_theme_codenomad::timeline::GesturePhase::Moved;
    if inner_can_y && (!vertical_locked || fresh_or_unphased) {
        return false;
    }
    if active_frame_restore {
        let cur_seq = s.transcript_display.reading().scroll_state.get().seq;
        let is_replay = s
            .transcript_display
            .reading()
            .frame_restore
            .as_ref()
            .is_some_and(|fr| matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. }));
        if is_replay {
            let (obs_offset, obs_max, post_probe) = {
                let fr = s
                    .transcript_display
                    .reading()
                    .frame_restore
                    .as_ref()
                    .unwrap();
                let post_probe = fr.handled
                    && !fr.probe_live
                    && matches!(
                        &fr.target,
                        FrameRestoreTarget::ReplayDeltas { deltas, .. } if !deltas.is_empty()
                    );
                (fr.obs_offset, fr.obs_max, post_probe)
            };
            let wants_older = ev.dy > 0.0;
            let wants_newer = ev.dy < 0.0;
            let undo_bookmark = s
                .reader
                .as_ref()
                .and_then(crate::chat::reader::Reader::sync_undo_anchor)
                .map(|(_, _, _, bookmark)| bookmark);
            let undid = s
                .reader
                .as_ref()
                .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
                && crate::chat::reader::undo_sync_for_manual_scroll(s, cur_seq + 2, tx);
            let pending_scroll = s
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::has_pending_scroll);
            let has_sync_undo = s
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::has_sync_undo);
            let anchor_valid = if undid {
                s.transcript_display
                    .reading()
                    .frame_restore
                    .as_ref()
                    .is_some_and(|fr| match &fr.target {
                        FrameRestoreTarget::ReplayDeltas { anchor, .. } => {
                            replay_anchor_present(s, anchor)
                        }
                        _ => false,
                    })
            } else {
                true
            };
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
            if undid {
                if (deltas.is_empty() || !anchor_valid)
                    && let Some(bookmark) = undo_bookmark
                {
                    *anchor = bookmark;
                }
                *restored_anchor = false;
                *anchor_retargeted = false;
                *content_clamped_retried = false;
            }
            if post_probe && !undid {
                deltas.push(ReplayDelta::Vertical(ev.dy));
                let next_dest = (obs_offset - ev.dy).clamp(0.0, obs_max);
                let moved_history = (obs_offset - next_dest).abs() > 0.5;
                let pin_bottom = matches!(anchor, Bookmark::Latest)
                    && obs_max > 0.5
                    && next_dest >= obs_max - 0.5;
                fr.obs_offset = next_dest;
                fr.obs_seq = cur_seq;
                reading.resize_anchor = None;
                reading.claim_vertical_wheel_gesture(clock);
                if has_sync_undo {
                    reading.arm_sync_undo_gesture(clock, moved_history);
                }
                if moved_history {
                    if pending_scroll {
                        reading.note_pending_manual_scroll();
                    } else {
                        reading.bump_manual_scroll();
                    }
                    reading.note_programmatic_scroll();
                }
                let at_bottom = pin_bottom || obs_max <= 0.5 || next_dest >= obs_max - 0.5;
                reading.at_bottom = at_bottom;
                reading.following = at_bottom;
                s.revision += 1;
                s.transcript_display
                    .reading_mut()
                    .advance_row_guard(s.revision);
                if pin_bottom {
                    Reading::restore(&Bookmark::Latest, tx);
                } else {
                    tx.instant();
                    tx.scroll_to_y("history", next_dest);
                }
                return true;
            }
            let skip_bottom_noop =
                !undid && deltas.is_empty() && matches!(anchor, Bookmark::Latest) && ev.dy < 0.0;
            if skip_bottom_noop {
                reading.claim_vertical_wheel_gesture(clock);
                if has_sync_undo {
                    reading.arm_sync_undo_gesture(clock, false);
                }
                return true;
            }
            deltas.push(ReplayDelta::Vertical(ev.dy));
            let restore_now = if !*restored_anchor {
                *restored_anchor = true;
                *anchor_retargeted = false;
                Some(anchor.clone())
            } else {
                None
            };
            if restore_now.is_some() {
                let cur = reading.scroll_state.get();
                reading.frame_restore_epoch += 1;
                fr.epoch = reading.frame_restore_epoch;
                fr.obs_seq = cur_seq;
                fr.direct_seq = cur.last_direct_seq;
                fr.queue_layout_seq = reading.queue_layout_seq;
                fr.content_layout_seq = reading.content_layout_seq;
                fr.probe_ready = None;
                fr.input_poll_clock = None;
                fr.defer_for_input_clock = None;
                fr.superseded_by_key = false;
                fr.had_press_defer = false;
                fr.diagonal_fallback_base_offset = None;
                *content_clamped_retried = false;
            }
            fr.post_probe = None;
            fr.probe_live = true;
            fr.handled = false;
            fr.checked.set(Some(Some(0.0)));
            reading.resize_anchor = None;
            reading.claim_vertical_wheel_gesture(clock);
            if has_sync_undo {
                reading.arm_sync_undo_gesture(clock, true);
            }
            if undid || !pending_scroll {
                reading.bump_manual_scroll();
            } else {
                reading.note_pending_manual_scroll();
            }
            s.revision += 1;
            if let Some(anchor) = restore_now {
                tx.instant();
                Reading::restore(&anchor, tx);
            }
            return true;
        }
        let reading = s.transcript_display.reading_mut();
        let fr = reading.frame_restore.as_mut().unwrap();
        fr.obs_seq = cur_seq;
        let obs_max = fr.obs_max;
        let obs_seq = fr.obs_seq;
        let target = (fr.obs_offset - ev.dy).clamp(0.0, obs_max);
        let delta = fr.obs_offset - target;
        let moved_history = delta.abs() > 0.5;
        let has_sync_undo = s
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_sync_undo);
        if !moved_history && matches!(fr.target, FrameRestoreTarget::FromBottom) {
            if has_sync_undo {
                s.transcript_display
                    .reading_mut()
                    .arm_sync_undo_gesture(clock, false);
            } else if !ended && vertical_locked {
                s.transcript_display
                    .reading_mut()
                    .claim_vertical_wheel_gesture(clock);
            }
            return has_sync_undo || (!ended && vertical_locked);
        }
        let wants_older = ev.dy > 0.0;
        let wants_newer = ev.dy < 0.0;
        if moved_history
            && s.reader
                .as_ref()
                .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
            && crate::chat::reader::undo_sync_for_manual_scroll(s, obs_seq + 1, tx)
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
            let at_bottom = obs_max <= 0.5 || target >= obs_max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            s.transcript_display
                .reading_mut()
                .advance_row_guard(s.revision);
            tx.instant();
            tx.scroll_to_y("history", target);
            return true;
        }
        let pending_scroll = s
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_pending_scroll);
        let reading = s.transcript_display.reading_mut();
        if moved_history || has_sync_undo || (!ended && vertical_locked) {
            reading.claim_vertical_wheel_gesture(clock);
        }
        if has_sync_undo {
            reading.arm_sync_undo_gesture(clock, moved_history);
        }
        let fr = reading.frame_restore.as_mut().unwrap();
        fr.obs_offset = target;
        if matches!(fr.target, FrameRestoreTarget::FromBottom) {
            fr.probe_live = true;
            fr.handled = false;
            fr.checked.set(Some(Some(target)));
            reading.resize_anchor = None;
            if pending_scroll {
                reading.note_pending_manual_scroll();
            } else {
                reading.bump_manual_scroll();
            }
            s.revision += 1;
            return true;
        }
        fr.handled = true;
        let anchor = match &mut fr.target {
            FrameRestoreTarget::Anchor(id, anchor_offset) => {
                *anchor_offset += delta;
                Some((id.clone(), *anchor_offset))
            }
            FrameRestoreTarget::ReplayDeltas { .. }
            | FrameRestoreTarget::Offset
            | FrameRestoreTarget::FromBottom => None,
        };
        reading.resize_anchor = None;
        if moved_history {
            if pending_scroll {
                reading.note_pending_manual_scroll();
            } else {
                reading.bump_manual_scroll();
            }
        }
        let at_bottom = obs_max <= 0.5 || target >= obs_max - 0.5;
        reading.at_bottom = at_bottom;
        reading.following = at_bottom;
        s.revision += 1;
        s.transcript_display
            .reading_mut()
            .advance_row_guard(s.revision);
        tx.instant();
        if let Some((id, anchor_offset)) = anchor {
            tx.scroll_key_to(id, anchor_offset);
        } else {
            tx.scroll_to_y("history", target);
        }
        return moved_history || has_sync_undo || (!ended && vertical_locked);
    }
    let cur = s.transcript_display.reading().scroll_state.get();
    if let Some((saved_seq, _saved_offset, _saved_max, bookmark)) = s
        .reader
        .as_ref()
        .and_then(crate::chat::reader::Reader::sync_undo_anchor)
    {
        let pending_scroll = s
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_pending_scroll);
        let wants_older = ev.dy > 0.0;
        let wants_newer = ev.dy < 0.0;
        if cur.seq > 0 && cur.seq == saved_seq {
            let target = (cur.offset - ev.dy).clamp(0.0, cur.max);
            let delta = cur.offset - target;
            let moved_history = delta.abs() > 0.5;
            if !moved_history {
                // Claim the gesture while sync_undo is armed so a later reversal in the same
                // vertical gesture still enters handle_reading_wheel instead of Rune's scroller.
                s.transcript_display
                    .reading_mut()
                    .arm_sync_undo_gesture(tx.clock(), false);
                return true;
            }
            let undid = s
                .reader
                .as_ref()
                .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
                && crate::chat::reader::undo_sync_for_manual_scroll(s, cur.seq + 1, tx);
            let (fr_target, scroll_anchor) = if undid {
                (FrameRestoreTarget::Offset, None)
            } else {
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
            };
            let reading = s.transcript_display.reading_mut();
            reading.claim_vertical_wheel_gesture(clock);
            if !undid {
                reading.arm_sync_undo_gesture(clock, true);
            }
            reading.frame_restore_epoch += 1;
            let from_bottom = matches!(fr_target, FrameRestoreTarget::FromBottom);
            reading.frame_restore = Some(FrameRestore {
                epoch: reading.frame_restore_epoch,
                obs_offset: target,
                obs_max: cur.max,
                obs_seq: cur.seq,
                direct_seq: cur.last_direct_seq,
                queue_layout_seq: reading.queue_layout_seq,
                content_layout_seq: reading.content_layout_seq,
                target: fr_target,
                probe_live: from_bottom,
                probe_ready: None,
                input_poll_clock: None,
                defer_for_input_clock: None,
                superseded_by_key: false,
                had_press_defer: false,
                diagonal_fallback_base_offset: None,
                handled: !from_bottom,
                post_probe: None,
                checked: Cell::new(if from_bottom {
                    Some(Some(target))
                } else {
                    Some(None)
                }),
            });
            reading.resize_anchor = None;
            if undid || !pending_scroll {
                reading.bump_manual_scroll();
            } else {
                reading.note_pending_manual_scroll();
            }
            if from_bottom {
                s.revision += 1;
                return true;
            }
            let at_bottom = cur.max <= 0.5 || target >= cur.max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            s.transcript_display
                .reading_mut()
                .advance_row_guard(s.revision);
            tx.instant();
            if let Some((id, anchor_offset)) = scroll_anchor {
                tx.scroll_key_to(id, anchor_offset);
            } else {
                tx.scroll_to_y("history", target);
            }
            return true;
        }
        // The trimmed page has already laid out (cur.seq != saved_seq), so cur.offset/cur.max are
        // in the trimmed coordinate space. Restore the pre-sync anchor (or the live scrolled row
        // from an earlier frame of this same gesture) and replay wheel deltas against the real
        // laid-out extent so clamping and reversals match Rune's scroller.
        let anchor = if s.transcript_display.reading().sync_undo_gesture_moved {
            let history_bounds = s.tool_diff_preferences.history_bounds.get();
            let cached_gap = s.history_detached
                || s.reader
                    .as_ref()
                    .is_some_and(crate::chat::reader::Reader::has_gap);
            s.transcript_display
                .reading()
                .live_bookmark_fresh(history_bounds, cached_gap)
                .filter(|live| match live {
                    Bookmark::Latest => s
                        .reader
                        .as_ref()
                        .is_some_and(|reader| !reader.can_undo_sync(false, true)),
                    Bookmark::Message { id, .. } => s.reader.as_ref().is_some_and(|reader| {
                        reader.sync_undo_contains(id, s.transcript_display.queue.items())
                    }),
                })
                .unwrap_or(bookmark)
        } else {
            bookmark
        };
        let undid = s
            .reader
            .as_ref()
            .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
            && crate::chat::reader::undo_sync_for_manual_scroll(s, cur.seq + 2, tx);
        let skip_bottom_noop = !undid && matches!(anchor, Bookmark::Latest) && ev.dy < 0.0;
        let reading = s.transcript_display.reading_mut();
        reading.frame_restore_epoch += 1;
        if skip_bottom_noop {
            reading.arm_sync_undo_gesture(tx.clock(), false);
            reading.frame_restore = Some(FrameRestore {
                epoch: reading.frame_restore_epoch,
                obs_offset: 0.0,
                obs_max: 0.0,
                obs_seq: cur.seq,
                direct_seq: cur.last_direct_seq,
                queue_layout_seq: reading.queue_layout_seq,
                content_layout_seq: reading.content_layout_seq,
                target: FrameRestoreTarget::ReplayDeltas {
                    anchor,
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
            return true;
        }
        reading.claim_vertical_wheel_gesture(clock);
        if !undid {
            reading.arm_sync_undo_gesture(clock, true);
        }
        reading.frame_restore = Some(FrameRestore {
            epoch: reading.frame_restore_epoch,
            obs_offset: 0.0,
            obs_max: 0.0,
            obs_seq: cur.seq,
            direct_seq: cur.last_direct_seq,
            queue_layout_seq: reading.queue_layout_seq,
            content_layout_seq: reading.content_layout_seq,
            target: FrameRestoreTarget::ReplayDeltas {
                anchor: anchor.clone(),
                deltas: vec![ReplayDelta::Vertical(ev.dy)],
                restored_anchor: true,
                anchor_retargeted: false,
                content_clamped_retried: false,
            },
            probe_live: true,
            probe_ready: None,
            input_poll_clock: None,
            defer_for_input_clock: None,
            superseded_by_key: false,
            had_press_defer: false,
            diagonal_fallback_base_offset: None,
            handled: false,
            post_probe: None,
            checked: Cell::new(Some(Some(0.0))),
        });
        reading.resize_anchor = None;
        if undid || !pending_scroll {
            reading.bump_manual_scroll();
        } else {
            reading.note_pending_manual_scroll();
        }
        s.revision += 1;
        tx.instant();
        Reading::restore(&anchor, tx);
        return true;
    }
    let target = (cur.offset - ev.dy).clamp(0.0, cur.max);
    if cur.seq > 0 {
        if (target - cur.offset).abs() > 0.5 {
            let reading = s.transcript_display.reading_mut();
            reading.note_pending_manual_scroll();
            reading.resize_anchor = None;
            reading.frame_restore = None;
        } else if ev.dy < 0.0 && cur.at_bottom() {
            let reading = s.transcript_display.reading_mut();
            reading.resize_anchor = None;
            reading.frame_restore = None;
        }
    }
    false
}
