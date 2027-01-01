//! Page gestures, admission and installation for the visible conversation.
use super::*;
pub(crate) use crate::timeline::{announce_paging, cancel_page};
use crate::{
    State,
    chat::{reading::Reading, transcript::paints_message},
    transport::HistoryEdge,
};
use codenomad_client::recovery::demand::Target;
use rune::Tx;

pub(crate) fn older(s: &mut State) -> bool {
    let edge = s
        .transcript_display
        .timeline
        .page_retry
        .unwrap_or(HistoryEdge::Before);
    request_page(s, edge)
}

pub(crate) fn oldest(s: &mut State, tx: &mut Tx) -> bool {
    let reconnect_pending = s
        .reader
        .as_ref()
        .is_some_and(Reader::reconnect_sync_pending);
    if let Some(reader) = s.reader.as_mut().filter(|reader| reader.resuming_oldest()) {
        if reader.can_retry() && !s.stream_offline {
            reader.restart_resume();
            s.history_error = false;
            announce_paging(tx);
        }
        return true;
    }
    if s.reader.as_ref().is_some_and(|reader| {
        reader.resuming_latest()
            || s.can_older
                && (reader.is_resuming()
                    || reader.provisional()
                    || s.phase == crate::Phase::Loading)
    }) && !s.messages.is_empty()
        && !s.stream_offline
        && !s.phase.reconnecting()
        && !reconnect_pending
    {
        cancel_page(s);
        cancel_backfill(s, true);
        crate::timeline::cancel_jump(s);
        s.transcript_display.reading_mut().discard_passage();
        if let Some(reader) = &mut s.reader {
            reader.resume_oldest(s.transcript_display.reading());
            announce_paging(tx);
            return true;
        }
        return false;
    }
    if s.can_older {
        if s.phase.reconnecting()
            || reconnect_pending
            || s.phase == crate::Phase::Failed
            || s.stream_offline
        {
            return false;
        }
        cancel_page(s);
        cancel_backfill(s, true);
        if request_page(s, HistoryEdge::Oldest) {
            announce_paging(tx);
            return true;
        }
    } else if !s.messages.is_empty() {
        if !s.stream_offline && !s.phase.reconnecting() && !reconnect_pending {
            if s.transcript_display.timeline.page_retry.is_some() {
                s.history_error = false;
            }
            cancel_page(s);
        }
        crate::timeline::cancel_jump(s);
        let at_top = s.transcript_display.reading().at_top_settled();
        s.transcript_display.reading_mut().go_to_top();
        if s.reader.as_ref().is_some_and(Reader::defers_scroll) {
            // The local First action owns the next measured position, just like a wheel gesture.
            // If the viewport is already settled at 0.0, scroll_to_instant emits no offset update.
            let reading = s.transcript_display.reading();
            if at_top {
                reading.bump_manual_scroll();
            } else {
                reading.note_pending_manual_scroll();
            }
        }
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 0.0);
        return true;
    }
    false
}

pub(crate) fn request_page(s: &mut State, edge: HistoryEdge) -> bool {
    if s.paging
        || s.stream_offline
        || s.reader.as_ref().is_some_and(Reader::has_latest_preview)
        || !matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming) && s.reader.is_some()
        || !match edge {
            HistoryEdge::Before | HistoryEdge::Oldest => {
                s.can_older
                    && s.reader
                        .as_ref()
                        .is_none_or(|r| !r.reconnect_sync_pending())
            }
            HistoryEdge::After => s.history_detached && s.reader.is_some(),
        }
    {
        return false;
    }
    crate::timeline::cancel_jump(s);
    cancel_backfill(s, true);
    let (signal, cancelled) = bounded(1);
    let Some(commands) = s.commands.clone() else {
        return false;
    };
    let command = crate::transport::Command::Page(edge, cancelled.clone());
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
        s.transcript_display.reading_mut().discard_passage();
        let timeline = &mut s.transcript_display.timeline;
        timeline.page_retry = None;
        timeline.paging = Some((signal, edge));
        s.paging = true;
        s.history_error = false;
    }
    queued
}

pub(crate) fn fail_pending_page(s: &mut State) {
    let timeline = &mut s.transcript_display.timeline;
    if let Some((_ticket, edge)) = timeline.paging.take() {
        s.paging = false;
        s.history_error = true;
        timeline.page_retry = Some(edge);
    }
}

pub(crate) fn admit_page(
    s: &mut State,
    cancelled: &Receiver<()>,
    admit: impl FnOnce() -> bool,
) -> Option<HistoryEdge> {
    if cancelled.is_closed() {
        return None;
    }
    let (_ticket, edge) = s.transcript_display.timeline.paging.take()?;
    s.paging = false;
    let accepted = admit();
    // A read may have reached that end meanwhile: there is then nothing to offer again.
    let left = if edge == HistoryEdge::After {
        s.history_detached
    } else {
        s.can_older
    };
    s.history_error = !accepted && left;
    s.transcript_display.timeline.page_retry = s.history_error.then_some(edge);
    accepted.then_some(edge)
}

