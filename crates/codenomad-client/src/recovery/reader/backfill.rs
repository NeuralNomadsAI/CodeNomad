//! Silent viewport-driven `Before` backfill that prepends older rows without dropping the tail.
use super::{
    Lane, Reader, Turn, dedup,
    events::reader_event,
    fence::{Fence, PageFailure, read_fenced},
    pages::advances,
};
use crate::{
    Receiver, history,
    recovery::authentication::expire_reading,
    transport::{Event, HistoryEdge},
};
use std::{sync::atomic::Ordering::SeqCst, time::Duration};

impl Reader {
    pub(in crate::recovery) async fn backfill_older(
        &mut self,
        lane: &Lane<'_>,
        opened: bool,
        cancel: Receiver<()>,
    ) -> history::Result<Turn> {
        if cancel.is_closed() {
            return Ok(Turn::Next);
        }
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        let fail = || Event::OlderBackfillFailed(cancel.clone());
        let target = self.older.clone().filter(|_| {
            self.active_reader
                && !self.parked
                && !self.unreadable
                && self.anchored.is_none()
                && opened
                && !self.resident.is_empty()
                && self.resident.len() < history::MAX_ROWS
                && self.totals.within_limits().is_ok()
                && ((!self.dirty
                    && !self
                        .sync_flight
                        .as_ref()
                        .is_some_and(|f| !f.was_streaming_reconcile))
                    || self.streaming_reconcile
                    || self.historical)
                && wire.upstream.load(SeqCst)
        });
        let Some(target) = target else {
            if self.active_reader {
                reader_event(reading, self.generation, out, wake, fail()).await;
            }
            return Ok(Turn::Process);
        };
        let cancelled_flight = self.sync_flight.as_ref().map(|f| f.was_streaming_reconcile);
        self.invalidate_sync_flight();
        let revision = wire.history_revision.load(SeqCst);
        let Some(page) = crate::timeline::until_cancelled(
            Some(&cancel),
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
            self.restore_cancelled_sync_flight(cancelled_flight);
            if self.active_reader && !cancel.is_closed() {
                reader_event(reading, self.generation, out, wake, fail()).await;
            }
            return Ok(Turn::Next);
        };
        match page {
            Ok((older_page, errors)) if wire.history_current(revision) => {
                let valid = advances(&older_page, HistoryEdge::Before, &target)
                    && history::edge_page(&older_page, &self.resident, HistoryEdge::Before).is_ok();
                let joined = valid
                    .then(|| history::join(&older_page.rows, &self.resident))
                    .transpose()
                    .ok()
                    .flatten()
                    .filter(|rows| rows.len() > self.resident.len() || older_page.older.is_none());
                let Some(joined) = joined else {
                    self.restore_cancelled_sync_flight(cancelled_flight);
                    reader_event(reading, self.generation, out, wake, fail()).await;
                    return Ok(Turn::Process);
                };
                let mut offered = history::Page {
                    rows: joined,
                    older: older_page.older,
                    newer: self.newer.clone(),
                    running: self.busy,
                    user_file_references: older_page.user_file_references,
                };
                if !crate::timeline::backfill_offer(
                    &cancel,
                    &offered,
                    wire,
                    revision,
                    async |event| reader_event(reading, self.generation, out, wake, event).await,
                )
                .await
                {
                    self.restore_cancelled_sync_flight(cancelled_flight);
                    return Ok(Turn::Next);
                }
                errors.publish(backend);
                let added = offered.rows.len().saturating_sub(self.resident.len());
                let prev_server_rows = self.first.as_ref().map_or(0, |(_, count)| *count);
                let next_resident = std::mem::take(&mut offered.rows);
                self.replace_resident(next_resident);
                self.first = self
                    .resident
                    .first()
                    .map(|r| (r.id.clone(), prev_server_rows.saturating_add(added)));
                self.older = offered.older;
                self.known = self.resident.iter().map(|r| r.id.clone()).collect();
                let removed = dedup::drain_resident_inbox_overlaps(&mut self.inbox, &self.known);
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
                self.restore_cancelled_sync_flight(cancelled_flight);
            }
            Ok(_) | Err(PageFailure::StreamClosed) | Err(PageFailure::Read(_)) => {
                self.restore_cancelled_sync_flight(cancelled_flight);
                reader_event(reading, self.generation, out, wake, fail()).await;
            }
            Err(PageFailure::AuthenticationExpired) => {
                expire_reading(reading, wire, out).await;
                return Ok(Turn::AuthenticationExpired);
            }
        }
        Ok(Turn::Process)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{Wake, stream};
    use serde_json::json;
    use std::sync::Arc;

    fn user_row(id: &str, text: &str) -> history::Row {
        history::decode_message(&json!({"id": id, "type": "user", "text": text}))
            .unwrap()
            .into()
    }

    fn setup_wire() -> Arc<stream::State> {
        let wire = Arc::new(stream::State::default());
        wire.alive.store(true, SeqCst);
        wire.upstream.store(true, SeqCst);
        wire
    }

    #[test]
    fn live_backfill_joins_with_resident_rows_winning_and_preserves_tail() {
        let target = json!({"kind":"before","messageID":"live"});
        let older_cursor = json!({"kind":"before","messageID":"old-1"});
        crate::timeline::tests::http_probe(
            vec![(
                "POST /api/workspaces/workspace/session-history/window HTTP/1.1",
                Some(json!({"sessionID":"session","target":target})),
                json!({"status":"window","messages":[
                    {"id":"old-1","type":"user","text":"Oldest loaded"},
                    {"id":"old-2","type":"user","text":"Earlier"},
                    {"id":"live","type":"user","text":"Stale server copy"}
                ],"older":older_cursor,"newer":{"kind":"after","messageID":"live"},"latest":false}),
                false,
            )],
            async |backend, _| {
                let mut reader = Reader::new();
                reader.dirty = false;
                reader.replace_resident(vec![
                    user_row("live", "Live local copy"),
                    user_row("tail", "Streaming reply"),
                ]);
                reader.first = Some(("live".into(), 1));
                reader.older = Some(target.clone());
                reader.newer = None;
                reader.historical = false;
                reader.busy = true;
                let wire = setup_wire();
                let (_in, rx) = crate::bounded(2);
                let (out, events) = crate::bounded(4);
                let wake: Wake = Arc::new(|| {});
                let lane = Lane {
                    backend: &backend,
                    reading: None,
                    rx: &rx,
                    wire: &wire,
                    out: &out,
                    wake: &wake,
                };
                let (_cancel_tx, cancel_rx) = crate::bounded(1);
                let task = futures_lite::future::zip(
                    reader.backfill_older(&lane, true, cancel_rx),
                    async {
                        let Ok(Event::OlderBackfillOffered { page, admit, .. }) =
                            events.recv().await
                        else {
                            panic!("expected OlderBackfillOffered");
                        };
                        assert_eq!(page.rows.len(), 4);
                        assert_eq!(page.rows[0].id, "old-1");
                        assert_eq!(page.rows[1].id, "old-2");
                        assert_eq!(page.rows[2].body, "Live local copy");
                        assert_eq!(page.rows[3].id, "tail");
                        assert_eq!(page.older, Some(older_cursor.clone()));
                        assert!(page.newer.is_none());
                        assert!(page.running);
                        assert!(admit.accept());
                    },
                )
                .await;
                task.0.unwrap();
                assert!(!reader.historical);
                assert!(reader.newer.is_none());
                assert_eq!(reader.restore_anchor(), (Some("old-1"), 3));
                assert_eq!(reader.older, Some(older_cursor));
                assert_eq!(reader.resident.len(), 4);
                assert_eq!(reader.resident[2].body, "Live local copy");
                assert!(!reader.dirty);
            },
        );
    }

    #[test]
    fn detached_backfill_preserves_historical_flag_and_newer_cursor() {
        let target = json!({"kind":"before","messageID":"mid"});
        let newer_cursor = json!({"kind":"after","messageID":"end"});
        crate::timeline::tests::http_probe(
            vec![(
                "POST /api/workspaces/workspace/session-history/window HTTP/1.1",
                Some(json!({"sessionID":"session","target":target})),
                json!({"status":"window","messages":[
                    {"id":"old","type":"user","text":"Earlier"},
                    {"id":"mid","type":"user","text":"Middle"}
                ],"older":null,"newer":{"kind":"after","messageID":"mid"},"latest":false}),
                false,
            )],
            async |backend, _| {
                let mut reader = Reader::new();
                reader.dirty = false;
                reader.historical = true;
                reader.replace_resident(vec![user_row("mid", "Middle"), user_row("end", "End")]);
                reader.first = Some(("mid".into(), 2));
                reader.older = Some(target.clone());
                reader.newer = Some(newer_cursor.clone());
                let wire = setup_wire();
                let (_in, rx) = crate::bounded(2);
                let (out, events) = crate::bounded(4);
                let wake: Wake = Arc::new(|| {});
                let lane = Lane {
                    backend: &backend,
                    reading: None,
                    rx: &rx,
                    wire: &wire,
                    out: &out,
                    wake: &wake,
                };
                let (_cancel_tx, cancel_rx) = crate::bounded(1);
                let (res, ()) = futures_lite::future::zip(
                    reader.backfill_older(&lane, true, cancel_rx),
                    async {
                        let Ok(Event::OlderBackfillOffered { page, admit, .. }) =
                            events.recv().await
                        else {
                            panic!("expected OlderBackfillOffered");
                        };
                        assert_eq!(page.newer, Some(newer_cursor.clone()));
                        assert!(page.older.is_none());
                        assert!(admit.accept());
                    },
                )
                .await;
                res.unwrap();
                assert!(reader.historical);
                assert_eq!(reader.newer, Some(newer_cursor));
                assert!(reader.older.is_none());
                assert_eq!(reader.restore_anchor(), (Some("old"), 3));
                assert_eq!(reader.resident.len(), 3);
            },
        );
    }

    #[test]
    fn stagnant_cursor_max_rows_and_cancelled_backfill_fail_silently_without_dirtying() {
        let target = json!({"kind":"before","messageID":"live"});
        crate::timeline::tests::http_probe(
            vec![(
                "POST /api/workspaces/workspace/session-history/window HTTP/1.1",
                Some(json!({"sessionID":"session","target":target})),
                json!({"status":"window","messages":[
                    {"id":"live","type":"user","text":"Tail"}
                ],"older":target.clone(),"newer":null,"latest":true}),
                false,
            )],
            async |backend, _| {
                let wire = setup_wire();
                let (_in, rx) = crate::bounded(2);
                let (out, events) = crate::bounded(4);
                let wake: Wake = Arc::new(|| {});
                let lane = Lane {
                    backend: &backend,
                    reading: None,
                    rx: &rx,
                    wire: &wire,
                    out: &out,
                    wake: &wake,
                };

                // 1. Stagnant cursor fails silently and leaves resident/dirty untouched.
                let mut reader = Reader::new();
                reader.dirty = false;
                reader.replace_resident(vec![user_row("live", "Tail")]);
                reader.older = Some(target.clone());
                let (_cancel_tx, cancel_rx) = crate::bounded(1);
                reader.backfill_older(&lane, true, cancel_rx).await.unwrap();
                assert!(matches!(
                    events.try_recv(),
                    Ok(Event::OlderBackfillFailed(_))
                ));
                assert!(!reader.dirty);
                assert_eq!(reader.resident.len(), 1);

                // 2. MAX_ROWS refuses before any network request.
                let mut full = Reader::new();
                full.dirty = false;
                full.replace_resident(
                    (0..history::MAX_ROWS)
                        .map(|i| user_row(&format!("m-{i}"), "x"))
                        .collect(),
                );
                full.older = Some(target.clone());
                let (_cancel_tx, cancel_rx) = crate::bounded(1);
                full.backfill_older(&lane, true, cancel_rx).await.unwrap();
                assert!(matches!(
                    events.try_recv(),
                    Ok(Event::OlderBackfillFailed(_))
                ));
                assert!(!full.dirty);

                // 3. Already-cancelled receiver returns Next without emitting any event.
                let (cancel_tx, cancel_rx) = crate::bounded(1);
                drop(cancel_tx);
                let turn = reader.backfill_older(&lane, true, cancel_rx).await.unwrap();
                assert!(matches!(turn, Turn::Next));
                assert!(events.try_recv().is_err());
            },
        );
    }
}
