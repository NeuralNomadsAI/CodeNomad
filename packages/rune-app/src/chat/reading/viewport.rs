use super::{
    ScrollObserved, effective_wheel_delta, release_long_reply, wheel::handle_reading_wheel,
};
use crate::{
    State,
    scroll_hover::{
        HOVER_COMPOSER, HOVER_MODEL_LIST, HOVER_PENDING_FIELDS, HOVER_RIGHT_PANEL,
        HOVER_SEARCH_BODY, HOVER_SESSION_LIST, HOVER_SESSION_STACK, HOVER_TIMELINE,
    },
};
use rune::{El, Tx};

#[derive(Clone)]
pub(crate) struct InnerScrollRegion {
    pos: std::sync::Arc<[std::sync::atomic::AtomicU32; 4]>,
    has_horizontal_child: bool,
}

impl InnerScrollRegion {
    fn load(&self) -> ([f32; 2], [f32; 2]) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            [
                f32::from_bits(self.pos[0].load(Relaxed)),
                f32::from_bits(self.pos[1].load(Relaxed)),
            ],
            [
                f32::from_bits(self.pos[2].load(Relaxed)),
                f32::from_bits(self.pos[3].load(Relaxed)),
            ],
        )
    }

    pub(super) fn can_scroll(&self, dx: f32, dy: f32) -> (bool, bool) {
        let (offset, max) = self.load();
        let can_x = self.has_horizontal_child
            || (dx > 0.0 && offset[0] > 0.5)
            || (dx < 0.0 && offset[0] + 0.5 < max[0]);
        let can_y = (dy > 0.0 && offset[1] > 0.5) || (dy < 0.0 && offset[1] + 0.5 < max[1]);
        (can_x, can_y)
    }
}

pub(crate) fn inner_scroller(el: El, has_horizontal_child: bool) -> El {
    use rune_theme_codenomad::layout::Layout;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    let pos = Arc::new([
        AtomicU32::new(0),
        AtomicU32::new(0),
        AtomicU32::new(0),
        AtomicU32::new(0),
    ]);
    let watch = pos.clone();
    let region = InnerScrollRegion {
        pos,
        has_horizontal_child,
    };
    let wheel = region.clone();
    el.on_scroll_offset(move |at| {
        watch[0].store(at.offset[0].to_bits(), Relaxed);
        watch[1].store(at.offset[1].to_bits(), Relaxed);
        watch[2].store(at.max[0].to_bits(), Relaxed);
        watch[3].store(at.max[1].to_bits(), Relaxed);
    })
    .data(region)
    .on_wheel(move |s: &mut State, ev, tx| {
        if !ev.touch && !s.screen.is_launcher() {
            let (dx, dy) = effective_wheel_delta(&ev);
            let (can_x, can_y) = wheel.can_scroll(dx, dy);
            s.transcript_display
                .reading_mut()
                .note_inner_wheel(tx.clock(), can_x, can_y);
        }
        false
    })
    .hover_scrollbar()
}

pub(crate) fn inner_diff_scroller(el: El, can_x: bool, can_y: bool) -> El {
    el.on_wheel(move |s: &mut State, ev, tx| {
        if !ev.touch && !s.screen.is_launcher() {
            let (dx, dy) = effective_wheel_delta(&ev);
            s.transcript_display.reading_mut().note_inner_wheel(
                tx.clock(),
                can_x && dx.abs() > 0.001,
                can_y && dy.abs() > 0.001,
            );
        }
        false
    })
}

fn note_reply_wheel(s: &mut State, dy: f32, scrolls: bool, tx: &mut Tx) -> bool {
    if dy.abs() <= 0.5 {
        // Too small to read as intent, but it can already hand Rune the gesture.
        let offset = s.transcript_display.reading().scroll_state.get().offset;
        return scrolls && s.transcript_display.receipts.wheel(offset, dy);
    }
    s.transcript_display.reading_mut().reply_input_clock = Some(tx.clock());
    release_long_reply(s);
    if !scrolls {
        return false;
    }
    let reading = s.transcript_display.reading_mut();
    let offset = reading.scroll_state.get().offset;
    // A timer can lay out the decisions before Rune delivers this frame's wheel.
    // Start the whole movement from the text the user could see.
    if let Some((frame, shift)) = reading.receipt_shift.take()
        && frame != 0
        && frame == tx.frame_id()
        && shift.abs() > 0.5
    {
        // Rune clamps the destination before applying the shift. Check for
        // an actual glide: a notch lands instantly under reduced motion.
        let target = shift - (dy - offset).clamp(0.0, shift.max(0.0));
        tx.read_scroll_offset("history", move |_: &mut State, at, tx| {
            if let Some(at) = at {
                let gliding = at.target.is_some_and(|t| (t[1] - at.offset[1]).abs() > 0.5);
                let start = if gliding { shift } else { target };
                tx.shift_scroll_ends("history", [0.0, start], [0.0, target]);
            }
            tx.live_only();
        });
        false
    } else {
        s.transcript_display.receipts.wheel(offset, dy)
    }
}