fn settle_navigation(reader: &mut Reader, phase: &mut crate::Phase) {
    if reader.is_settling() && *phase == crate::Phase::Streaming {
        *phase = crate::Phase::Ready;
    }
    reader.settling = false;
}

pub(crate) fn install_page(s: &mut State, page: crate::history::Page, edge: Option<HistoryEdge>) {
    if !page.rows.is_empty() || edge == Some(HistoryEdge::Oldest) {
        let visible = crate::chat::anchors::visible_rows(s);
        let anchor = match edge {
            Some(HistoryEdge::Oldest) => crate::chat::anchors::visible_slice(s, &page.rows)
                .iter()
                .find(|row| paints_message(s, row)),
            Some(HistoryEdge::After | HistoryEdge::Before) => {
                let page_ids: std::collections::HashSet<&str> =
                    page.rows.iter().map(|next| next.id.as_str()).collect();
                let overlap = |row: &&crate::history::Row| {
                    paints_message(s, row) && page_ids.contains(row.id.as_str())
                };
                if edge == Some(HistoryEdge::After) {
                    visible.iter().rev().find(overlap)
                } else {
                    visible.iter().find(overlap)
                }
            }
            None => None,
        };
        let bookmark = anchor.map(|anchor| Bookmark::Message {
            id: anchor.id.clone(),
            offset: 0.0,
        });
        s.attachments.cancel();
        s.history_detached = page.newer.is_some();
        if let Some(reader) = &mut s.reader {
            reader.clear_sync_undo();
            reader.install(s.history_detached);
            reader.note_filter_installed();
            if s.history_detached {
                // A historical window stops tail syncs, including the final one for this turn.
                settle_navigation(reader, &mut s.phase);
            }
            if let Some(bookmark) = bookmark {
                reader.anchor_in_place(bookmark);
            } else if edge == Some(HistoryEdge::Oldest) {
                reader.bookmark = Bookmark::Latest;
                reader.clear_scroll_restore_state();
                reader.pending_scroll = false;
                s.transcript_display.reading_mut().go_to_top();
            }
        }
        s.composer.clear_optimistic(None);
        s.messages = page.rows;
        s.transcript_display.messages.admit_window(&s.messages);
        s.transcript_display.note_session_candidates_changed();
        if s.history_detached {
            s.transcript_display.tool_clock.pause();
        } else {
            s.transcript_display.tool_clock.resume();
        }
        (s.composer.chat_hooks().reconcile)(s);
    }
    s.can_older = page.older.is_some();
    s.history_error = false;
    s.paging = false;
    cancel_page(s);
    crate::timeline::structure_changed(s);
    arm_backfill(s, true);
}

pub(crate) fn install_anchor(s: &mut State, page: crate::history::Page) {
    s.attachments.cancel();
    s.history_detached = page.newer.is_some();
    if s.conversation_stream_connected {
        s.stream_offline = false;
    }
    if s.phase == crate::Phase::Loading
        || (s.conversation_stream_connected && s.phase.reconnecting())
    {
        let running = s
            .reader
            .as_ref()
            .and_then(Reader::running)
            .unwrap_or(!s.history_detached && page.running);
        s.phase = if running {
            crate::Phase::Streaming
        } else {
            crate::Phase::Ready
        };
        s.loading_from_connected_workspace = false;
    }
    s.can_older = page.older.is_some();
    cancel_page(s);
    s.paging = false;
    s.history_error = false;
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
        reader.discard_deferred_sync();
        reader.clear_scroll_restore_state();
        reader.resume_pending = false;
        reader.pending_scroll = false;
        reader.install(s.history_detached);
        reader.note_filter_installed();
        settle_navigation(reader, &mut s.phase);
    }
    s.composer.clear_optimistic(None);
    s.composer
        .picker
        .set_attachments_supported(page.user_file_references);
    s.messages = page.rows;
    s.transcript_display.messages.admit_window(&s.messages);
    s.transcript_display.note_session_candidates_changed();
    (s.composer.chat_hooks().reconcile)(s);
    if s.history_detached {
        s.transcript_display.tool_clock.pause();
    } else {
        s.transcript_display.tool_clock.resume();
    }
    arm_backfill(s, true);
}

impl Reader {
    pub(crate) fn cancel_oldest_resume(&mut self, reading: &Reading, history_detached: bool) {
        if self.resuming_oldest() {
            let bookmark = reading.bookmark(history_detached);
            self.resume_watching(bookmark, reading);
        }
    }

    pub(crate) fn retarget_pending_resume(&mut self, message: &str, reading: &Reading) {
        if self.resume_pending {
            self.resume_watching(
                Bookmark::Message {
                    id: message.into(),
                    offset: 0.0,
                },
                reading,
            );
        }
    }

    pub(crate) fn await_pending_anchor(&mut self) {
        if self.resume_pending {
            let manual_seq = self.resume_manual_seq;
            self.resume_at(self.bookmark.clone(), Target::AwaitAnchor);
            self.resume_manual_seq = manual_seq;
        }
    }
}

pub(crate) fn retarget_pending_resume(s: &mut State, message: &str) {
    if let Some(reader) = &mut s.reader {
        reader.retarget_pending_resume(message, s.transcript_display.reading());
    }
}
