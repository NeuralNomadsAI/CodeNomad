use super::{Timeline, conversation_shown, demanded, owner};
use crate::State;

impl Timeline {
    pub(crate) fn has_pending_alignment(&self) -> bool {
        self.jump.align.is_some()
    }

    pub(crate) fn has_pending_jump(&self) -> bool {
        self.jump.align.is_some() || self.jump.has_flight()
    }

    pub(crate) fn blocks_passage_reflow(&self) -> bool {
        let scroll = self.scroll.get();
        self.has_pending_jump()
            || scroll.transcript != self.jump.last.transcript
            || scroll.wheel_last_rail == Some(false)
    }
}

pub(super) fn on_rail_visibility_change(
    s: &mut State,
    tx: &mut rune::Tx,
    input_waiting: bool,
    instant: bool,
) {
    if s.paging
        || owner(s).has_pending_jump()
        || s.transcript_display.reading().has_pending_user_jump()
    {
        return;
    }
    let defer = input_waiting
        || owner(s).scroll.get().wheel_last_rail == Some(false)
        || s.transcript_display.reading().has_paging_key_at(tx.clock());
    if defer {
        defer_keep_passage(s, tx);
    } else {
        if instant {
            tx.instant();
        }
        crate::chat::reading::keep_passage(s, tx);
    }
}

pub(super) fn apply_width(s: &mut State, width: f32, tx: &mut rune::Tx) -> bool {
    if !width.is_finite() || width <= 0.0 {
        return false;
    }
    let t = owner(s);
    if t.width == width {
        return false;
    }
    let was_shown = t.rail_shown;
    t.width = width;
    let shown = demanded(s) && (owner(s).has_raw_markers || !owner(s).markers.is_empty());
    if !shown {
        owner(s).rail_bounds.0.set([0.0; 4]);
    }
    if shown != was_shown {
        owner(s).rail_shown = shown;
        let waiting = owner(s).poll_input_waiting || tx.input_waiting();
        on_rail_visibility_change(s, tx, waiting, true);
    }
    (s.wake)();
    true
}

pub(super) fn defer_keep_passage(s: &mut State, tx: &mut rune::Tx) {
    if s.paging
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::defers_scroll)
        || s.transcript_display.reading().awaiting_wheel_replay()
        || s.transcript_display.reading().has_pending_user_jump()
        || s.transcript_display.reading().has_paging_key_at(tx.clock())
        || owner(s).has_pending_jump()
    {
        return;
    }
    if s.transcript_display.reading().deferred_passage.is_none()
        && let Some(target) = crate::chat::reading::passage_target(s)
    {
        s.transcript_display
            .reading_mut()
            .arm_deferred_passage(target);
    }
    if s.transcript_display.reading().deferred_passage.is_some() {
        tx.wake_after(std::time::Duration::ZERO);
    }
}

pub(super) fn flush_deferred_keep_passage(
    s: &mut State,
    tx: &mut rune::Tx,
    input_waiting: bool,
) -> bool {
    let Some((key, offset)) = s.transcript_display.reading_mut().deferred_passage.take() else {
        return false;
    };
    let manual_seq = s
        .transcript_display
        .reading_mut()
        .take_deferred_passage_manual_seq();
    let on_conversation = conversation_shown(s);
    let deferring = s.paging
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::defers_scroll)
        || s.transcript_display.reading().awaiting_wheel_replay()
        || s.transcript_display.reading().has_pending_user_jump();
    let manual_moved = manual_seq
        .is_some_and(|seq| seq != s.transcript_display.reading().manual_scroll_seq())
        || s.transcript_display.reading().has_paging_key_at(tx.clock());
    let t = owner(s);
    let scroll = t.scroll.get();
    let scrolled = manual_moved
        || scroll.transcript != t.jump.last.transcript
        || scroll.wheel_last_rail == Some(false);
    if deferring || scrolled || !on_conversation || t.has_pending_jump() {
        return false;
    }
    if input_waiting {
        let reading = s.transcript_display.reading_mut();
        reading.deferred_passage = Some((key, offset));
        reading.restore_deferred_passage_manual_seq(manual_seq);
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    s.transcript_display.reading().note_programmatic_scroll();
    tx.scroll_key_to(key, offset);
    true
}
