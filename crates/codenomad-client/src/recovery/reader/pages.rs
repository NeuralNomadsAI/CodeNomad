//! Explicit navigation on the same generation-fenced reader lane.
use super::{
    Lane, Reader, Turn, dedup,
    events::reader_event,
    fence::{Fence, PageFailure, read_fenced},
};
use crate::{
    Receiver, history,
    recovery::authentication::expire_reading,
    runtime::Instant,
    transport::{Event, HistoryEdge},
};
use serde_json::Value;
use std::{sync::atomic::Ordering::SeqCst, time::Duration};

impl Reader {
    pub(super) fn restore_cancelled_sync_flight(&mut self, was_streaming_reconcile: Option<bool>) {
        if let Some(was_reconcile) = was_streaming_reconcile
            && !self.dirty
            && !self.historical
            && !self.parked
        {
            self.dirty = true;
            self.streaming_reconcile = was_reconcile;
            self.quiet =
                Instant::now() + Duration::from_millis(if was_reconcile { 1500 } else { 100 });
        }
    }

    pub(in crate::recovery) async fn page(
        &mut self,
        lane: &Lane<'_>,
        opened: bool,
        edge: HistoryEdge,
        cancel: Option<&Receiver<()>>,
    ) -> history::Result<Turn> {
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        let failed = || {
            cancel
                .cloned()
                .map_or(Event::PagingFailed, Event::PageFailed)
        };
        let target = match edge {
            HistoryEdge::Before => self.older.clone(),
            HistoryEdge::After => self.newer.clone(),
            HistoryEdge::Oldest => Some(serde_json::json!({"kind":"oldest"})),
        };
        let disjoint = edge == HistoryEdge::Oldest;
        if let Some(target) = target.filter(|_| {
            self.active_reader
                && opened
                // Neighbor cursors describe the resident window; endpoints have no overlap to prove.
                // While a reply is being written the window waits for its next sync, but stays valid.
                && (disjoint
                    || (!self.dirty && !self.sync_flight.as_ref().is_some_and(|f| !f.was_streaming_reconcile))
                    || self.streaming_reconcile
                    || self.historical)
                && wire.upstream.load(SeqCst)
        }) {
            let cancelled_flight = self.sync_flight.as_ref().map(|f| f.was_streaming_reconcile);
            self.invalidate_sync_flight();
            let revision = wire.history_revision.load(SeqCst);
            let stamp = wire.version.load(SeqCst);
            let Some(page) = crate::timeline::until_cancelled(
                cancel,
                read_fenced(
                    backend,
                    reading,
                    self.generation,
                    wire,
                    Fence::History(revision),
                    backend.read_window(target.clone()),
                ),
            )
            .await
            else {
                if self.active_reader
                    && !wire.history_current(revision)
                    && !wire.placement_closed()
                    && !cancel.is_some_and(Receiver::is_closed)
                {
                    self.dirty = true;
                    self.quiet = Instant::now() + Duration::from_millis(100);
                    reader_event(reading, self.generation, out, wake, failed()).await;
                } else {
                    self.restore_cancelled_sync_flight(cancelled_flight);
                }
                return Ok(Turn::Next);
            };
            match page {
                Ok((mut page, errors)) if wire.history_current(revision) => {
                    if advances(&page, edge, &target)
                        && history::edge_page(&page, &self.resident, edge).is_ok()
                    {
                        let raw_rows = (!self.owed_tools.is_empty()
                            || !self.frozen_tools.is_empty())
                        .then(|| page.rows.clone());
                        crate::content::merge_page_if_needed(&self.resident, &mut page.rows);
                        if !crate::timeline::page_offer(
                            cancel,
                            &page,
                            wire,
                            revision,
                            None,
                            async |event| {
                                reader_event(reading, self.generation, out, wake, event).await
                            },
                        )
                        .await
                        {
                            self.restore_cancelled_sync_flight(cancelled_flight);
                            return Ok(Turn::Next);
                        }
                        errors.publish(backend);
                        if disjoint || !page.rows.is_empty() {
                            self.anchored = None;
                            let reordered = !history::order_consistent(&self.resident, &page.rows);
                            self.historical = page.newer.is_some();
                            self.fence = stamp;
                            self.overlap_snapshot = std::mem::take(&mut self.overlap_snapshot)
                                .renewed(&page.rows, &self.resident);
                            let next_resident = if cancel.is_some() {
                                std::mem::take(&mut page.rows)
                            } else {
                                page.rows.clone()
                            };
                            self.replace_resident(next_resident);
                            self.first = self
                                .resident
                                .first()
                                .map(|r| (r.id.clone(), self.resident.len()));
                            self.known = self.resident.iter().map(|r| r.id.clone()).collect();
                            self.owed.retain(|(id, _)| self.known.contains(id));
                            if let Some(raw_rows) = raw_rows.as_deref() {
                                self.owed_tools.retain(|(id, call), _| {
                                    self.known.contains(id)
                                        && !dedup::tool_settled(raw_rows, id, call)
                                });
                                self.frozen_tools.retain(|(id, call), _| {
                                    self.known.contains(id)
                                        && !dedup::tool_settled(raw_rows, id, call)
                                });
                            }
                            let removed =
                                dedup::drain_resident_inbox_overlaps(&mut self.inbox, &self.known);
                            if !removed.is_empty() {
                                self.schedule_inbox_sync(Duration::from_millis(100));
                                for id in removed {
                                    let _ = reader_event(
                                        reading,
                                        self.generation,
                                        out,
                                        wake,
                                        Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)),
                                    )
                                    .await;
                                }
                            }
                            if !self.historical && !wire.valid(stamp) {
                                self.dirty = true;
                                self.quiet = Instant::now();
                            } else if !self.historical
                                && (reordered || self.needs_settlement())
                                && !self.dirty
                            {
                                self.dirty = true;
                                self.quiet = Instant::now() + Duration::from_millis(100);
                            }
                        }
                        self.older = page.older.clone();
                        self.newer = page.newer.clone();
                        self.restore_cancelled_sync_flight(cancelled_flight);
                        if cancel.is_none() {
                            reader_event(reading, self.generation, out, wake, Event::Older(page))
                                .await;
                        }
                    } else {
                        if !self.historical && !self.parked {
                            self.dirty = true;
                            self.quiet = Instant::now();
                        }
                        reader_event(reading, self.generation, out, wake, failed()).await;
                    }
                }
                Ok(_) | Err(PageFailure::StreamClosed) => {
                    self.dirty = true;
                    self.quiet = Instant::now() + Duration::from_millis(100);
                    reader_event(reading, self.generation, out, wake, failed()).await;
                }
                Err(PageFailure::AuthenticationExpired) => {
                    expire_reading(reading, wire, out).await;
                    return Ok(Turn::AuthenticationExpired);
                }
                Err(PageFailure::Read(_)) => {
                    self.restore_cancelled_sync_flight(cancelled_flight);
                    reader_event(reading, self.generation, out, wake, failed()).await;
                }
            }
        } else if self.active_reader {
            reader_event(reading, self.generation, out, wake, failed()).await;
        }
        Ok(Turn::Process)
    }

    pub(in crate::recovery) async fn anchor(
        &mut self,
        lane: &Lane<'_>,
        opened: bool,
        jump: crate::timeline::Jump,
    ) -> Turn {
        if jump.cancelled.is_closed() {
            return Turn::Next;
        }
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        if !self.active_reader || !opened || !wire.upstream.load(SeqCst) {
            reader_event(
                reading,
                self.generation,
                out,
                wake,
                Event::AnchorFailed(jump.ticket),
            )
            .await;
            return Turn::Next;
        }
        let cancelled_flight = self.sync_flight.as_ref().map(|f| f.was_streaming_reconcile);
        self.invalidate_sync_flight();
        match jump
            .offer(backend, &self.resident, wire, async |event| {
                reader_event(reading, self.generation, out, wake, event).await
            })
            .await
        {
            crate::timeline::JumpOffer::Loaded(page, raw_rows, stamp) => {
                self.historical = page.newer.is_some();
                self.fence = stamp;
                self.first = page
                    .rows
                    .first()
                    .map(|row| (row.id.clone(), page.rows.len()));
                self.older = page.older.clone();
                self.newer = page.newer.clone();
                self.known = page.rows.iter().map(|row| row.id.clone()).collect();
                self.replace_resident(page.rows);
                self.owed.retain(|(id, _)| self.known.contains(id));
                self.owed_tools.retain(|(id, call), _| {
                    self.known.contains(id) && !dedup::tool_settled(&raw_rows, id, call)
                });
                self.frozen_tools.retain(|(id, call), _| {
                    self.known.contains(id) && !dedup::tool_settled(&raw_rows, id, call)
                });
                let removed = dedup::drain_resident_inbox_overlaps(&mut self.inbox, &self.known);
                if !removed.is_empty() {
                    self.schedule_inbox_sync(std::time::Duration::from_millis(100));
                    for id in removed {
                        let _ = reader_event(
                            reading,
                            self.generation,
                            out,
                            wake,
                            Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)),
                        )
                        .await;
                    }
                }
                self.anchored = None;
                self.unreadable = false;
                self.unpark();
                if !self.historical && !wire.valid(stamp) {
                    self.dirty = true;
                    self.quiet = crate::runtime::Instant::now();
                } else if !self.historical && self.needs_settlement() {
                    self.dirty = true;
                    self.quiet =
                        crate::runtime::Instant::now() + std::time::Duration::from_millis(100);
                } else {
                    self.dirty = false;
                }
                self.restore_cancelled_sync_flight(cancelled_flight);
                Turn::Next
            }
            crate::timeline::JumpOffer::Failed => {
                self.restore_cancelled_sync_flight(cancelled_flight);
                Turn::Next
            }
            crate::timeline::JumpOffer::AuthenticationExpired => {
                expire_reading(reading, wire, out).await;
                Turn::AuthenticationExpired
            }
        }
    }
}

