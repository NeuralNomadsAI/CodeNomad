//! Silent viewport-driven `Before` backfill when the loaded transcript leaves the viewport short.
use super::Reader;
use crate::{State, chat::reading::Bookmark, timeline::MAX_BACKFILL_PAGES};
use codenomad_client::{Receiver, bounded};
use rune::Tx;

fn eligible(s: &State) -> bool {
    crate::timeline::conversation_shown(s)
        && !s.screen.is_launcher()
        && s.can_older
        && !s.messages.is_empty()
        && s.messages.len() < codenomad_client::history::MAX_ROWS
        && !s.paging
        && !s.stream_offline
        && !s.history_error
        && matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
        && s.commands.is_some()
        && s.reader.as_ref().is_some_and(|r| {
            r.has_visible_window()
                && !r.provisional()
                && !r.has_latest_preview()
                && !r.reconnect_sync_pending()
                && !r.has_pending_scroll()
                && !r.has_sync_undo()
        })
        && !s.transcript_display.timeline.has_pending_jump()
        && !s.transcript_display.reading().has_pending_user_jump()
        && (!s.transcript_display.reading().restore_settling()
            || s.transcript_display.timeline.backfill.pages() > 0)
        && !s.transcript_display.reading().awaiting_wheel_replay()
}

pub(crate) fn arm_backfill(s: &mut State, reset_cycle: bool) {
    s.transcript_display.timeline.backfill.arm(reset_cycle);
}

pub(crate) fn cancel_backfill(s: &mut State, stop_cycle: bool) {
    s.transcript_display.timeline.backfill.cancel(stop_cycle);
}

fn request_backfill_older(s: &mut State) -> bool {
    if !eligible(s) {
        return false;
    }
    let Some(commands) = s.commands.clone() else {
        return false;
    };
    let (signal, cancelled) = bounded(1);
    let command = crate::transport::Command::BackfillOlder(cancelled.clone());
    let queued = match commands.try_send(command) {
        Ok(()) => true,
        Err(error) if error.is_full() => {
            let command = error.into_inner();
            crate::platform::spawn(async move {
                crate::platform::reads::cancellable(&cancelled, commands.send(command)).await;
            });
            true
        }
        Err(_) => false,
    };
    if queued {
        s.transcript_display.timeline.backfill.set_flight(signal);
    }
    queued
}

pub(crate) fn poll_backfill(s: &mut State, tx: &mut Tx) {
    let visible = crate::timeline::conversation_shown(s) && !s.screen.is_launcher();
    if visible {
        let vp_h = s
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .viewport[1];
        if vp_h.is_finite() && vp_h > 0.0 {
            let prev = s.transcript_display.timeline.backfill.last_viewport_h();
            if prev > 0.0 && vp_h > prev + 0.5 {
                s.transcript_display
                    .timeline
                    .backfill
                    .set_last_viewport_h(vp_h);
                s.transcript_display.timeline.backfill.rearm_on_growth();
            } else if (vp_h - prev).abs() > 0.5 {
                s.transcript_display
                    .timeline
                    .backfill
                    .set_last_viewport_h(vp_h);
            }
        }
    }
    if !visible || !eligible(s) {
        return;
    }
    let b = &mut s.transcript_display.timeline.backfill;
    if b.in_flight()
        || b.stopped()
        || b.pages() >= MAX_BACKFILL_PAGES
        || b.read_armed()
        || !b.pending_check()
    {
        return;
    }
    if b.needs_render() {
        tx.wake_after(std::time::Duration::ZERO);
        return;
    }
    b.set_read_armed(true);
    let scope = s.input_scope.clone();
    tx.read_scroll_offset("history", move |s: &mut State, at, tx| {
        s.transcript_display.timeline.backfill.set_read_armed(false);
        if !s.current_scope(&scope) || !eligible(s) {
            tx.live_only();
            return;
        }
        if s.transcript_display.reading().unreported_scroll(at) {
            tx.wake_after(std::time::Duration::ZERO);
            tx.live_only();
            return;
        }
        let Some(at) = at else {
            tx.live_only();
            return;
        };
        let b = &mut s.transcript_display.timeline.backfill;
        if b.needs_render() {
            tx.wake_after(std::time::Duration::ZERO);
            tx.live_only();
            return;
        }
        if !(at.viewport[1].is_finite() && at.viewport[1] > 0.0) {
            tx.live_only();
            return;
        }
        b.set_last_viewport_h(at.viewport[1]);
        b.clear_pending_check();
        let should_request =
            at.max[1] <= 0.5 && !b.stopped() && !b.in_flight() && b.pages() < MAX_BACKFILL_PAGES;
        if should_request {
            request_backfill_older(s);
        }
        tx.live_only();
    });
}