fn watching_wheel(s: &State) -> bool {
    s.transcript_display.reading().resize_anchor.is_some()
        || s.transcript_display
            .reading()
            .frame_restore
            .as_ref()
            .is_some_and(|fr| fr.checked.get() != Some(None))
        || s.reader
            .as_ref()
            .is_some_and(|r| r.defers_scroll() || r.has_sync_undo())
}

pub(crate) fn handle_forwarded_history_wheel(
    s: &mut State,
    ev: &rune::WheelEvent,
    tx: &mut Tx,
) -> bool {
    if s.screen.is_launcher() {
        return false;
    }
    let scope = s.transcript_display.reading().scope();
    if ev.phase == rune_theme_codenomad::timeline::GesturePhase::Began {
        s.transcript_display.reading_mut().begin_wheel_gesture();
    }
    let handled = if watching_wheel(s) {
        handle_reading_wheel(s, &scope, ev, (false, false), tx)
    } else {
        false
    };
    let (dx, dy) = effective_wheel_delta(ev);
    let track = dy.abs() > dx.abs() && note_reply_wheel(s, dy, !handled && !ev.touch, tx);
    if !handled {
        tx.forward_wheel_with("history", rune::WheelForward::new().keep_handler(track));
    }
    if ev.phase == rune_theme_codenomad::timeline::GesturePhase::Ended {
        s.transcript_display.reading_mut().end_wheel_gesture();
    }
    handled
}

