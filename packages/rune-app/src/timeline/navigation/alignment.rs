use super::super::{conversation_shown, owner, search_hit::Landing};
use super::{Alignment, refuse_filtered};
use crate::State;
use rune::Tx;

pub(crate) fn restore_search(s: &mut State) {
    let t = owner(s);
    let moved = t.transcript_moved();
    let resume_hit = t.jump.resume_hit.take();
    let Some(hit) = s.transcript_display.search_highlight.as_mut() else {
        return;
    };
    if (!std::mem::take(&mut hit.restore_pending) && resume_hit != Some(hit.id)) || moved {
        return;
    }
    let hit = hit.clone();
    owner(s).jump.align = None;
    let landing = {
        let visible = s.transcript_display.messages.visible(&s.messages);
        let infer = if s.history_detached { &[] } else { visible };
        if let Some(row) = visible.iter().find(|row| row.id == hit.message) {
            hit.landing(s, infer, row, s.transcript_display.message_steps(&row.id))
        } else if s.messages.iter().any(|row| row.id == hit.message) {
            Landing::Filtered
        } else {
            Landing::Missing
        }
    };
    match landing {
        Landing::Visible(key, steps) => {
            s.transcript_display
                .reveal_parts(&hit.message, steps, &mut s.revision);
            s.transcript_display.mark_search_revealed(&key);
            s.transcript_display.reading_mut().discard_passage();
            let j = &mut owner(s).jump;
            j.align = Some(Alignment::Row(hit.message, key, Some(hit.id)));
            j.requested_active = None;
            j.locked = true;
            j.active_version = None;
        }
        Landing::Filtered => refuse_filtered(s),
        Landing::Missing => {
            s.transcript_display.search_highlight = None;
            let j = &mut owner(s).jump;
            j.locked = false;
            j.active_version = None;
        }
    }
}

pub(in crate::timeline) fn apply_alignment(s: &mut State, tx: &mut Tx) -> bool {
    let Some(alignment) = owner(s).jump.align.take() else {
        return false;
    };
    if !matches!(alignment, Alignment::Row(_, _, None))
        && s.reader
            .as_ref()
            .is_some_and(|reader| reader.has_pending_scroll())
    {
        owner(s).jump.align = Some(alignment);
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    let (message, key, hit) = match alignment {
        Alignment::Row(message, key, hit) => (message, key, hit),
        Alignment::Center { hit, clock } => {
            if !conversation_shown(s) {
                return false;
            }
            if clock == tx.clock() || tx.input_waiting() {
                owner(s).jump.align = Some(alignment);
                tx.wake_after(std::time::Duration::ZERO);
                return false;
            }
            let Some(target) = s
                .transcript_display
                .search_highlight
                .as_ref()
                .filter(|h| h.id == hit)
            else {
                return false;
            };
            tx.scroll_center_in_instant(
                "history",
                &format!("{}/history-search-match", target.message),
            );
            let reading = s.transcript_display.reading_mut();
            reading.discard_passage();
            reading.note_programmatic_scroll();
            return true;
        }
    };
    tx.instant();
    tx.scroll_key_to(
        if key == message {
            key
        } else {
            format!("{message}/{key}")
        },
        0.0,
    );
    if let Some(hit) = hit {
        // The row scroll wins this layout pass. Center its mounted match on the next frame.
        owner(s).jump.align = Some(Alignment::Center {
            hit,
            clock: tx.clock(),
        });
        tx.wake_after(std::time::Duration::ZERO);
    }
    s.transcript_display
        .reading_mut()
        .note_programmatic_scroll();
    s.transcript_display.reading_mut().hold(message);
    true
}
