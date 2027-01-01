mod alignment;
mod jump;
mod poll;

pub(super) use alignment::apply_alignment;
pub(crate) use alignment::restore_search;
pub(crate) use jump::{admit, failed, restore_locked_marker};
#[cfg(test)]
pub(super) use jump::{admit_window, locate_visible_key};
pub(super) use jump::{retry, seek_message, select};
pub(super) use poll::poll;
pub(crate) use poll::poll_reveal;
#[cfg(test)]
pub(super) use poll::reveal_active;

use super::{Marker, owner};
use crate::State;
use codenomad_client::Sender;
use rune::Tx;

pub(super) enum Alignment {
    Row(String, String, Option<u64>),
    Center { hit: u64, clock: f64 },
}

#[derive(Default)]
pub(super) struct Navigation {
    serial: u64,
    flight: Option<(Sender<()>, Marker)>,
    pub(super) align: Option<Alignment>,
    resume_hit: Option<u64>,
    pub(super) retry: Option<Marker>,
    pub(super) filtered: bool,
    filtered_by_rail: bool,
    pub(super) requested_active: Option<String>,
    pub(super) active: Option<String>,
    pub(super) active_version: Option<u64>,
    reading_line_due: Option<f64>,
    locked: bool,
    pub(super) last: super::view::Scroll,
    browse: bool,
}

pub(super) fn clear_browse(s: &mut State) {
    let t = owner(s);
    t.jump.browse = false;
    let mut scroll = t.scroll.get();
    scroll.rail_glide = None;
    scroll.rail_glide_interrupted = false;
    scroll.halt_rail_glide = false;
    t.scroll.set(scroll);
    t.jump.last.rail = scroll.rail;
}

pub(super) fn has_pending_or_locked(s: &State) -> bool {
    let j = &s.transcript_display.timeline.jump;
    j.flight.is_some() || j.locked || j.retry.is_some()
}

pub(super) fn cancel_rail_jump(s: &mut State, clear_locked: bool) -> bool {
    let j = &s.transcript_display.timeline.jump;
    let rail_jump = j.flight.as_ref().is_some_and(|(_, m)| !m.id.is_empty())
        || j.retry.as_ref().is_some_and(|m| !m.id.is_empty())
        || (clear_locked && j.locked && j.requested_active.is_some());
    if rail_jump {
        cancel_jump(s);
        true
    } else if j.filtered && j.filtered_by_rail {
        set_filtered(s, false);
        true
    } else {
        false
    }
}

impl Navigation {
    pub(super) fn has_flight(&self) -> bool {
        self.flight.is_some()
    }

    #[cfg(test)]
    pub(super) fn is_browsing(&self) -> bool {
        self.browse
    }

    #[cfg(test)]
    pub(super) fn is_locked(&self) -> bool {
        self.locked
    }
}

fn keep_search_position(s: &mut State) {
    if !s
        .transcript_display
        .search_highlight
        .as_ref()
        .is_some_and(|hit| s.transcript_display.timeline.resuming_search(hit.id))
    {
        return;
    }
    let top = s.tool_diff_preferences.history_bounds.get()[1];
    if let Some(reader) = &mut s.reader {
        reader.keep_search_position(s.transcript_display.reading(), top);
    }
}

pub(crate) fn cancel_jump(s: &mut State) {
    cancel_jump_inner(s, true);
}

pub(super) fn cancel_jump_without_stopping_backfill(s: &mut State) {
    cancel_jump_inner(s, false);
}

fn cancel_jump_inner(s: &mut State, stop_backfill: bool) {
    owner(s).backfill.cancel(stop_backfill);
    keep_search_position(s);
    let reading = s.transcript_display.reading_mut();
    reading.cancel_user_lookup();
    reading.clear_jump_in_flight();
    if let Some(hit) = &mut s.transcript_display.search_highlight {
        hit.restore_pending = false;
    }
    if let Some(reader) = &mut s.reader {
        reader.release_pending_anchor();
    }
    set_filtered(s, false);
    let j = &mut owner(s).jump;
    j.serial = j.serial.wrapping_add(1);
    j.flight = None;
    j.align = None;
    j.resume_hit = None;
    j.retry = None;
    j.locked = false;
}

