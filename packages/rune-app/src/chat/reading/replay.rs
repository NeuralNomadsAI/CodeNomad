use super::{
    Bookmark, FrameRestore, FrameRestoreTarget, PostProbe, Reading, ReplayDelta,
    frame_restore::{
        fallback_replay_anchor, layout_compensated, live_history_metrics, replay_anchor_present,
        replay_deltas_checked,
    },
};
use crate::State;
use rune::{El, Tx};
use std::cell::Cell;
pub(crate) fn wheel_restore_probe(s: &State, cx: &rune::Cx<State>) -> Option<El> {
    let reading = s.transcript_display.reading();
    let fr = reading.frame_restore.as_ref()?;
    if fr.handled || !fr.probe_live || fr.probe_ready.is_some() {
        return None;
    }
    let target = match fr.checked.get() {
        Some(Some(target)) => target,
        Some(None) => return None,
        None => {
            let observed = reading.scroll_state.get();
            if observed.seq != fr.obs_seq {
                fr.checked.set(Some(None));
                return None;
            }
            let live = live_history_metrics(cx)?;
            // A jump to Latest can shift the virtual rows during layout. A pan away
            // from an already reached bottom still counts when new rows arrive.
            let delta = live.offset - fr.obs_offset;
            let growth = live.max - fr.obs_max;
            let rows_growth =
                (fr.obs_rows_height > 0.5).then_some(live.rows_height - fr.obs_rows_height);
            let comparable = match fr.target {
                FrameRestoreTarget::FromBottom => {
                    growth.abs() <= 0.5 || (observed.at_bottom() && growth > 0.0 && delta < 0.0)
                }
                FrameRestoreTarget::Anchor(..) => !layout_compensated(delta, growth, rows_growth),
                _ => true,
            };
            let detected =
                (comparable && delta.abs() > 0.5).then(|| live.offset.clamp(0.0, fr.obs_max));
            fr.checked.set(Some(detected));
            detected?
        }
    };
    let epoch = fr.epoch;
    let scope = reading.scope();
    let is_replay = matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. });
    Some(
        rune_theme_codenomad::layout::layout_probe(format!("reading-wheel-restore-{epoch}"))
            .on_layout_tx(move |s: &mut State, _, tx| {
                if s.screen.is_launcher() || !s.transcript_display.reading().same_scope(&scope) {
                    tx.live_only();
                    return;
                }
                let reading = s.transcript_display.reading_mut();
                let Some(fr) = reading.frame_restore.as_mut() else {
                    tx.live_only();
                    return;
                };
                if fr.epoch != epoch || fr.handled || !fr.probe_live {
                    tx.live_only();
                    return;
                }
                fr.probe_ready = Some(target);
                if is_replay {
                    tx.request_poll();
                    tx.live_only();
                } else if !flush_wheel_replay(s, tx) {
                    tx.live_only();
                }
            }),
    )
}