pub(crate) fn viewport(s: &State, history: El, scroll_stack: bool) -> El {
    let reading_scope = s.transcript_display.reading().scope();
    let wheel_scope = reading_scope.clone();
    let press_scope = reading_scope.clone();
    let hover_scope = reading_scope.clone();
    let wheel_input_scope = s.input_scope.clone();
    let scroll_state = s.transcript_display.reading().scroll_state();
    let timeline_scroll = crate::timeline::observe_history_scroll(s);
    let layout_scope = s.input_scope.clone();
    let watch_wheel = watching_wheel(s);
    let history = history
        .on_scroll_offset(move |at| {
            let prev = scroll_state.get();
            let resized = prev.seq > 0
                && ((at.viewport[0] - prev.viewport_w).abs() > 0.5
                    || (at.viewport[1] - prev.viewport_h).abs() > 0.5);
            let direct = matches!(
                at.source,
                rune_theme_codenomad::timeline::ScrollSource::Direct
                    | rune_theme_codenomad::timeline::ScrollSource::Momentum
                    | rune_theme_codenomad::timeline::ScrollSource::EdgeReturn
            );
            let next_seq = prev.seq + 1;
            let mut next = ScrollObserved {
                offset: at.offset[1],
                prev_offset: prev.offset,
                max: at.max[1],
                viewport_w: at.viewport[0],
                viewport_h: at.viewport[1],
                seq: next_seq,
                last_resize_seq: if resized {
                    next_seq
                } else {
                    prev.last_resize_seq
                },
                last_direct_seq: if direct {
                    next_seq
                } else {
                    prev.last_direct_seq
                },
                manual_seq: prev.manual_seq,
                ignore_manual_once: false,
                ignore_remount_bottom: false,
                pending_scroll_commit: false,
            };
            // A `Programmatic` shift within the height change is the view kept in place while
            // rows are measured around it.
            let (shift, growth) = (next.offset - prev.offset, next.max - prev.max);
            let compensated = matches!(
                at.source,
                rune_theme_codenomad::timeline::ScrollSource::Programmatic
            ) && shift * growth > 0.0
                && shift.abs() <= growth.abs();
            if (!compensated && next.user_moved_from(prev))
                || (at.source == rune_theme_codenomad::timeline::ScrollSource::Direct
                    && (next.offset - prev.offset).abs() > 0.5)
            {
                next.manual_seq = prev.manual_seq + 1;
            }
            scroll_state.set(next);
            timeline_scroll(at);
        })
        .on_any_press(move |s: &mut State, _btn, pt, tx| {
            if !s.screen.is_launcher() && s.transcript_display.reading().same_scope(&press_scope) {
                let bounds = s.tool_diff_preferences.history_bounds.get();
                let inside = bounds[2] > 0.0
                    && bounds[3] > 0.0
                    && pt.window_x >= bounds[0]
                    && pt.window_x <= bounds[0] + bounds[2]
                    && pt.window_y >= bounds[1]
                    && pt.window_y <= bounds[1] + bounds[3];
                if inside
                    && s.transcript_display.reading_mut().on_history_input_pending(
                        tx.clock(),
                        false,
                        true,
                    )
                {
                    tx.wake_after(std::time::Duration::ZERO);
                }
                if inside {
                    s.transcript_display.reading_mut().reply_input_clock = Some(tx.clock());
                }
            }
            tx.live_only();
        })
        .on_hover_change(move |s: &mut State, inside, tx| {
            if !s.screen.is_launcher() && s.transcript_display.reading().same_scope(&hover_scope) {
                s.transcript_display.reading_mut().history_hovered = inside;
            }
            tx.live_only();
        })
        .on_layout_tx(move |s: &mut State, rect, tx| {
            if !s.screen.is_launcher() {
                crate::chat::ToolDiffPreferences::history_layout(s, rect, scroll_stack, tx);
                if s.current_scope(&layout_scope)
                    && !s
                        .reader
                        .as_ref()
                        .is_some_and(crate::chat::reader::Reader::awaiting_manual_probe)
                    && s.reader
                        .as_ref()
                        .is_some_and(crate::chat::reader::Reader::has_pending_scroll)
                {
                    tx.wake_after(std::time::Duration::ZERO);
                }
            } else {
                tx.live_only();
            }
        })
        .on_at_bottom_if(move |s: &mut State, following| {
            if !s.screen.is_launcher() && s.transcript_display.reading().same_scope(&reading_scope)
            {
                // Rune can report a clamped bottom before publishing the new drawn bounds.
                let at = s.transcript_display.reading().scroll_state.get();
                let pending_resize = s.tool_diff_preferences.has_pending_resize()
                    || s.tool_diff_preferences
                        .history_resized(at.viewport_w, at.viewport_h)
                    || s.reader
                        .as_ref()
                        .is_some_and(crate::chat::reader::Reader::awaiting_manual_probe);
                let gap = s.history_detached
                    || s.reader
                        .as_ref()
                        .is_some_and(crate::chat::reader::Reader::has_gap);
                s.transcript_display
                    .reading_mut()
                    .on_at_bottom(following, pending_resize, gap);
            }
            false
        });
    history.on_wheel(move |s: &mut State, ev, tx| {
        let same_scope =
            !s.screen.is_launcher() && s.transcript_display.reading().same_scope(&wheel_scope);
        let inner_can_scroll = if same_scope {
            s.transcript_display
                .reading_mut()
                .take_inner_wheel(tx.clock())
        } else {
            (false, false)
        };
        if same_scope && ev.phase == rune_theme_codenomad::timeline::GesturePhase::Began {
            s.transcript_display.reading_mut().begin_wheel_gesture();
        }
        let handled = if watch_wheel {
            handle_reading_wheel(s, &wheel_scope, &ev, inner_can_scroll, tx)
        } else {
            false
        };
        let (dx, dy) = effective_wheel_delta(&ev);
        let vertical = same_scope && !inner_can_scroll.1 && dy.abs() > dx.abs();
        let transcript_wheel = vertical && dy.abs() > 0.5;
        if vertical && note_reply_wheel(s, dy, !handled && !ev.touch, tx) {
            // Rune normally sends the rest of the gesture straight to the
            // viewport. Observe each delta until the reserved reply arrives.
            tx.forward_wheel_with("history", rune::WheelForward::new().keep_handler(true));
        }
        // A downward notch at the live end would do nothing. Keep it with
        // this handler so a reversal is offered here before Rune starts easing.
        let handled = handled
            || (transcript_wheel
                && ev.notch
                && dy < 0.0
                && !scroll_stack
                && !s.history_detached
                && s.transcript_display
                    .reading()
                    .scroll_state
                    .get()
                    .at_bottom());
        if same_scope && ev.phase == rune_theme_codenomad::timeline::GesturePhase::Ended {
            s.transcript_display.reading_mut().end_wheel_gesture();
        }
        crate::timeline::observe_history_wheel(s, &wheel_input_scope, &ev, tx, !handled);
        handled
    })
}

