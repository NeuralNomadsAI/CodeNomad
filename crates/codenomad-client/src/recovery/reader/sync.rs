//! Authoritative snapshot synchronization and reconciliation on the reader lane.
use super::{
    Lane, Reader, Turn, dedup,
    events::reader_event,
    fence::{
        self, Fence, InitialWindow, PageFailure, SyncAdmission, SyncAdmissionInput,
        SyncReadErrorAction, read_fenced,
    },
    reconcile,
};
use crate::{
    backend::{ColdPlacementChanged, HistoryFence, WindowFence, WindowMetadata},
    content, history,
    recovery::{authentication::expire_reading, demand},
    runtime::Instant,
    transport::{Event, publish},
};
use std::{collections::HashSet, sync::atomic::Ordering::SeqCst, time::Duration};

impl Reader {
    pub(in crate::recovery) async fn sync(
        &mut self,
        lane: &Lane<'_>,
        opened: bool,
        connection_lost: &mut bool,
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
                backend
                    .restore(self.first.as_deref())
                    .await
                    .map(|page| (page, Default::default()))
            }
        };
        let resident = &self.resident;
        let missed_events = *connection_lost;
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
                let admission = fence::decide_sync_admission(SyncAdmissionInput {
                    reused_or_cold_fence,
                    historical_target,
                    page_has_newer: page.newer.is_some(),
                    wire_history_current: wire.history_current(revision),
                    wire_valid_stamp: wire.valid(stamp),
                    execution_revision_matches: wire.execution_revision.load(SeqCst)
                        == execution_revision,
                    rx_empty: rx.is_empty(),
                    window_fence_current,
                    cold_boundary_current: cold_boundary
                        .as_ref()
                        .is_none_or(HistoryFence::is_current),
                });
                match admission {
                    SyncAdmission::Quiescent | SyncAdmission::Streaming => {
                        let is_quiescent = admission == SyncAdmission::Quiescent;
                        if let Some((fence, stamp)) = proving.as_ref().and_then(|b| b.read_proof())
                            && !reader_event(
                                reading,
                                self.generation,
                                out,
                                wake,
                                Event::ReadProof(fence, stamp),
                            )
                            .await
                        {
                            return Ok(Turn::Stop);
                        }
                        self.apply_sync_page(
                            lane,
                            connection_lost,
                            page,
                            errors,
                            stamp,
                            is_quiescent,
                            reused,
                            explicit_endpoint,
                            initial_window.as_ref(),
                            navigation_fence,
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

    #[allow(clippy::too_many_arguments)]
    async fn apply_sync_page(
        &mut self,
        lane: &Lane<'_>,
        connection_lost: &mut bool,
        mut page: history::Page,
        errors: WindowMetadata,
        stamp: u64,
        is_quiescent: bool,
        reused: bool,
        explicit_endpoint: bool,
        initial_window: Option<&InitialWindow>,
        navigation_fence: Option<HistoryFence>,
    ) -> history::Result<Turn> {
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
        content::merge_page_if_needed(&self.resident, &mut page.rows);
        dedup::reconcile_owed_synthetics(&self.resident, &mut page, &mut self.owed_synthetics);
        dedup::apply_frozen_tool_end_times(&mut page.rows, &self.frozen_tools);
        dedup::retain_unclosed_owed_text(&mut self.owed, &page.rows);
        self.fence = stamp;
        *connection_lost = false;
        self.read_retries = 0;
        self.unreadable = false;
        self.initial = false;
        self.cold_start = false;
        self.historical = self.anchored.is_some() && page.newer.is_some();
        self.anchored = None;
        self.first = page.rows.first().map(|r| r.id.clone());
        self.older = page.older.clone();
        self.newer = page.newer.clone();
        self.known = page.rows.iter().map(|r| r.id.clone()).collect();
        let overlap =
            std::mem::take(&mut self.overlap_snapshot).renewed(&page.rows, &self.resident);
        self.replace_resident(page.rows.clone());
        self.clear_overlap();
        self.overlap_snapshot = overlap;
        if is_quiescent {
            self.dirty = false;
            self.streaming_reconcile = false;
        } else {
            let live_version = wire.version.load(SeqCst);
            self.overlap_fence = (live_version > stamp).then_some(live_version);
            self.streaming_reconcile = true;
            self.dirty = true;
            self.quiet = Instant::now() + Duration::from_millis(1500);
        }
        if self.historical {
            self.owed_tools.retain(|(id, _), _| self.known.contains(id));
            self.owed_synthetics.clear();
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
        self.busy = page.running;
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
                self.quiet = Instant::now();
            }
            SyncReadErrorAction::RetryAfter(delay) => {
                self.read_retries = self.read_retries.saturating_add(1);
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