pub(crate) fn flush_wheel_replay(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen.is_launcher() {
        return false;
    }
    let (target, superseded, fallback_base, include_unconfirmed) = {
        let reading = s.transcript_display.reading_mut();
        let cur = reading.scroll_state.get();
        let Some(fr) = reading.frame_restore.as_mut() else {
            return false;
        };
        if fr.handled || !fr.probe_live {
            return false;
        }
        let Some(target) = fr.probe_ready else {
            return false;
        };
        let is_replay = matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. });
        if is_replay {
            if let Some(defer_clock) = fr.defer_for_input_clock {
                if defer_clock == tx.clock() && tx.input_waiting() {
                    tx.wake_after(std::time::Duration::ZERO);
                    return false;
                }
                fr.defer_for_input_clock = None;
                if cur.last_direct_seq == fr.direct_seq {
                    fr.had_press_defer = false;
                    if let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &mut fr.target {
                        deltas.retain(|d| {
                            !matches!(
                                d,
                                ReplayDelta::Diagonal {
                                    confirmed: false,
                                    ..
                                }
                            )
                        });
                    }
                    fr.diagonal_fallback_base_offset = None;
                }
            }
            if cur.last_direct_seq == fr.direct_seq
                && !fr.superseded_by_key
                && tx.input_waiting()
                && fr.input_poll_clock != Some(tx.clock())
            {
                fr.input_poll_clock = Some(tx.clock());
                tx.request_poll();
                return false;
            }
        }
        let direct_moved = is_replay && cur.last_direct_seq != fr.direct_seq;
        let (fallback_base, include_unconfirmed) = if direct_moved
            && !fr.superseded_by_key
            && !fr.had_press_defer
            && let FrameRestoreTarget::ReplayDeltas { deltas, .. } = &fr.target
        {
            let matches_deltas = |base: f32, list: &[f32]| -> bool {
                if list.is_empty() {
                    return false;
                }
                let expected = replay_deltas_checked(base, cur.max, list).0;
                let moved = cur.offset - base;
                let want = expected - base;
                (cur.offset - expected).abs() <= 1.0
                    || (want.abs() > 0.5
                        && moved.abs() > 0.5
                        && moved.signum() == want.signum()
                        && moved.abs() <= want.abs() + 1.0)
            };
            let confirmed_diags: Vec<f32> = deltas
                .iter()
                .filter_map(|d| match *d {
                    ReplayDelta::Diagonal {
                        dy,
                        confirmed: true,
                        ..
                    } => Some(dy),
                    _ => None,
                })
                .collect();
            let all_diags: Vec<f32> = deltas
                .iter()
                .filter_map(|d| match *d {
                    ReplayDelta::Diagonal { dy, .. } => Some(dy),
                    ReplayDelta::Vertical(_) => None,
                })
                .collect();
            if let Some(base) = fr.diagonal_fallback_base_offset {
                if !confirmed_diags.is_empty()
                    && (cur.offset - replay_deltas_checked(base, cur.max, &confirmed_diags).0).abs()
                        <= 1.0
                {
                    (Some(base), false)
                } else if matches_deltas(base, &all_diags) {
                    (Some(base), true)
                } else {
                    (None, false)
                }
            } else {
                (None, false)
            }
        } else {
            (None, false)
        };
        let superseded =
            is_replay && (fr.superseded_by_key || (direct_moved && fallback_base.is_none()));
        (target, superseded, fallback_base, include_unconfirmed)
    };
    let reading = s.transcript_display.reading_mut();
    let fr = reading.frame_restore.take().unwrap();
    let obs_offset = fr.obs_offset;
    let max = fr.obs_max;
    let cur = reading.scroll_state.get();
    if superseded {
        return false;
    }
    reading.resize_anchor = None;
    let wants_older = target < obs_offset - 0.5;
    let wants_newer = target > obs_offset + 0.5;
    if !matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
        && s.reader
            .as_ref()
            .is_some_and(|reader| reader.can_undo_sync(wants_older, wants_newer))
        && crate::chat::reader::undo_sync_for_manual_scroll(s, cur.seq + 1, tx)
    {
        let reading = s.transcript_display.reading_mut();
        reading.bump_manual_scroll();
        let at_bottom = max <= 0.5 || target >= max - 0.5;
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
    let keep_replay_undo = matches!(fr.target, FrameRestoreTarget::ReplayDeltas { .. })
        || s.transcript_display.reading().sync_undo_gesture_active();
    if !keep_replay_undo && let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    let pending_scroll = s
        .reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_pending_scroll);
    let history_bounds = s.tool_diff_preferences.history_bounds.get();
    match fr.target {
        FrameRestoreTarget::Anchor(id, anchor_offset) => {
            let reading = s.transcript_display.reading_mut();
            let delta = obs_offset - target;
            reading.bump_manual_scroll();
            let at_bottom = max <= 0.5 || target >= max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            s.transcript_display
                .reading_mut()
                .advance_row_guard(s.revision);
            tx.instant();
            tx.scroll_key_to(id, anchor_offset + delta);
            true
        }
        FrameRestoreTarget::ReplayDeltas {
            anchor,
            deltas,
            anchor_retargeted,
            content_clamped_retried,
            ..
        } => {
            let resolved_raw: Vec<f32> = deltas
                .into_iter()
                .filter_map(|d| match d {
                    ReplayDelta::Vertical(dy) => Some(dy),
                    ReplayDelta::Diagonal { dy, confirmed, .. } => {
                        (confirmed || include_unconfirmed).then_some(dy)
                    }
                })
                .collect();
            let deltas: Vec<ReplayDelta> = resolved_raw
                .iter()
                .copied()
                .map(ReplayDelta::Vertical)
                .collect();
            let queue_layout_seq = s.transcript_display.reading().queue_layout_seq;
            let content_layout_seq = s.transcript_display.reading().content_layout_seq;
            let anchor_present = replay_anchor_present(s, &anchor);
            let queue_changed = fr.queue_layout_seq != queue_layout_seq;
            let content_changed = fr.content_layout_seq != content_layout_seq;
            let start = match &anchor {
                Bookmark::Latest => cur.max,
                Bookmark::Message { .. } => fallback_base.unwrap_or(cur.offset),
            };
            let (dest, clamped) = replay_deltas_checked(start, cur.max, &resolved_raw);
            let needs_rearm = anchor_retargeted || !anchor_present || queue_changed;
            let retry_for_content_clamp =
                !needs_rearm && clamped && content_changed && !content_clamped_retried;
            if needs_rearm || retry_for_content_clamp {
                let next_anchor = if anchor_present {
                    Some(anchor)
                } else {
                    fallback_replay_anchor(s, &anchor)
                };
                if let Some(next_anchor) = next_anchor {
                    let reading = s.transcript_display.reading_mut();
                    reading.frame_restore_epoch += 1;
                    reading.frame_restore = Some(FrameRestore {
                        epoch: reading.frame_restore_epoch,
                        obs_offset: 0.0,
                        obs_max: 0.0,
                        obs_rows_height: reading.rows_bounds.get()[3],
                        obs_seq: cur.seq,
                        direct_seq: cur.last_direct_seq,
                        queue_layout_seq,
                        content_layout_seq,
                        target: FrameRestoreTarget::ReplayDeltas {
                            anchor: next_anchor.clone(),
                            deltas,
                            restored_anchor: true,
                            anchor_retargeted: false,
                            content_clamped_retried: retry_for_content_clamp,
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
                    let at_bottom = cur.at_bottom();
                    reading.at_bottom = at_bottom;
                    reading.following = at_bottom;
                    s.revision += 1;
                    let rev = s.revision;
                    let reading = s.transcript_display.reading_mut();
                    reading.advance_row_guard(rev);
                    reading.note_programmatic_scroll();
                    if let Some(reader) = &mut s.reader {
                        reader.defer_sync_until(cur.seq + 2);
                    }
                    Reading::restore(&next_anchor, tx);
                    return true;
                }
                return false;
            }
            let anchor_key_target = match &anchor {
                Bookmark::Message { id, offset } => {
                    let anchor_y = s
                        .transcript_display
                        .reading()
                        .live_row_offset(id, history_bounds[1])
                        .unwrap_or_else(|| *offset - (cur.offset - start));
                    Some((id.clone(), anchor_y))
                }
                Bookmark::Latest => bottom_live_row_offset(s, history_bounds),
            };
            let reading = s.transcript_display.reading_mut();
            let pin_bottom =
                matches!(anchor, Bookmark::Latest) && cur.max > 0.5 && dest >= cur.max - 0.5;
            let probe = PostProbe { clock: tx.clock() };
            let install_frame_restore = |reading: &mut Reading| {
                reading.frame_restore_epoch += 1;
                reading.frame_restore = Some(FrameRestore {
                    epoch: reading.frame_restore_epoch,
                    obs_offset: dest,
                    obs_max: cur.max,
                    obs_rows_height: reading.rows_bounds.get()[3],
                    obs_seq: cur.seq,
                    direct_seq: cur.last_direct_seq,
                    queue_layout_seq,
                    content_layout_seq,
                    target: FrameRestoreTarget::ReplayDeltas {
                        anchor,
                        deltas,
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
                    post_probe: Some(probe),
                    checked: Cell::new(Some(None)),
                });
            };
            if (cur.offset - dest).abs() <= 0.5 {
                let at_bottom = pin_bottom || cur.at_bottom();
                reading.at_bottom = at_bottom;
                reading.following = at_bottom;
                install_frame_restore(reading);
                if pin_bottom {
                    Reading::restore(&Bookmark::Latest, tx);
                    return true;
                }
                return false;
            }
            if pending_scroll {
                reading.note_pending_manual_scroll();
            } else {
                reading.bump_manual_scroll();
            }
            reading.note_programmatic_scroll();
            let at_bottom = pin_bottom || cur.max <= 0.5 || dest >= cur.max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            let reading = s.transcript_display.reading_mut();
            reading.advance_row_guard(s.revision);
            install_frame_restore(reading);
            if let Some(reader) = &mut s.reader {
                reader.defer_sync_until(cur.seq + 1);
            }
            if pin_bottom {
                Reading::restore(&Bookmark::Latest, tx);
            } else if dest <= 0.5 {
                tx.instant();
                tx.scroll_to_y("history", 0.0);
            } else if let Some((id, anchor_y)) = anchor_key_target {
                tx.instant();
                tx.scroll_key_to(id, anchor_y + (cur.offset - dest));
            } else {
                tx.instant();
                tx.scroll_to_y("history", dest);
            }
            true
        }
        FrameRestoreTarget::FromBottom => {
            let bottom_anchor = bottom_live_row_offset(s, history_bounds);
            let reading = s.transcript_display.reading_mut();
            let from_bottom = (max - target).max(0.0);
            let dest = (cur.max - from_bottom).clamp(0.0, cur.max);
            if (cur.offset - dest).abs() <= 0.5 {
                let at_bottom = cur.at_bottom();
                reading.at_bottom = at_bottom;
                reading.following = at_bottom;
                return false;
            }
            reading.bump_manual_scroll();
            let at_bottom = cur.max <= 0.5 || dest >= cur.max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            s.transcript_display
                .reading_mut()
                .advance_row_guard(s.revision);
            tx.instant();
            if let Some((id, row_y)) = bottom_anchor {
                tx.scroll_key_to(id, row_y + cur.offset - (cur.max - from_bottom));
            } else {
                tx.scroll_to_y("history", dest);
            }
            true
        }
        FrameRestoreTarget::Offset => {
            let reading = s.transcript_display.reading_mut();
            if (cur.offset - target).abs() <= 0.5 {
                let at_bottom = cur.at_bottom();
                reading.at_bottom = at_bottom;
                reading.following = at_bottom;
                return false;
            }
            let at_bottom = max <= 0.5 || target >= max - 0.5;
            reading.at_bottom = at_bottom;
            reading.following = at_bottom;
            s.revision += 1;
            s.transcript_display
                .reading_mut()
                .advance_row_guard(s.revision);
            tx.instant();
            tx.scroll_to_y("history", target);
            true
        }
    }
}

pub(crate) fn rearm_replay_on_layout_change(s: &mut State, tx: &mut Tx) -> bool {
    if s.messages.is_empty()
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::is_hidden)
        || !s.transcript_display.reading().pending_resize_wheel_replay()
    {
        return false;
    }
    let cur = s.transcript_display.reading().scroll_state.get();
    let next_anchor = s
        .transcript_display
        .reading()
        .frame_restore
        .as_ref()
        .and_then(|fr| match &fr.target {
            FrameRestoreTarget::ReplayDeltas { anchor, .. } => {
                if replay_anchor_present(s, anchor) {
                    Some(anchor.clone())
                } else {
                    fallback_replay_anchor(s, anchor)
                }
            }
            _ => None,
        });
    let Some(next_anchor) = next_anchor else {
        s.transcript_display.reading_mut().frame_restore = None;
        return false;
    };
    let anchor = {
        let reading = s.transcript_display.reading_mut();
        let Some(fr) = reading.frame_restore.as_mut() else {
            return false;
        };
        let FrameRestoreTarget::ReplayDeltas {
            anchor,
            restored_anchor,
            anchor_retargeted,
            content_clamped_retried,
            ..
        } = &mut fr.target
        else {
            return false;
        };
        *anchor = next_anchor;
        *restored_anchor = true;
        *anchor_retargeted = false;
        *content_clamped_retried = false;
        reading.frame_restore_epoch += 1;
        fr.epoch = reading.frame_restore_epoch;
        fr.obs_seq = cur.seq;
        fr.direct_seq = cur.last_direct_seq;
        fr.queue_layout_seq = reading.queue_layout_seq;
        fr.content_layout_seq = reading.content_layout_seq;
        fr.probe_live = true;
        fr.probe_ready = None;
        fr.input_poll_clock = None;
        fr.defer_for_input_clock = None;
        fr.superseded_by_key = false;
        fr.had_press_defer = false;
        fr.diagonal_fallback_base_offset = None;
        fr.handled = false;
        fr.post_probe = None;
        fr.checked.set(Some(Some(0.0)));
        reading.resize_anchor = None;
        let at_bottom = cur.at_bottom();
        reading.at_bottom = at_bottom;
        reading.following = at_bottom;
        anchor.clone()
    };
    s.revision += 1;
    let rev = s.revision;
    let reading = s.transcript_display.reading_mut();
    reading.advance_row_guard(rev);
    reading.note_programmatic_scroll();
    if let Some(reader) = &mut s.reader {
        reader.defer_sync_until(cur.seq + 2);
    }
    Reading::restore(&anchor, tx);
    true
}

fn bottom_live_row_offset(s: &State, history_bounds: [f32; 4]) -> Option<(String, f32)> {
    if !(history_bounds[3] > 0.0 && history_bounds[1].is_finite()) {
        return None;
    }
    let reading = s.transcript_display.reading();
    let queued = (!s.history_detached).then(|| s.transcript_display.queue.items());
    let visible = s.transcript_display.messages.visible(&s.messages);
    queued
        .into_iter()
        .flatten()
        .rev()
        .filter(|item| !visible.iter().any(|row| row.id == item.id))
        .map(|item| item.id.as_str())
        .chain(visible.iter().rev().map(|row| row.id.as_str()))
        .find_map(|id| {
            reading
                .live_row_offset(id, history_bounds[1])
                .map(|offset| (id.to_owned(), offset))
        })
}
