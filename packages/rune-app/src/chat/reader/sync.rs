//! Event intake, deferred syncs, sync rollback snapshots and inbox settlement.

use super::{DeferredSync, ManualProbeWait, Reader, SyncUndo};
use crate::{
    State,
    chat::reading::{Bookmark, Reading},
    transport::Event,
};
use rune::Tx;
use std::sync::atomic::Ordering::SeqCst;

impl Reader {
    fn record_settled_inbox(&mut self, event: &Event) {
        if let Event::ReaderNavigation {
            page,
            fence,
            preview: false,
            ..
        } = event
            && fence.is_current()
        {
            self.settled_confirmations.extend(
                page.rows
                    .iter()
                    .filter(|row| row.role == "user")
                    .map(|row| row.id.clone()),
            );
            return;
        }
        match event {
            Event::Proven(_, _, page) => self.record_settled_inbox(page),
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Upsert(item)) => {
                self.settled_inbox.push(item.id.clone());
            }
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Delivery { id, .. })
            | Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(id)) => {
                self.settled_inbox.push(id.clone());
            }
            Event::Inbox {
                items,
                authoritative: true,
                ..
            } => {
                for item in items {
                    self.settled_inbox.push(item.id.clone());
                }
            }
            Event::Message(m) => {
                if m.role == "user" {
                    self.settled_confirmations.push(m.id.clone());
                }
            }
            Event::History(messages) => {
                for m in messages {
                    if m.role == "user" {
                        self.settled_confirmations.push(m.id.clone());
                    }
                }
            }
            Event::Sync(page) | Event::ReaderSync { page, .. } => {
                for m in &page.rows {
                    if m.role == "user" {
                        self.settled_confirmations.push(m.id.clone());
                    }
                }
            }
            Event::GuardedReaderSync { page, fence, .. } if fence.is_current() => {
                for m in &page.rows {
                    if m.role == "user" {
                        self.settled_confirmations.push(m.id.clone());
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn discard_deferred_sync(&mut self) {
        if let Some(deferred) = self.deferred_sync.take() {
            self.record_settled_inbox(&deferred.event);
        }
    }

    pub(crate) fn drain(&mut self) {
        while let Ok((_, _, event)) = self.events.try_recv() {
            self.record_settled_inbox(&event);
        }
    }

    pub(crate) fn drain_settled_inbox(&mut self) -> Vec<String> {
        if self.hidden {
            self.drain();
        }
        std::mem::take(&mut self.settled_inbox)
    }

    pub(crate) fn drain_settled_confirmations(&mut self) -> Vec<String> {
        if self.hidden {
            self.drain();
        }
        std::mem::take(&mut self.settled_confirmations)
    }

    pub(crate) fn retire_for_prompt_receipt(&mut self) {
        self.request.publish(None);
        self.sync_undo = None;
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
    }

    pub(crate) fn take_departed_prompt_evidence(&mut self, id: &str, role: &str) -> bool {
        let matches = |event: &Event| crate::chat::events::confirms_prompt(event, id, role);
        let mut confirmed = self
            .deferred_sync
            .take()
            .is_some_and(|sync| matches(&sync.event));
        if role == "user" {
            confirmed |= self
                .settled_inbox
                .iter()
                .chain(&self.settled_confirmations)
                .any(|seen| seen == id);
        }
        while let Ok((_, _, event)) = self.events.try_recv() {
            confirmed |= matches(&event);
        }
        confirmed
    }

    pub(crate) fn stop_content(&mut self) {
        self.prefetched = None;
        self.fast_tail = None;
        self.fast_tail_preview = false;
        self.hidden = true;
        self.settling = false;
        self.pending_scroll = false;
        self.last_taken = None;
        self.discard_deferred_sync();
        self.sync_undo = None;
        self.awaiting_manual_probe = ManualProbeWait::Idle;
        self.generation = self.request.publish(None);
        self.drain();
    }

    pub(crate) fn clear_sync_undo(&mut self) {
        self.sync_undo = None;
    }

    pub(crate) fn has_sync_undo(&self) -> bool {
        self.sync_undo.is_some()
    }

    pub(crate) fn sync_undo_anchor(&self) -> Option<(u64, f32, f32, Bookmark)> {
        self.sync_undo.as_ref().map(|undo| {
            (
                undo.saved_seq,
                undo.saved_offset,
                undo.saved_max,
                undo.bookmark.clone(),
            )
        })
    }

    pub(crate) fn sync_undo_contains(
        &self,
        id: &str,
        queue_items: &[codenomad_client::inbox::QueuedPrompt],
    ) -> bool {
        self.sync_undo.as_ref().is_some_and(|undo| {
            undo.messages.iter().any(|row| row.id == id)
                || (!undo.history_detached && queue_items.iter().any(|item| item.id == id))
        })
    }

    pub(crate) fn can_undo_sync(&self, wants_older: bool, wants_newer: bool) -> bool {
        self.sync_undo.as_ref().is_some_and(|undo| {
            (wants_older && undo.trimmed_older) || (wants_newer && undo.trimmed_newer)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn save_sync_undo(
        &mut self,
        page: crate::history::Page,
        version: u64,
        messages: Vec<crate::history::Row>,
        can_older: bool,
        history_detached: bool,
        trimmed_older: bool,
        trimmed_newer: bool,
        saved_bookmark: Option<Bookmark>,
        saved_scroll: (u64, f32, f32),
        clock: Option<f64>,
    ) {
        let Some((generation, connection)) = self.last_taken else {
            return;
        };
        if generation != self.generation || connection != self.connection.load(SeqCst) {
            return;
        }
        self.sync_undo = Some(Box::new(SyncUndo {
            generation,
            connection,
            page,
            version,
            bookmark: saved_bookmark.unwrap_or_else(|| self.bookmark.clone()),
            bookmark_width: self.bookmark_width,
            width_grew_while_deferred: self.width_grew_while_deferred,
            resume_manual_seq: self.resume_manual_seq,
            gap: self.gap,
            messages,
            can_older,
            history_detached,
            trimmed_older,
            trimmed_newer,
            saved_seq: saved_scroll.0,
            saved_offset: saved_scroll.1,
            saved_max: saved_scroll.2,
            age: 0,
            last_clock: clock,
        }));
    }

    /// A proof is held only while its own page is dispatched.
    fn open_proof(&mut self, event: Event) -> Event {
        let (proof, event) = match event {
            Event::Proven(fence, stamp, page) => (Some(Box::new((fence, stamp))), *page),
            event => (None, event),
        };
        self.read_proof = proof;
        event
    }

    pub(crate) fn take_next(
        &mut self,
        defer_sync: bool,
        reading: &Reading,
        history_bounds: [f32; 4],
        cached_gap: bool,
        clock: Option<f64>,
    ) -> Option<Event> {
        self.last_taken = None;
        let hold_initial_sync =
            defer_sync && self.provisional.is_some() && self.awaiting_first_draw().is_some();
        if let Some(mut deferred) = self.deferred_sync.take() {
            if !self.hidden
                && deferred.generation == self.generation
                && deferred.connection == self.connection.load(SeqCst)
            {
                if hold_initial_sync {
                    self.deferred_sync = Some(deferred);
                    return None;
                }
                if !defer_sync || !self.resume_pending {
                    self.last_taken = Some((deferred.generation, deferred.connection));
                    return Some(self.open_proof(deferred.event));
                }
                let scroll_seq = reading.scroll_seq();
                if reading.awaiting_wheel_replay() {
                    deferred.last_clock = clock;
                    deferred.last_seq = scroll_seq;
                    self.deferred_sync = Some(deferred);
                    return None;
                }
                if clock.is_some()
                    && deferred.last_clock == clock
                    && scroll_seq == deferred.last_seq
                {
                    self.deferred_sync = Some(deferred);
                    return None;
                }
                let seq_ready = scroll_seq >= deferred.min_seq;
                let ready = seq_ready
                    && (reading.top_is_fresh()
                        || reading
                            .live_bookmark_fresh(history_bounds, cached_gap)
                            .is_some());
                if ready || deferred.stage >= 4 {
                    self.last_taken = Some((deferred.generation, deferred.connection));
                    return Some(self.open_proof(deferred.event));
                }
                deferred.stage += 1;
                deferred.last_clock = clock;
                deferred.last_seq = scroll_seq;
                self.deferred_sync = Some(deferred);
                return None;
            }
            self.record_settled_inbox(&deferred.event);
        }
        while let Ok((generation, connection, event)) = self.events.try_recv() {
            if !self.hidden
                && generation == self.generation
                && connection == self.connection.load(SeqCst)
            {
                if (hold_initial_sync || defer_sync && self.resume_pending)
                    && matches!(
                        event,
                        Event::ReaderSync { .. }
                            | Event::Proven(..)
                            | Event::GuardedReaderSync { .. }
                            | Event::ReaderNavigation { preview: false, .. }
                    )
                {
                    self.deferred_sync = Some(Box::new(DeferredSync {
                        generation,
                        connection,
                        event,
                        stage: 0,
                        min_seq: 0,
                        last_clock: clock,
                        last_seq: reading.scroll_seq(),
                    }));
                    return None;
                }
                self.last_taken = Some((generation, connection));
                return Some(self.open_proof(event));
            }
            self.record_settled_inbox(&event);
        }
        None
    }

    pub(crate) fn has_deferred_sync(&self) -> bool {
        self.deferred_sync.is_some()
    }

    pub(crate) fn defer_sync_until(&mut self, min_seq: u64) {
        if let Some(deferred) = &mut self.deferred_sync {
            deferred.min_seq = deferred.min_seq.max(min_seq);
            deferred.stage = 0;
        }
    }
}

pub(crate) fn expire_sync_undo(s: &mut State, clock: f64) {
    let awaiting_replay = s.transcript_display.reading().awaiting_wheel_replay();
    let keep_probe = s.transcript_display.reading().keeps_sync_undo_alive();
    let keep_gesture = s
        .transcript_display
        .reading()
        .keeps_sync_undo_for_gesture(clock);
    let conversation_visible = crate::timeline::conversation_shown(s);
    if let Some(reader) = &mut s.reader
        && let Some(undo) = &mut reader.sync_undo
    {
        if undo.last_clock == Some(clock) {
            return;
        }
        if conversation_visible && (reader.pending_scroll || keep_gesture || awaiting_replay) {
            undo.last_clock = Some(clock);
            return;
        }
        if !keep_probe || undo.age >= 1 {
            reader.sync_undo = None;
        } else {
            undo.age += 1;
            undo.last_clock = Some(clock);
        }
    }
}

pub(crate) fn undo_sync_for_manual_scroll(s: &mut State, min_scroll_seq: u64, tx: &mut Tx) -> bool {
    let Some(undo) = s.reader.as_mut().and_then(|reader| reader.sync_undo.take()) else {
        return false;
    };
    s.transcript_display.reading_mut().clear_sync_undo_gesture();
    let manual_seq = s.transcript_display.reading().manual_scroll_seq();
    let scroll_seq = s.transcript_display.reading().scroll_seq();
    s.messages = undo.messages;
    s.transcript_display.messages.revoke_window();
    s.transcript_display.note_session_candidates_changed();
    s.can_older = undo.can_older;
    s.history_detached = undo.history_detached;
    (s.composer.chat_hooks().reconcile)(s);
    if let Some(reader) = &mut s.reader {
        reader.bookmark = undo.bookmark;
        reader.bookmark_width = undo.bookmark_width;
        reader.width_grew_while_deferred = undo.width_grew_while_deferred;
        reader.resume_manual_seq = Some(undo.resume_manual_seq.unwrap_or(manual_seq));
        reader.gap = undo.gap;
        reader.resume_pending = true;
        reader.pending_scroll = false;
        reader.reconciled_manual_scroll = false;
        reader.awaiting_manual_probe = ManualProbeWait::Idle;
        reader.discard_deferred_sync();
        reader.deferred_sync = Some(Box::new(DeferredSync {
            generation: undo.generation,
            connection: undo.connection,
            event: Event::ReaderSync {
                page: undo.page,
                version: undo.version,
            },
            stage: 0,
            min_seq: min_scroll_seq,
            last_clock: Some(tx.clock()),
            last_seq: scroll_seq,
        }));
    }
    tx.wake_after(std::time::Duration::ZERO);
    true
}

pub(crate) fn settle_discarded_inbox(s: &mut State) -> bool {
    let Some((inbox_ids, confirmation_ids)) = s.reader.as_mut().map(|reader| {
        (
            reader.drain_settled_inbox(),
            reader.drain_settled_confirmations(),
        )
    }) else {
        return false;
    };
    let mut changed = false;
    for id in inbox_ids {
        changed |= (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &id);
        if s.composer.is_optimistic(&id) {
            s.composer.clear_optimistic(Some(&id));
            if let Some(index) = s.messages.iter().position(|row| row.id == id) {
                s.messages.remove(index);
                s.transcript_display.note_session_candidates_changed();
                s.revision += 1;
                changed = true;
            }
        }
    }
    for id in confirmation_ids {
        changed |= (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &id);
    }
    changed
}