pub(super) fn advances(page: &history::Page, edge: HistoryEdge, target: &Value) -> bool {
    match edge {
        HistoryEdge::Before => page.older.as_ref() != Some(target),
        HistoryEdge::After => page.newer.as_ref() != Some(target),
        HistoryEdge::Oldest => true,
    }
}

#[cfg(test)]
#[test]
fn a_neighbor_repeating_its_requested_cursor_is_not_admitted() {
    let before = serde_json::json!({"kind":"before","messageID":"m"});
    let after = serde_json::json!({"kind":"after","messageID":"m"});
    let mut page = history::Page {
        rows: vec![],
        older: Some(before.clone()),
        newer: Some(after.clone()),
        running: false,
        user_file_references: false,
    };
    assert!(!advances(&page, HistoryEdge::Before, &before));
    assert!(!advances(&page, HistoryEdge::After, &after));
    page.newer = None;
    assert!(advances(&page, HistoryEdge::After, &after));
}

#[cfg(test)]
#[test]
fn endpoint_demands_keep_pending_execution_settlement_and_the_oldest_target() {
    use super::ReadingLane;
    use crate::recovery::demand;
    let mut reader = Reader::new();
    let (request, demand) = demand::open();
    let lane = ReadingLane {
        demand,
        events: crate::bounded(1).0,
        connection: Default::default(),
        on_session_deleted: None,
        revoked: Default::default(),
    };
    reader.historical = true;
    reader.execution_settlement = 3;
    reader.execution_ended_at = Some(42);
    for target in [
        demand::Target::Latest,
        demand::Target::Oldest,
        demand::Target::Latest,
    ] {
        request.publish(Some(target));
        reader.demand(Some(&lane));
        assert_eq!(reader.execution_settlement, 3);
        assert_eq!(reader.execution_ended_at, Some(42));
    }
    request.publish(Some(demand::Target::Oldest));
    reader.demand(Some(&lane));
    reader.clear_window_on_revert();
    assert_eq!(reader.anchored, Some(demand::Target::Oldest));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn dirty_live_window_accepts_a_disjoint_oldest_page_but_not_its_neighbor_cursor() {
    use crate::{Wake, stream};
    use std::sync::Arc;
    let target = serde_json::json!({"kind":"oldest"});
    crate::timeline::tests::http_probe(
        vec![(
            "POST /api/workspaces/workspace/session-history/window HTTP/1.1",
            Some(serde_json::json!({"sessionID":"session","target":target})),
            serde_json::json!({"status":"window","messages":[
                {"id":"old-hidden","type":"synthetic"},
                {"id":"old-prompt","type":"user","text":"First prompt"}
            ],"older":null,"newer":{"kind":"after","messageID":"old-prompt"},"latest":false}),
            false,
        )],
        async |backend, _| {
            let mut reader = Reader::new();
            reader.resident.push(
                history::decode_message(&serde_json::json!({
                    "id":"live","type":"user","text":"Tail"
                }))
                .unwrap()
                .into(),
            );
            reader.older = Some(serde_json::json!({"kind":"before","messageID":"live"}));
            let wire = Arc::new(stream::State::default());
            wire.alive.store(true, SeqCst);
            wire.upstream.store(true, SeqCst);
            let (_in, rx) = crate::bounded(2);
            let (out, events) = crate::bounded(2);
            let wake: Wake = Arc::new(|| {});
            let lane = Lane {
                backend: &backend,
                reading: None,
                rx: &rx,
                wire: &wire,
                out: &out,
                wake: &wake,
            };
            reader
                .page(&lane, true, HistoryEdge::Before, None)
                .await
                .unwrap();
            assert!(matches!(events.try_recv(), Ok(Event::PagingFailed)));
            reader
                .page(&lane, true, HistoryEdge::Oldest, None)
                .await
                .unwrap();
            assert!(matches!(events.try_recv(), Ok(Event::Older(_))));
            assert!(reader.historical);
            assert!(reader.older.is_none());
            assert_eq!(reader.resident[1].id, "old-prompt");
        },
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn older_messages_load_while_a_reply_is_being_written() {
    use crate::{Wake, stream};
    use std::sync::Arc;
    let target = serde_json::json!({"kind":"before","messageID":"live"});
    crate::timeline::tests::http_probe(
        vec![(
            "POST /api/workspaces/workspace/session-history/window HTTP/1.1",
            Some(serde_json::json!({"sessionID":"session","target":target})),
            serde_json::json!({"status":"window","messages":[
                {"id":"old","type":"user","text":"Earlier"},
                {"id":"live","type":"user","text":"Tail"}
            ],"older":null,"newer":{"kind":"after","messageID":"live"},"latest":false}),
            false,
        )],
        async |backend, _| {
            let mut reader = Reader::new();
            reader.resident.push(
                history::decode_message(&serde_json::json!({
                    "id":"live","type":"user","text":"Tail"
                }))
                .unwrap()
                .into(),
            );
            reader.older = Some(target.clone());
            reader.streaming_reconcile = true;
            let wire = Arc::new(stream::State::default());
            wire.alive.store(true, SeqCst);
            wire.upstream.store(true, SeqCst);
            let (_in, rx) = crate::bounded(2);
            let (out, events) = crate::bounded(2);
            let wake: Wake = Arc::new(|| {});
            let lane = Lane {
                backend: &backend,
                reading: None,
                rx: &rx,
                wire: &wire,
                out: &out,
                wake: &wake,
            };
            reader
                .page(&lane, true, HistoryEdge::Before, None)
                .await
                .unwrap();
            assert!(matches!(events.try_recv(), Ok(Event::Older(_))));
            assert_eq!(reader.resident[0].id, "old");
        },
    );
}