pub(crate) fn input_precedes_admission(s: &State, tx: &mut Tx) -> bool {
    let pending = s.paging
        || s.transcript_display.timeline.jump.flight.is_some()
        || s.transcript_display.timeline.backfill.in_flight();
    if pending && tx.input_waiting() {
        // Rune polls before dispatching queued input. Let that gesture own the next window.
        tx.wake_after(std::time::Duration::ZERO);
        return true;
    }
    false
}

pub(super) fn cancel_search(s: &mut State) {
    // The match may have finished centering since the filter request was issued.
    keep_search_position(s);
    let jump = &mut owner(s).jump;
    jump.resume_hit = None;
    if matches!(
        jump.align,
        Some(Alignment::Center { .. } | Alignment::Row(_, _, Some(_)))
    ) {
        jump.align = None;
    }
    if jump
        .flight
        .as_ref()
        .is_some_and(|(_, target)| target.id.is_empty())
        || jump
            .retry
            .as_ref()
            .is_some_and(|target| target.id.is_empty())
    {
        cancel_jump(s);
    } else if jump.locked && jump.requested_active.is_none() {
        jump.locked = false;
        jump.active_version = None;
    }
    set_filtered(s, false);
}

#[cfg(test)]
impl super::Timeline {
    pub(crate) fn fixture_seek_message(s: &mut State, message: &str, tx: &mut Tx) {
        seek_message(s, message, tx);
    }

    pub(crate) fn fixture_search_result(s: &mut State, count: usize) {
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = "s".into();
        owner(s).backend = Some(backend);
        super::search::fixture_hits(s, count);
    }
}

#[cfg(test)]
pub(super) fn pending_search(s: &mut State) -> bool {
    matches!(&owner(s).jump.flight, Some((_, marker)) if marker.id.is_empty())
}

pub(super) fn refuse_filtered(s: &mut State) {
    refuse_filtered_with_origin(s, false);
}

fn refuse_filtered_with_origin(s: &mut State, from_rail: bool) {
    s.transcript_display.search_highlight = None;
    let j = &mut owner(s).jump;
    j.locked = false;
    j.active_version = None;
    j.filtered_by_rail = from_rail;
    set_filtered(s, true);
}

pub(super) fn set_filtered(s: &mut State, filtered: bool) {
    if !filtered {
        owner(s).jump.filtered_by_rail = false;
    }
    owner(s).jump.filtered = filtered;
}

fn gesture(s: &mut State) -> (bool, bool) {
    let t = owner(s);
    let observed = t.scroll.get();
    let previous = std::mem::replace(&mut t.jump.last, observed);
    let rail_moved = previous.rail != observed.rail;
    let transcript_moved = previous.transcript != observed.transcript;
    let last_rail = observed.wheel_last_rail.unwrap_or(observed.last_hand_rail);
    let mut view_changed = false;
    if transcript_moved {
        let j = &owner(s).jump;
        view_changed = j.filtered || j.retry.is_some();
        cancel_jump(s);
    }
    if rail_moved && (!transcript_moved || last_rail) {
        owner(s).jump.browse = true;
    } else if transcript_moved {
        owner(s).jump.browse = false;
    }
    (transcript_moved, view_changed)
}

pub(super) fn hand_scrolled(s: &mut State, rail: bool) {
    if rail {
        owner(s).jump.browse = true;
    } else {
        cancel_jump(s);
        owner(s).jump.browse = false;
    }
}

impl super::Timeline {
    fn transcript_moved(&self) -> bool {
        self.scroll.get().transcript != self.jump.last.transcript
    }

    pub(crate) fn resuming_search(&self, id: u64) -> bool {
        self.jump.resume_hit == Some(id) && !self.transcript_moved()
    }

    pub(crate) fn resume_centering(&mut self, id: u64) -> bool {
        // The search jump owns the passage until a gesture, even after its center command
        // has been consumed and before the viewport has reported its new position.
        if !self.jump.locked || self.jump.requested_active.is_some() || self.transcript_moved() {
            return false;
        }
        self.jump.resume_hit = Some(id);
        true
    }
}
