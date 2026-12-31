use super::super::{Timeline, demanded, filters, owner};
use super::{apply_alignment, gesture};
use crate::State;
use rune::Tx;

const READING_LINE_SETTLE: f64 = 0.08;

pub(in crate::timeline) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let same_frame_wheel = {
        let t = owner(s);
        let mut scroll = t.scroll.get();
        let same_frame = scroll
            .wheel_pending_commit
            .is_some_and(|clock| clock == tx.clock() && tx.input_waiting());
        if !same_frame {
            scroll.wheel_pending_commit = None;
            scroll.rail_wheel.clear_frame();
            t.scroll.set(scroll);
        }
        same_frame
    };
    let (transcript_moved, moved) = gesture(s);
    let mut halted = false;
    {
        let t = owner(s);
        let mut scroll = t.scroll.get();
        let mut dirty = !same_frame_wheel && scroll.wheel_last_rail.take().is_some();
        if scroll.halt_rail_glide {
            scroll.halt_rail_glide = false;
            scroll.rail_glide = None;
            scroll.rail_glide_interrupted = false;
            scroll.rail_glide_stalled_at = None;
            let at = scroll.at.offset[1];
            scroll.programmatic_rail = Some(at);
            dirty = true;
            rune_theme_codenomad::timeline::scroll_rail_to(at, tx);
            halted = true;
        }
        if dirty {
            t.scroll.set(scroll);
        }
    }
    let aligned = apply_alignment(s, tx);
    let rail_mounted = demanded(s) && !s.transcript_display.timeline.markers.is_empty();
    if !rail_mounted {
        owner(s).jump.reading_line_due = None;
        return moved || halted || aligned;
    }
    let bounds = s.tool_diff_preferences.history_bounds.get();
    let now = tx.clock();
    let t = owner(s);
    let active_scroll = transcript_moved
        && matches!(
            t.scroll.get().viewport.source,
            rune_theme_codenomad::timeline::ScrollSource::Direct
                | rune_theme_codenomad::timeline::ScrollSource::Momentum
        );
    let active_changed = if t.jump.locked || t.jump.flight.is_some() {
        t.jump.reading_line_due = None;
        false
    } else if active_scroll {
        let due = now + READING_LINE_SETTLE;
        t.jump.reading_line_due = Some(due);
        tx.wake_at(due);
        false
    } else if let Some(due) = t.jump.reading_line_due
        && now < due
    {
        tx.wake_at(due);
        false
    } else {
        t.jump.reading_line_due = None;
        let next = t.reading_line.first(bounds);
        if next != t.jump.requested_active || t.jump.active_version != Some(t.version) {
            t.jump.requested_active = next;
            t.jump.active_version = Some(t.version);
            let marker = t
                .jump
                .requested_active
                .as_deref()
                .and_then(|id| filters::visible_id(t, id));
            let changed = t.jump.active != marker;
            t.jump.active = marker;
            changed
        } else {
            false
        }
    };
    moved || halted || aligned || active_changed
}

pub(crate) fn poll_reveal(s: &mut State, tx: &mut Tx, commit_pending: bool) {
    let rail_mounted = demanded(s) && !s.transcript_display.timeline.markers.is_empty();
    if !rail_mounted || s.transcript_display.timeline.jump.browse {
        return;
    }
    // Runs at the end of `crate::poll` once every subsystem's `changed` is known: defer reveal
    // whenever any subsystem will cause `crate::poll` to call `tx.instant()` (which snaps
    // `Tx::scroll_to` glides) or when queued native input is waiting.
    let _ = reveal_active(s, tx, commit_pending || tx.input_waiting());
}

fn halt_obsolete_glide(
    t: &mut Timeline,
    at: rune_theme_codenomad::timeline::ScrollPosition,
    tx: &mut Tx,
) {
    let mut scroll = t.scroll.get();
    let Some(old_aim) = scroll.rail_glide else {
        return;
    };
    let clamped = old_aim.clamp(0.0, at.max[1].max(0.0));
    if (at.offset[1] - clamped).abs() <= 0.5 {
        scroll.rail_glide = None;
        scroll.rail_glide_interrupted = false;
        scroll.rail_glide_stalled_at = None;
        scroll.halt_rail_glide = false;
        t.scroll.set(scroll);
        return;
    }
    if tx.input_waiting() {
        tx.wake_after(std::time::Duration::ZERO);
        return;
    }
    scroll.rail_glide = None;
    scroll.rail_glide_interrupted = false;
    scroll.rail_glide_stalled_at = None;
    scroll.halt_rail_glide = false;
    scroll.programmatic_rail = Some(at.offset[1]);
    t.scroll.set(scroll);
    rune_theme_codenomad::timeline::scroll_rail_to(at.offset[1], tx);
}

const RAIL_GLIDE_WATCHDOG: std::time::Duration = std::time::Duration::from_millis(50);

pub(in crate::timeline) fn reveal_active(s: &mut State, tx: &mut Tx, input_waiting: bool) -> bool {
    let t = owner(s);
    let at = t.scroll.get().at;
    let index = match t.jump.active.as_deref() {
        None => {
            t.jump.active_index = None;
            halt_obsolete_glide(t, at, tx);
            return false;
        }
        Some(active) => {
            let cached = t
                .jump
                .active_index
                .filter(|&(version, idx)| {
                    version == t.version && t.markers.get(idx).is_some_and(|m| m.id == active)
                })
                .map(|(_, idx)| idx);
            let Some(idx) = cached.or_else(|| t.markers.iter().position(|m| m.id == active)) else {
                t.jump.active_index = None;
                halt_obsolete_glide(t, at, tx);
                return false;
            };
            t.jump.active_index = Some((t.version, idx));
            idx
        }
    };
    let Some(target) = rune_theme_codenomad::timeline::reveal_target(index, at) else {
        halt_obsolete_glide(t, at, tx);
        return false;
    };
    let mut current = t.scroll.get();
    if current
        .rail_glide
        .is_some_and(|aim| (aim - target).abs() <= 0.5)
    {
        if (at.offset[1] - current.rail_glide_last).abs() > 0.01 {
            current.rail_glide_last = at.offset[1];
            current.rail_glide_stalled_at = None;
            t.scroll.set(current);
            tx.wake_after(RAIL_GLIDE_WATCHDOG);
            return false;
        }
        let now = tx.clock();
        if current
            .rail_glide_stalled_at
            .is_none_or(|stalled_at| stalled_at == now)
        {
            current.rail_glide_stalled_at = Some(now);
            t.scroll.set(current);
            tx.wake_after(RAIL_GLIDE_WATCHDOG);
            return false;
        }
    }
    // Defer reveal while queued native input is waiting or a poll commit is pending; glide rather
    // than jumping so concurrent touch pans (`TouchEffect::Pan`) and `WheelOwner::Vertical` bursts
    // preserve `by_hand` and transition cleanly into `browse` instead of being overwritten. Under
    // `reduced_motion`, Rune 1d78d5688 converts glides to instant jumps.
    if input_waiting {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    rune_theme_codenomad::timeline::glide_rail_to(target, tx);
    let mut scroll = t.scroll.get();
    scroll.programmatic_rail = Some(target);
    scroll.rail_glide = Some(target);
    scroll.rail_glide_last = at.offset[1];
    scroll.rail_glide_stalled_at = None;
    scroll.rail_glide_interrupted = false;
    scroll.halt_rail_glide = false;
    t.scroll.set(scroll);
    tx.wake_after(RAIL_GLIDE_WATCHDOG);
    true
}
