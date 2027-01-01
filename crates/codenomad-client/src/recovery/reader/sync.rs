//! Authoritative snapshot synchronization and reconciliation on the reader lane.
use super::{
    Lane, Reader, Turn, dedup,
    events::reader_event,
    fence::{
        self, Fence, InitialWindow, PageFailure, PostReadOutcome, SyncAdmission,
        SyncAdmissionInput, SyncReadErrorAction, read_fenced,
    },
    reconcile,
};
use crate::{
    Sender,
    backend::{ColdPlacementChanged, HistoryFence, WindowFence, WindowMetadata},
    content, history,
    recovery::{authentication::expire_reading, demand},
    runtime::{self, Instant},
    transport::{Event, publish},
};
use std::{collections::HashSet, sync::atomic::Ordering::SeqCst, time::Duration};

pub(super) struct SyncFlight {
    pub(super) cancel: Sender<()>,
    pub(super) was_streaming_reconcile: bool,
    pub(super) appended_rows: Vec<String>,
}

pub(in crate::recovery) struct SyncReply {
    pub(in crate::recovery) epoch: u64,
    pub(in crate::recovery) generation: u64,
    pub(in crate::recovery) seq: u64,
    pub(in crate::recovery) stamp: u64,
    pub(in crate::recovery) revision: u64,
    pub(in crate::recovery) execution_revision: u64,
    pub(in crate::recovery) result: Option<Result<history::Page, PageFailure>>,
}

struct SyncContext<'a> {
    stamp: u64,
    is_quiescent: bool,
    reused: bool,
    explicit_endpoint: bool,
    initial_window: Option<&'a InitialWindow>,
    navigation_fence: Option<HistoryFence>,
    proof: Option<(HistoryFence, String)>,
    execution_revision_matches: bool,
    from_background: bool,
    appended_rows: Vec<String>,
    re_dirtied: bool,
    re_quiet: Instant,
}

impl Reader {
    fn can_sync_in_background(&self, connection_lost: bool) -> bool {
        !self.initial
            && !self.cold_start
            && self.anchored.is_none()
            && !self.historical
            && self.initial_window.is_none()
            && self.caught_up.is_some()
            && !connection_lost
    }

    fn start_sync_flight(&mut self, lane: &Lane<'_>, epoch: u64, sync_tx: &Sender<SyncReply>) {
        let Lane { backend, wire, .. } = *lane;
        let stamp = wire.version.load(SeqCst);
        let revision = wire.history_revision.load(SeqCst);
        let execution_revision = wire.execution_revision.load(SeqCst);
        let generation = self.generation;
        let seq = self.sync_version;
        let was_streaming_reconcile = std::mem::take(&mut self.streaming_reconcile);
        self.dirty = false;
        let first = self.first.clone();
        let live_open_assistants: HashSet<String> = self
            .resident
            .iter()
            .filter(|r| r.role == "assistant" && !r.completed)
            .map(|r| r.id.clone())
            .collect();
        let (cancel, cancelled) = crate::bounded(1);
        self.sync_flight = Some(SyncFlight {
            cancel,
            was_streaming_reconcile,
            appended_rows: Vec::new(),
        });
        let backend = backend.clone();
        let wire = wire.clone();
        let sync_tx = sync_tx.clone();
        runtime::spawn(async move {
            if wire.is_placement_changed() || cancelled.is_closed() {
                return;
            }
            let fence = Fence::History(revision);
            let result = if wire.is_stream_closed() {
                Some(Err(PageFailure::StreamClosed))
            } else if !fence.valid(&wire) {
                None
            } else {
                let read = async {
                    let page = async {
                        let (first_id, min_rows) = first
                            .as_ref()
                            .map_or((None, 0), |(id, count)| (Some(id.as_str()), *count));
                        let mut page = backend.restore_floor(first_id, min_rows).await?;
                        if !page.rows.iter().any(|row| {
                            row.role == "assistant"
                                && !row.completed
                                && live_open_assistants.contains(&row.id)
                        }) {
                            backend.complete_open_reply(&mut page).await;
                        }
                        Ok(page)
                    }
                    .await;
                    match page {
                        Err(error)
                            if crate::http::authentication_expired(&error)
                                && matches!(backend.authentication_status().await, Ok(false)) =>
                        {
                            Err(PageFailure::AuthenticationExpired)
                        }
                        other => other.map_err(PageFailure::Read),
                    }
                };
                let Some(raw) = futures_lite::future::race(
                    async {
                        let _ = cancelled.recv().await;
                        None
                    },
                    futures_lite::future::race(
                        async {
                            wire.stream_closed().await;
                            Some(Some(Err(PageFailure::StreamClosed)))
                        },
                        futures_lite::future::race(
                            async {
                                futures_lite::future::race(
                                    wire.placement_changed(),
                                    fence.invalidated(&wire),
                                )
                                .await;
                                if wire.is_placement_changed() || wire.placement_closed() {
                                    Some(None)
                                } else if !wire.alive.load(SeqCst) {
                                    Some(Some(Err(PageFailure::StreamClosed)))
                                } else {
                                    Some(None)
                                }
                            },
                            async { Some(Some(read.await)) },
                        ),
                    ),
                )
                .await
                else {
                    return;
                };
                match fence::classify_fenced_result(
                    wire.is_placement_changed(),
                    false,
                    wire.is_stream_closed(),
                    matches!(raw, Some(Err(PageFailure::Read(_)))),
                    wire.alive.load(SeqCst),
                    fence.valid(&wire),
                ) {
                    PostReadOutcome::Invalidate => None,
                    PostReadOutcome::StreamClosed => Some(Err(PageFailure::StreamClosed)),
                    PostReadOutcome::Keep => raw,
                }
            };
            if !cancelled.is_closed() {
                let _ = sync_tx
                    .send(SyncReply {
                        epoch,
                        generation,
                        seq,
                        stamp,
                        revision,
                        execution_revision,
                        result,
                    })
                    .await;
            }
        });
    }