pub(crate) fn admit_backfill(
    s: &mut State,
    cancelled: &Receiver<()>,
    admit: impl FnOnce() -> bool,
) -> bool {
    if cancelled.is_closed() {
        return false;
    }
    let Some(_flight) = s.transcript_display.timeline.backfill.take_flight() else {
        return false;
    };
    let pos = s.transcript_display.timeline.history_viewport_scroll();
    let still_short = pos.viewport[1] > 0.0 && pos.max[1] <= 0.5;
    if !eligible(s) || !still_short {
        s.transcript_display.timeline.backfill.stop();
        return false;
    }
    let accepted = admit();
    if !accepted {
        s.transcript_display.timeline.backfill.stop();
    }
    accepted
}

pub(crate) fn fail_backfill(s: &mut State, cancelled: &Receiver<()>) {
    if !cancelled.is_closed()
        && s.transcript_display
            .timeline
            .backfill
            .take_flight()
            .is_some()
    {
        s.transcript_display.timeline.backfill.stop();
    }
}

pub(crate) fn install_backfill_older(s: &mut State, mut page: crate::history::Page) {
    let previous_ids: std::collections::HashSet<&str> =
        s.messages.iter().map(|row| row.id.as_str()).collect();
    let added_visible = page.rows.iter().any(|row| {
        !previous_ids.contains(row.id.as_str())
            && crate::chat::transcript::row_has_visible_content(s, row)
    });
    drop(previous_ids);
    let previous_rows = std::mem::take(&mut s.messages);
    for row in &previous_rows {
        if s.composer.is_optimistic(&row.id) && !page.rows.iter().any(|next| next.id == row.id) {
            page.rows.push(row.clone());
        }
    }
    let unchanged = crate::chat::events::reuse_unchanged_rows(&previous_rows, &mut page.rows);
    if !previous_rows.is_empty() && !unchanged && added_visible {
        let history_bounds = s.tool_diff_preferences.history_bounds.get();
        let cached_gap = s.history_detached || s.reader.as_ref().is_some_and(Reader::has_gap);
        let bookmark = s
            .transcript_display
            .reading()
            .live_bookmark(history_bounds, cached_gap);
        match bookmark {
            Bookmark::Message { id, offset } if page.rows.iter().any(|row| row.id == id) => {
                if let Some(reader) = &mut s.reader {
                    reader.anchor_in_place(Bookmark::Message { id, offset });
                }
            }
            Bookmark::Latest if !s.history_detached => {
                if let Some(reader) = &mut s.reader {
                    reader.anchor_in_place(Bookmark::Latest);
                }
            }
            _ => {}
        }
    }
    s.messages = page.rows;
    s.can_older = page.older.is_some();
    s.transcript_display.messages.admit_window(&s.messages);
    s.transcript_display.note_session_candidates_changed();
    (s.composer.chat_hooks().reconcile)(s);
    crate::timeline::structure_changed(s);
    s.revision += 1;
    let pages = s.transcript_display.timeline.backfill.bump_pages();
    if s.can_older
        && pages < MAX_BACKFILL_PAGES
        && s.messages.len() < codenomad_client::history::MAX_ROWS
    {
        arm_backfill(s, false);
    }
}
