//! Asynchronous session inbox synchronization and generation-fenced publication.
use super::{
    Lane, Reader, Turn,
    events::{ReadingLane, reader_event},
    reconcile::{
        InboxScheduleInput, can_start_inbox_sync, decide_inbox_overlap_repair,
        next_inbox_retry_delay,
    },
};
use crate::{
    Sender, backend::Backend, history, recovery::authentication::expire_reading, runtime::Instant,
    stream, transport::Event,
};
use std::{
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

pub(in crate::recovery) struct InboxReply {
    pub(in crate::recovery) epoch: u64,
    pub(in crate::recovery) generation: u64,
    pub(in crate::recovery) seq: u64,
    pub(in crate::recovery) sync_epoch: u64,
    pub(in crate::recovery) wire_inbox: crate::inbox::InboxStamp,
    pub(in crate::recovery) result: Result<Option<Vec<crate::inbox::QueuedPrompt>>, InboxReadError>,
}

pub(in crate::recovery) enum InboxReadError {
    AuthenticationExpired,
    StreamClosed,
    Failed,
}

impl Reader {
    pub(in crate::recovery) fn has_inbox_flight(&self) -> bool {
        self.inbox_flight.is_some()
    }

    pub(in crate::recovery) fn invalidate_inbox_flight(&mut self) {
        self.inbox_version = self.inbox_version.wrapping_add(1);
        if let Some((_, _, _, cancel)) = self.inbox_flight.take() {
            cancel.close();
        }
    }

    pub(in crate::recovery) fn schedule_inbox_sync(&mut self, delay: Duration) {
        self.invalidate_inbox_flight();
        self.inbox_published = false;
        self.inbox_dirty = self.active_reader;
        self.inbox_supported = true;
        self.inbox_retries = 0;
        self.inbox_quiet = Instant::now() + delay;
    }

    pub(in crate::recovery) fn inbox_deadline(
        &self,
        opened: bool,
        wire: &stream::State,
        reading: Option<&ReadingLane>,
    ) -> Option<Instant> {
        can_start_inbox_sync(InboxScheduleInput {
            active_reader: self.active_reader,
            demand_closed: reading.is_some_and(|reading| reading.demand.is_closed()),
            inbox_dirty: self.inbox_dirty,
            inbox_supported: self.inbox_supported,
            opened,
            upstream: wire.upstream.load(SeqCst),
            stream_closed: wire.is_stream_closed(),
            placement_changed: wire.is_placement_changed(),
            applied_caught_up: wire.inbox.applied_caught_up(),
            has_flight: self.inbox_flight.is_some(),
        })
        .then_some(self.inbox_quiet)
    }

    pub(in crate::recovery) fn maybe_start_inbox(
        &mut self,
        epoch: u64,
        backend: &Backend,
        reading: Option<&ReadingLane>,
        wire: &Arc<stream::State>,
        opened: bool,
        inbox_tx: &Sender<InboxReply>,
    ) {
        let Some(deadline) = self.inbox_deadline(opened, wire, reading) else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        let generation = self.generation;
        let seq = self.inbox_version;
        let sync_epoch = self.inbox_sync_epoch;
        let wire_inbox = wire.inbox.capture();
        let (cancel, cancelled) = crate::bounded(1);
        self.inbox_flight = Some((epoch, generation, seq, cancel));
        let backend = backend.clone();
        let wire = wire.clone();
        let inbox_tx = inbox_tx.clone();
        crate::runtime::spawn(async move {
            if wire.is_placement_changed() || cancelled.is_closed() {
                return;
            }
            let outcome = if wire.is_stream_closed() {
                Some(Err(InboxReadError::StreamClosed))
            } else {
                let read = async {
                    match backend.session_inbox().await {
                        Err(error)
                            if crate::http::authentication_expired(&error)
                                && matches!(backend.authentication_status().await, Ok(false)) =>
                        {
                            Err(InboxReadError::AuthenticationExpired)
                        }
                        Ok(items) => Ok(items),
                        Err(_) => Err(InboxReadError::Failed),
                    }
                };
                futures_lite::future::race(
                    async {
                        let _ = cancelled.recv().await;
                        None
                    },
                    futures_lite::future::race(
                        async {
                            wire.placement_changed().await;
                            None
                        },
                        futures_lite::future::race(
                            async {
                                wire.stream_closed().await;
                                Some(Err(InboxReadError::StreamClosed))
                            },
                            async { Some(read.await) },
                        ),
                    ),
                )
                .await
            };
            if let Some(result) = outcome {
                let _ = inbox_tx
                    .send(InboxReply {
                        epoch,
                        generation,
                        seq,
                        sync_epoch,
                        wire_inbox,
                        result,
                    })
                    .await;
            }
        });
    }

    pub(in crate::recovery) async fn finish_inbox_read(
        &mut self,
        lane: &Lane<'_>,
        epoch: u64,
        reply: InboxReply,
    ) -> history::Result<Turn> {
        let InboxReply {
            epoch: read_epoch,
            generation,
            seq,
            sync_epoch,
            wire_inbox,
            result,
        } = reply;
        if read_epoch != epoch || generation != self.generation || seq != self.inbox_version {
            return Ok(Turn::Process);
        }
        self.inbox_flight = None;
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        if !matches!(
            result,
            Err(InboxReadError::AuthenticationExpired | InboxReadError::StreamClosed)
        ) && !wire.inbox.is_admissible(wire_inbox)
        {
            self.inbox_dirty = self.active_reader;
            self.inbox_quiet = Instant::now() + Duration::from_millis(100);
            return Ok(Turn::Process);
        }
        match result {
            Ok(Some(mut items)) => {
                for item in &items {
                    if let Some(created) = item.created.filter(|ms| *ms > 0) {
                        backend.record_message_created_if_absent(&item.id, created);
                    }
                }
                let disappeared = self
                    .inbox
                    .iter()
                    .any(|old| !items.iter().any(|next| next.id == old.id));
                let overlaps_resident = items.iter().any(|item| self.known.contains(&item.id));
                items.retain(|item| !self.known.contains(&item.id));
                self.inbox_dirty = false;
                self.inbox_retries = 0;
                let need_history = decide_inbox_overlap_repair(
                    disappeared,
                    overlaps_resident,
                    &mut self.inbox_overlap_repairs,
                );
                if need_history && !self.historical && !self.parked {
                    self.dirty = true;
                    self.quiet = Instant::now();
                }
                if !self.inbox_published || self.inbox != items {
                    let previous = std::mem::replace(&mut self.inbox, items);
                    self.inbox_published = true;
                    let fence = wire.inbox.fence(wire_inbox, sync_epoch);
                    if !reader_event(
                        reading,
                        self.generation,
                        out,
                        wake,
                        Event::Inbox {
                            items: self.inbox.clone(),
                            authoritative: true,
                            fence: Some(fence),
                        },
                    )
                    .await
                    {
                        return Ok(Turn::Stop);
                    }
                    if !wire.inbox.is_admissible(wire_inbox) {
                        self.inbox = previous;
                        self.inbox_published = false;
                        self.inbox_dirty = self.active_reader;
                        self.inbox_quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
            }
            Ok(None) => {
                self.inbox_dirty = false;
                self.inbox_supported = false;
                self.inbox_retries = 0;
                self.inbox_overlap_repairs = 0;
                if !self.inbox_published || !self.inbox.is_empty() {
                    let previous = std::mem::take(&mut self.inbox);
                    self.inbox_published = true;
                    let fence = wire.inbox.fence(wire_inbox, sync_epoch);
                    if !reader_event(
                        reading,
                        self.generation,
                        out,
                        wake,
                        Event::Inbox {
                            items: Vec::new(),
                            authoritative: true,
                            fence: Some(fence),
                        },
                    )
                    .await
                    {
                        return Ok(Turn::Stop);
                    }
                    if !wire.inbox.is_admissible(wire_inbox) {
                        self.inbox = previous;
                        self.inbox_supported = true;
                        self.inbox_published = false;
                        self.inbox_dirty = self.active_reader;
                        self.inbox_quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
            }
            Err(InboxReadError::StreamClosed) => {
                return Ok(Turn::Next);
            }
            Err(InboxReadError::AuthenticationExpired) => {
                expire_reading(reading, wire, out).await;
                return Ok(Turn::AuthenticationExpired);
            }
            Err(InboxReadError::Failed) => {
                if let Some(delay) = next_inbox_retry_delay(&mut self.inbox_retries) {
                    self.inbox_quiet = Instant::now() + delay;
                } else {
                    self.inbox_dirty = false;
                    self.inbox_published = false;
                    if !reader_event(reading, self.generation, out, wake, Event::InboxFailed).await
                    {
                        return Ok(Turn::Stop);
                    }
                }
            }
        }
        Ok(Turn::Process)
    }
}