    pub(in crate::recovery) async fn sync(
        &mut self,
        lane: &Lane<'_>,
        epoch: u64,
        opened: bool,
        connection_lost: &mut bool,
        sync_tx: &Sender<SyncReply>,
    ) -> history::Result<Turn> {
        let Lane {
            backend,
            reading,
            rx,
            wire,
            out,
            wake,
        } = *lane;
        if !(self
            .next_sync_at(opened, wire, reading)
            .is_some_and(|quiet| Instant::now() >= quiet)
            && rx.is_empty())
        {
            return Ok(Turn::Process);
        }
        if self.can_sync_in_background(*connection_lost) {
            self.start_sync_flight(lane, epoch, sync_tx);
            return Ok(Turn::Process);
        }
        let stamp = wire.version.load(SeqCst);
        let revision = wire.history_revision.load(SeqCst);
        let execution_revision = wire.execution_revision.load(SeqCst);
        let oldest = self.anchored == Some(demand::Target::Oldest);
        let explicit_endpoint = oldest || self.latest_snapshot_pending();
        let preview_tail = reading.is_some() && self.latest_snapshot_pending();
        let navigation_fence = (oldest || preview_tail).then(|| backend.history_fence());
        let interruption = wire.interruption_revision.load(SeqCst);
        let historical_target = matches!(
            self.anchored,
            Some(demand::Target::Around(_) | demand::Target::Oldest)
        );
        let cold = !historical_target && !preview_tail;
        let cold_boundary =
            (self.initial && self.cold_start && cold).then(|| backend.history_fence());
        let initial_window = self.initial_window.take().filter(|_| cold);
        let mut reused = false;
        let mut cold_fence = None;
        // A lost connection outdated the proof of the rows on screen: this read gives a new one.
        let proving = (*connection_lost && reading.is_some()).then(|| backend.proving());
        let backend = proving.as_ref().unwrap_or(backend);
        let snapshot = async {
            if let Some(window) = &initial_window
                && let Some(page) = window.read(backend, wake).await?
            {
                reused = true;
                return Ok((page, Default::default()));
            }
            if cold_boundary.is_some() {
                cold_fence = backend.history_fence().watch_window();
                backend
                    .cold_latest()
                    .await
                    .map(|page| (page, Default::default()))
            } else if preview_tail {
                let (mut page, errors) = backend
                    .read_window(serde_json::json!({"kind":"latest"}))
                    .await?;
                backend.complete_open_reply(&mut page).await;
                if let Some(fence) = navigation_fence.as_ref()
                    && !page.rows.is_empty()
                    && wire.history_current(revision)
                {
                    reader_event(
                        reading,
                        self.generation,
                        out,
                        wake,
                        Event::ReaderNavigation {
                            page: page.clone(),
                            version: stamp,
                            fence: fence.clone(),
                            preview: true,
                        },
                    )
                    .await;
                }
                backend.read_running(&mut page).await?;
                Ok((page, errors))
            } else if let Some(target) = &self.anchored {
                backend.reading_window(target).await
            } else if self.initial && backend.fresh_mode {
                backend.empty().await.map(|page| (page, Default::default()))
            } else {
                let (first_id, min_rows) = self.restore_anchor();
                backend
                    .restore_floor(first_id, min_rows)
                    .await
                    .map(|page| (page, Default::default()))
            }
        };
        let resident = &self.resident;
        let missed_events = self.caught_up.is_none();
        let snapshot = async {
            let (mut page, errors) = snapshot.await?;
            // Rows followed without a gap keep their own text through the merge below.
            if !preview_tail
                && (missed_events
                    || !page.rows.iter().any(|row| {
                        row.role == "assistant"
                            && !row.completed
                            && resident.iter().any(|live| live.id == row.id)
                    }))
            {
                backend.complete_open_reply(&mut page).await;
            }
            Ok((page, errors))
        };
        let Some(snapshot) = read_fenced(
            backend,
            reading,
            self.generation,
            wire,
            if preview_tail {
                Fence::Navigation(revision, interruption)
            } else if let Some(boundary) = &cold_boundary {
                Fence::Cold { revision, boundary }
            } else {
                Fence::History(revision)
            },
            snapshot,
        )
        .await
        else {
            return Ok(Turn::Next);
        };
        match snapshot {
            Ok((page, errors)) => {
                let reused_or_cold_fence = reused || cold_fence.is_some();
                let window_fence_current = if reused {
                    initial_window
                        .as_ref()
                        .is_some_and(|window| window.fence.is_current())
                } else {
                    cold_fence.as_ref().is_some_and(WindowFence::is_current)
                };
                let execution_revision_matches =
                    wire.execution_revision.load(SeqCst) == execution_revision;
                let admission = fence::decide_sync_admission(SyncAdmissionInput {
                    reused_or_cold_fence,
                    historical_target,
                    page_has_newer: page.newer.is_some(),
                    wire_history_current: wire.history_current(revision),
                    wire_valid_stamp: wire.valid(stamp),
                    execution_revision_matches,
                    window_fence_current,
                    cold_boundary_current: cold_boundary
                        .as_ref()
                        .is_none_or(HistoryFence::is_current),
                });
                match admission {
                    SyncAdmission::Quiescent | SyncAdmission::Streaming => {
                        let is_quiescent = admission == SyncAdmission::Quiescent;
                        self.apply_sync_page(
                            lane,
                            connection_lost,
                            page,
                            errors,
                            SyncContext {
                                stamp,
                                is_quiescent,
                                reused,
                                explicit_endpoint,
                                initial_window: initial_window.as_ref(),
                                navigation_fence,
                                proof: proving.as_ref().and_then(|b| b.read_proof()),
                                execution_revision_matches,
                                from_background: false,
                                appended_rows: Vec::new(),
                                re_dirtied: false,
                                re_quiet: self.quiet,
                            },
                        )
                        .await
                    }
                    SyncAdmission::Defer => {
                        // Streaming can keep the live reconciliation busy. Let a checked prefix
                        // paint once while waiting for an authoritative, quiescent window.
                        if let Some(boundary) = cold_boundary
                            && !self.cold_preview_sent
                            && boundary.is_current()
                            && !page.rows.is_empty()
                        {
                            self.cold_preview_sent = true;
                            if !reader_event(
                                reading,
                                self.generation,
                                out,
                                wake,
                                Event::InitialWindowPreview {
                                    can_older: page.older.is_some(),
                                    rows: page.rows,
                                    boundary,
                                },
                            )
                            .await
                            {
                                return Ok(Turn::Stop);
                            }
                        }
                        self.quiet = Instant::now() + Duration::from_millis(200);
                        Ok(Turn::Process)
                    }
                }
            }
            Err(PageFailure::StreamClosed) => Ok(Turn::Next),
            Err(PageFailure::AuthenticationExpired) => {
                expire_reading(reading, wire, out).await;
                Ok(Turn::AuthenticationExpired)
            }
            Err(PageFailure::Read(error)) => {
                self.handle_sync_read_error(lane, *connection_lost, error)
                    .await
            }
        }
    }