pub(crate) fn history_paging_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let has_project = s.screen.launcher().is_some_and(|l| l.project.is_some());
    if s.screen.is_launcher()
        || !crate::timeline::conversation_shown(s)
        || (crate::chat::reader::placement_pending(s)
            && (crate::launcher::pending_selection(s).is_some() || s.messages.is_empty()))
        || (has_project && s.shell.has_floating())
        || event.mods.cmd
        || event.mods.alt
        || event.mods.ctrl
    {
        return false;
    }
    let history_focused = tx.focused() == Some("history");
    let endpoint = !event.mods.shift && matches!(event.key, rune::Key::Home | rune::Key::End);
    let paging = match &event.key {
        rune::Key::PageUp | rune::Key::PageDown | rune::Key::Home | rune::Key::End => true,
        rune::Key::Up | rune::Key::Down => history_focused && !event.mods.shift,
        rune::Key::Text(text) => history_focused && text == " ",
        _ => false,
    };
    if !paging {
        return false;
    }
    let session_list_pageable = has_project
        && s.shell.visible(0)
        && s.tool_diff_preferences.session_list_scroll.get().1 > 0.5;
    let session_list_before_history_pageable = session_list_pageable && s.shell.docked_left();
    let right_panel_pageable = has_project
        && s.shell.visible(1)
        && (!crate::chat::right_panel_is_status(s)
            || s.tool_diff_preferences.right_panel_status_scroll.get().1 > 0.5);
    let composer_pageable = s.tool_diff_preferences.composer_scroll.get().1 > 0.5;
    let stack_pageable = s.tool_diff_preferences.stack_scroll.get().1 > 0.5;
    let focused_in_history = history_focused || tx.focus_within("history");
    let focused_in_other_scroller = !focused_in_history
        && ((tx.focus_within("session-list") && session_list_pageable)
            || (tx.focus_within("right-panel") && right_panel_pageable)
            || tx.focus_within("history-search-body")
            || tx.focus_within("model-list")
            || tx.focus_within("pending-fields")
            || tx.focus_within(rune_theme_codenomad::timeline::VIEWPORT)
            || (tx.focus_within("composer") && composer_pageable)
            || (tx.focus_within("session-stack") && stack_pageable));
    let hovered_bits = s.tool_diff_preferences.hovered_other_scrollers;
    let hovered_in_other_scroller = !s.transcript_display.reading().history_hovered
        && ((hovered_bits & HOVER_SESSION_LIST != 0 && session_list_pageable)
            || (hovered_bits & HOVER_RIGHT_PANEL != 0 && right_panel_pageable)
            || (hovered_bits & HOVER_SEARCH_BODY != 0 && crate::timeline::search::is_open(s))
            || (hovered_bits & HOVER_MODEL_LIST != 0
                && s.agent.as_ref().is_some_and(|a| a.picker))
            || (hovered_bits & HOVER_PENDING_FIELDS != 0
                && s.agent.as_ref().is_some_and(|a| {
                    !a.dock_collapsed && (!a.permissions.is_empty() || !a.forms.is_empty())
                }))
            || (hovered_bits & HOVER_TIMELINE != 0 && crate::timeline::rail_pageable(s))
            || (hovered_bits & HOVER_COMPOSER != 0 && composer_pageable)
            || (hovered_bits & HOVER_SESSION_STACK != 0 && stack_pageable));
    let history_pageable = s.transcript_display.reading().scroll_state.get().max > 0.5
        || (endpoint && (s.can_older || s.history_detached));
    let tree_fallback_is_history =
        history_pageable && !session_list_before_history_pageable && !stack_pageable;
    let targets_history = focused_in_history
        || (!focused_in_other_scroller
            && (s.transcript_display.reading().history_hovered
                || (!hovered_in_other_scroller && tree_fallback_is_history)));
    let clock = tx.clock();
    if targets_history {
        crate::chat::reader::cancel_backfill(s, true);
        crate::timeline::cancel_jump(s);
        let reading = s.transcript_display.reading_mut();
        reading.clear_deferred_passage();
        reading.paging_key_clock = Some(clock);
        reading.clear_sync_undo_gesture();
        if reading.on_history_input_pending(clock, true, false) {
            tx.wake_after(std::time::Duration::ZERO);
        }
        if let Some(reader) = &mut s.reader {
            reader.clear_sync_undo();
        }
        if endpoint {
            if event.key == rune::Key::End && (s.stream_offline || s.phase.reconnecting()) {
                return false;
            }
            if !tx.key_repeat() {
                if event.key == rune::Key::Home {
                    return crate::chat::reader::oldest(s, tx);
                }
                crate::latest(s, tx);
            }
            return true;
        }
    } else if s
        .transcript_display
        .reading_mut()
        .on_history_input_pending(clock, false, false)
    {
        tx.wake_after(std::time::Duration::ZERO);
    }
    false
}