    pub(in crate::recovery) async fn finish_sync_read(
        &mut self,
        lane: &Lane<'_>,
        epoch: u64,
        connection_lost: &mut bool,
        reply: SyncReply,
    ) -> history::Result<Turn> {
        if reply.epoch != epoch
            || reply.generation != self.generation
            || reply.seq != self.sync_version
        {
            return Ok(Turn::Process);
        }
        let appended_rows = self
            .sync_flight
            .take()
            .map(|flight| flight.appended_rows)
            .unwrap_or_default();
        let re_dirtied = self.dirty;
        let re_quiet = self.quiet;
        let Lane {
            reading, wire, out, ..
        } = *lane;
        match reply.result {
            None => {
                self.dirty = true;
                if !re_dirtied {
                    self.quiet = Instant::now();
                }
                Ok(Turn::Next)
            }
            Some(Err(PageFailure::StreamClosed)) => {
                self.dirty = true;
                Ok(Turn::Next)
            }
            Some(Err(PageFailure::AuthenticationExpired)) => {
                expire_reading(reading, wire, out).await;
                Ok(Turn::AuthenticationExpired)
            }
            Some(Err(PageFailure::Read(error))) => {
                self.handle_sync_read_error(lane, *connection_lost, error)
                    .await
            }
            Some(Ok(page)) => {
                let execution_revision_matches =
                    wire.execution_revision.load(SeqCst) == reply.execution_revision;
                let admission = fence::decide_sync_admission(SyncAdmissionInput {
                    reused_or_cold_fence: false,
                    historical_target: false,
                    page_has_newer: page.newer.is_some(),
                    wire_history_current: wire.history_current(reply.revision),
                    wire_valid_stamp: wire.valid(reply.stamp),
                    execution_revision_matches,
                    window_fence_current: false,
                    cold_boundary_current: true,
                });
                match admission {
                    SyncAdmission::Quiescent | SyncAdmission::Streaming => {
                        let is_quiescent = admission == SyncAdmission::Quiescent;
                        self.apply_sync_page(
                            lane,
                            connection_lost,
                            page,
                            Default::default(),
                            SyncContext {
                                stamp: reply.stamp,
                                is_quiescent,
                                reused: false,
                                explicit_endpoint: false,
                                initial_window: None,
                                navigation_fence: None,
                                proof: None,
                                execution_revision_matches,
                                from_background: true,
                                appended_rows,
                                re_dirtied,
                                re_quiet,
                            },
                        )
                        .await
                    }
                    SyncAdmission::Defer => {
                        let target = Instant::now() + Duration::from_millis(200);
                        self.dirty = true;
                        self.quiet = if re_dirtied {
                            re_quiet.min(target)
                        } else {
                            target
                        };
                        Ok(Turn::Process)
                    }
                }
            }
        }
    }

    async fn apply_sync_page(
        &mut self,
        lane: &Lane<'_>,
        connection_lost: &mut bool,
        mut page: history::Page,
        errors: WindowMetadata,
        ctx: SyncContext<'_>,
    ) -> history::Result<Turn> {
        let SyncContext {
            stamp,
            is_quiescent,
            reused,
            explicit_endpoint,
            initial_window,
            navigation_fence,
            proof,
            execution_revision_matches,
            from_background,
            appended_rows,
            re_dirtied,
            re_quiet,
        } = ctx;
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        // Check server HTTP settlement on raw rows before merging SSE terminal state.
        self.owed_tools
            .retain(|(id, call), _| !dedup::tool_settled(&page.rows, id, call));
        let raw_known: HashSet<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
        if !self.owed.is_empty() {
            let evicted = dedup::evicted_live_prefix(&self.resident, &page);
            if !evicted.is_empty() {
                self.owed.retain(|(id, _)| !evicted.contains(id.as_str()));
            }
        }
        self.frozen_tools.retain(|(id, call), _| {
            raw_known.contains(id.as_str()) && !dedup::tool_settled(&page.rows, id, call)
        });
        if self.execution_settlement > 0
            && execution_revision_matches
            && !page.running
            && !(self.anchored.is_some() && page.newer.is_some())
        {
            self.execution_settlement = 0;
            let ended_at = self.execution_ended_at.take();
            dedup::collect_unsettled_turn_tools(
                &page.rows,
                ended_at,
                &mut self.owed_tools,
                &mut self.frozen_tools,
            );
        }
        let server_first = page.rows.first().map(|r| (r.id.clone(), page.rows.len()));
        content::merge_page_if_needed(&self.resident, &mut page.rows);
        dedup::preserve_live_appended_rows(&self.resident, &mut page, &appended_rows);
        dedup::reconcile_owed_synthetics(&self.resident, &mut page, &mut self.owed_synthetics);
        dedup::apply_frozen_tool_end_times(&mut page.rows, &self.frozen_tools);
        dedup::retain_unclosed_owed_text(&mut self.owed, &page.rows);
        self.fence = if from_background {
            self.fence.max(stamp).max(self.applied_version)
        } else {
            stamp
        };
        *connection_lost = false;
        self.caught_up.get_or_insert(stamp);
        self.read_retries = 0;
        self.unreadable = false;
        self.initial = false;
        self.cold_start = false;
        self.historical = self.anchored.is_some() && page.newer.is_some();
        self.anchored = None;
        self.first = server_first;
        self.older = page.older.clone();
        self.newer = page.newer.clone();
        self.known = page.rows.iter().map(|r| r.id.clone()).collect();
        let overlap =
            std::mem::take(&mut self.overlap_snapshot).renewed(&page.rows, &self.resident);
        self.replace_resident(page.rows.clone());
        self.clear_overlap();
        self.overlap_snapshot = overlap;
        if is_quiescent {
            self.dirty = from_background && re_dirtied;
            if self.dirty {
                self.quiet = re_quiet;
            }
            self.streaming_reconcile = false;
        } else {
            let live_version = wire.version.load(SeqCst);
            self.overlap_fence = (live_version > self.fence).then_some(live_version);
            let next_quiet = Instant::now() + Duration::from_millis(1500);
            self.streaming_reconcile = !(from_background && re_dirtied);
            self.dirty = true;
            self.quiet = if from_background && re_dirtied {
                re_quiet.min(next_quiet)
            } else {
                next_quiet
            };
        }
        if self.historical {
            self.owed_tools.retain(|(id, _), _| self.known.contains(id));
            self.owed_synthetics.clear();
        } else if self.execution_settlement > 0 && !execution_revision_matches {
            let target = Instant::now() + Duration::from_millis(100);
            if !self.dirty || target < self.quiet {
                self.quiet = target;
            }
            self.dirty = true;
            self.streaming_reconcile = false;
        } else if let Some(delay) = reconcile::advance_settlement_retries(
            &mut self.execution_settlement,
            page.running,
            &mut self.owed_tools,
            &mut self.owed_synthetics,
        ) {
            let target = Instant::now() + delay;
            if !self.dirty || target < self.quiet {
                self.quiet = target;
            }
            self.dirty = true;
        }
        let done = is_quiescent && (self.terminal || self.busy) && !page.running;
        if done && !self.historical && !self.owed.is_empty() {
            self.settlement_reads += 1;
            if self.settlement_reads > 3 {
                return Err("text settlement remains unconfirmed".into());
            }
            self.dirty = true;
            self.quiet = Instant::now() + Duration::from_millis(100);
            return Ok(Turn::Next);
        }
        errors.publish(backend);
        if is_quiescent && self.busy && !page.running {
            self.last_repair_at = None;
        }
        let stale_running = from_background && self.observed_activity_version > stamp;
        if !stale_running {
            self.busy = page.running;
        }
        if is_quiescent {
            self.terminal = false;
        }
        let event = if reading.is_some() {
            // Only a prefetched initial_window (which started before the live SSE
            // subscription attached) requires a GuardedReaderSync window-watch check
            // on UI admission. A cold_latest() snapshot ran after the live stream
            // opened, so any subsequent streaming deltas are already ordered behind
            // this ReaderSync in the session lane.
            let guard = (is_quiescent && reused)
                .then(|| initial_window.map(|window| window.fence.clone()))
                .flatten();
            if guard.is_none()
                && !stale_running
                && !publish(
                    out,
                    wake,
                    Event::ObservedRunning {
                        running: self.busy,
                        version: stamp,
                    },
                )
                .await
            {
                return Ok(Turn::Stop);
            }
            if let Some(fence) = navigation_fence.filter(|_| explicit_endpoint) {
                Event::ReaderNavigation {
                    page,
                    version: stamp,
                    fence,
                    preview: false,
                }
            } else if let Some(fence) = guard {
                Event::GuardedReaderSync {
                    page,
                    version: stamp,
                    fence,
                }
            } else {
                Event::ReaderSync {
                    page,
                    version: stamp,
                }
            }
        } else {
            Event::Sync(page)
        };
        let event = match proof {
            Some((fence, stamp)) => Event::Proven(fence, stamp, Box::new(event)),
            None => event,
        };
        if !reader_event(reading, self.generation, out, wake, event).await {
            return Ok(Turn::Stop);
        }
        let removed = dedup::drain_resident_inbox_overlaps(&mut self.inbox, &self.known);
        if !removed.is_empty() {
            self.schedule_inbox_sync(Duration::from_millis(100));
            for id in removed {
                if !reader_event(
                    reading,
                    self.generation,
                    out,
                    wake,
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)),
                )
                .await
                {
                    return Ok(Turn::Stop);
                }
            }
        }
        if done && reading.is_none() {
            reader_event(reading, self.generation, out, wake, Event::Done).await;
        }
        Ok(Turn::Process)
    }

    async fn handle_sync_read_error(
        &mut self,
        lane: &Lane<'_>,
        connection_lost: bool,
        error: history::Error,
    ) -> history::Result<Turn> {
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        if error.is::<ColdPlacementChanged>() {
            return Err(error);
        }
        if connection_lost
            && matches!(
                backend.workspace_missing(&backend.workspace).await,
                Ok(true)
            )
        {
            wire.cancel();
            publish(out, wake, Event::WorkspaceMissing).await;
            return Ok(Turn::Stop);
        }
        let diagnostic = fence::read_diagnostic(&error);
        let is_reqwest = error.downcast_ref::<reqwest::Error>().is_some();
        // A history nothing will ever read gives every retry the same answer.
        let unreadable = !is_reqwest && backend.history_unreadable().is_some();
        let action = if unreadable {
            SyncReadErrorAction::ParkAndFail
        } else {
            fence::decide_sync_read_error(
                matches!(self.anchored, Some(demand::Target::Around(_))),
                error.is::<history::AnchorMissing>(),
                &diagnostic,
                is_reqwest,
                self.read_retries,
            )
        };
        match action {
            SyncReadErrorAction::FallbackAroundToLatest => {
                self.anchored = Some(demand::Target::Latest);
                self.dirty = true;
                self.quiet = Instant::now();
            }
            SyncReadErrorAction::RetryAfter(delay) => {
                self.read_retries = self.read_retries.saturating_add(1);
                self.dirty = true;
                self.quiet = Instant::now() + delay;
            }
            SyncReadErrorAction::ParkAndFail => {
                eprintln!("Rune history refresh failed: {diagnostic}");
                self.dirty = false;
                self.parked = true;
                if unreadable {
                    self.live_without_window();
                }
                reader_event(
                    reading,
                    self.generation,
                    out,
                    wake,
                    Event::Failed(unreadable),
                )
                .await;
            }
        }
        Ok(Turn::Process)
    }
}
