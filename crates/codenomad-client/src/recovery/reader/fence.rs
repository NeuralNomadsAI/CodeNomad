//! Invalidation fences, fenced HTTP reads, admission decisions, and read diagnostics.
use super::{events::ReadingLane, reconcile::READ_RETRY_BACKOFF_MS};
use crate::{
    Receiver, Wake,
    backend::{Backend, HistoryFence, PrefetchedWindowOutcome, WindowFence},
    history, stream,
};
use std::{sync::atomic::Ordering::SeqCst, time::Duration};

pub struct InitialWindow {
    pub stamp: String,
    pub response: Receiver<PrefetchedWindowOutcome>,
    pub fence: WindowFence,
}

impl InitialWindow {
    pub(super) async fn read(
        &self,
        backend: &Backend,
        wake: &Wake,
    ) -> history::Result<Option<history::Page>> {
        if !self.fence.was_observed() {
            // The UI can paint the placement-checked result before SSE opens. Once live
            // recovery starts, it has no reason to wait on that unobserved request.
            self.response.close();
            return Ok(None);
        }
        if !self.fence.matches(backend) {
            self.fence.invalidate();
        }
        if !self.fence.boundary().is_current()
            || self.fence.was_observed() && !self.fence.is_current()
        {
            wake();
            return Ok(None);
        }
        let read = async {
            let outcome = match self.response.recv().await {
                Ok(outcome) => outcome,
                Err(_) => return Ok(None),
            };
            match outcome {
                PrefetchedWindowOutcome::Page(page) => {
                    if page.stamp != self.stamp {
                        self.fence.invalidate();
                    }
                    if !self.fence.is_current() {
                        return Ok(None);
                    }
                    backend.confirm_prefetched_window(page, &self.fence).await
                }
                PrefetchedWindowOutcome::Unavailable => {
                    if !self.fence.is_current() {
                        return Ok(None);
                    }
                    Err(history::HistoryUnavailable.into())
                }
            }
        };
        let result = futures_lite::future::race(
            async {
                self.fence.changed().await;
                Ok(None)
            },
            read,
        )
        .await;
        if !self.fence.is_current() {
            wake();
        }
        result
    }
}

pub(super) enum PageFailure {
    AuthenticationExpired,
    StreamClosed,
    Read(history::Error),
}

#[derive(Clone, Copy)]
pub(super) enum Fence<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    Live(u64),
    History(u64),
    Navigation(u64, u64),
    Cold {
        revision: u64,
        boundary: &'a HistoryFence,
    },
}

impl Fence<'_> {
    pub(super) fn valid(self, wire: &stream::State) -> bool {
        match self {
            Self::Live(stamp) => wire.valid(stamp),
            Self::History(revision) => wire.history_current(revision),
            Self::Navigation(revision, interruption) => {
                wire.history_current(revision)
                    && wire.interruption_revision.load(SeqCst) == interruption
            }
            Self::Cold { revision, boundary } => {
                wire.history_current(revision) && boundary.is_current()
            }
        }
    }

    pub(super) async fn invalidated(self, wire: &stream::State) {
        loop {
            let wire_watch = wire.subscribe_fence();
            let boundary_watch = match self {
                Self::Cold { boundary, .. } => Some(boundary.subscribe()),
                _ => None,
            };
            if !self.valid(wire) {
                return;
            }
            match boundary_watch {
                Some(boundary_watch) => {
                    futures_lite::future::race(
                        async {
                            let _ = wire_watch.recv().await;
                        },
                        async {
                            let _ = boundary_watch.recv().await;
                        },
                    )
                    .await;
                }
                None => {
                    let _ = wire_watch.recv().await;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PostReadOutcome {
    Invalidate,
    StreamClosed,
    Keep,
}

/// Pure post-read invalidation decision shared by all generation-fenced HTTP reads.
pub(super) fn classify_fenced_result(
    placement_changed: bool,
    generation_changed: bool,
    stream_closed: bool,
    is_read_err: bool,
    wire_alive: bool,
    fence_valid: bool,
) -> PostReadOutcome {
    if placement_changed || generation_changed {
        PostReadOutcome::Invalidate
    } else if stream_closed {
        PostReadOutcome::StreamClosed
    } else if is_read_err && !wire_alive {
        PostReadOutcome::StreamClosed
    } else if is_read_err && !fence_valid {
        PostReadOutcome::Invalidate
    } else {
        PostReadOutcome::Keep
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SyncAdmission {
    Quiescent,
    Streaming,
    Defer,
}

#[derive(Clone, Copy)]
pub(super) struct SyncAdmissionInput {
    pub(super) reused_or_cold_fence: bool,
    pub(super) historical_target: bool,
    pub(super) preview_tail: bool,
    pub(super) status_cancelled: bool,
    pub(super) page_has_newer: bool,
    pub(super) wire_history_current: bool,
    pub(super) wire_valid_stamp: bool,
    pub(super) execution_revision_matches: bool,
    pub(super) rx_empty: bool,
    pub(super) window_fence_current: bool,
    pub(super) cold_boundary_current: bool,
}

/// Pure admission decision determining whether a fetched snapshot is quiescent,
/// admissible during active streaming, or must defer to a later quiet sync.
pub(super) fn decide_sync_admission(input: SyncAdmissionInput) -> SyncAdmission {
    let quiescent = if input.reused_or_cold_fence {
        input.wire_history_current && input.execution_revision_matches && input.window_fence_current
    } else if input.historical_target && input.page_has_newer {
        input.wire_history_current
    } else {
        !input.status_cancelled && input.wire_valid_stamp && input.rx_empty
    };
    if quiescent {
        return SyncAdmission::Quiescent;
    }
    let streaming_admitted = !input.historical_target
        && !input.preview_tail
        && !input.status_cancelled
        && input.wire_history_current
        && input.cold_boundary_current
        && !input.page_has_newer;
    if streaming_admitted {
        SyncAdmission::Streaming
    } else {
        SyncAdmission::Defer
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SyncReadErrorAction {
    FallbackAroundToLatest,
    RetryAfter(Duration),
    ParkAndFail,
}

/// Pure retry/fallback decision after a non-fatal sync read failure.
pub(super) fn decide_sync_read_error(
    anchored_around: bool,
    is_anchor_missing: bool,
    diagnostic: &str,
    is_reqwest: bool,
    read_retries: u8,
) -> SyncReadErrorAction {
    if anchored_around && (is_anchor_missing || diagnostic == "resident anchor missing") {
        return SyncReadErrorAction::FallbackAroundToLatest;
    }
    let transient = diagnostic == "window unavailable or anchor changed" || is_reqwest;
    if transient && let Some(&delay_ms) = READ_RETRY_BACKOFF_MS.get(usize::from(read_retries)) {
        return SyncReadErrorAction::RetryAfter(Duration::from_millis(delay_ms));
    }
    SyncReadErrorAction::ParkAndFail
}

pub(super) fn read_diagnostic(error: &history::Error) -> String {
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        return format!(
            "http status={:?} timeout={} decode={}",
            http.status().map(|s| s.as_u16()),
            http.is_timeout(),
            http.is_decode()
        );
    }
    if let Some(json) = error.downcast_ref::<serde_json::Error>() {
        return format!(
            "json {:?} at {}:{}",
            json.classify(),
            json.line(),
            json.column()
        );
    }
    match error.to_string().as_str() {
        "history unavailable or anchor changed" => "window unavailable or anchor changed",
        "resident anchor missing" => "resident anchor missing",
        "invalid history cursor" => "invalid history cursor",
        "history cursor did not advance" => "history cursor did not advance",
        "history page did not advance" => "history page did not advance",
        "history windows lost their overlap" => "history windows lost their overlap",
        "recovery page budget reached" => "recovery page budget reached",
        "invalid history window" => "invalid history window",
        "inconsistent latest marker" => "inconsistent latest marker",
        "resident history limit reached" => "resident history limit reached",
        "oversized response" => "oversized response",
        _ => "contract validation",
    }
    .into()
}

#[cfg(test)]
pub(super) async fn read_page(
    backend: &Backend,
    reading: Option<&ReadingLane>,
    generation: u64,
    wire: &stream::State,
    fence: Fence<'_>,
    page: impl std::future::Future<Output = history::Result<history::Page>>,
) -> Option<Result<history::Page, PageFailure>> {
    read_fenced(backend, reading, generation, wire, fence, page).await
}

pub(super) async fn read_fenced<T>(
    backend: &Backend,
    reading: Option<&ReadingLane>,
    generation: u64,
    wire: &stream::State,
    fence: Fence<'_>,
    read: impl std::future::Future<Output = history::Result<T>>,
) -> Option<Result<T, PageFailure>> {
    if wire.is_placement_changed()
        || reading.is_some_and(|reading| reading.demand.current().generation != generation)
    {
        return None;
    }
    if wire.is_stream_closed() {
        return Some(Err(PageFailure::StreamClosed));
    }
    if !fence.valid(wire) {
        return None;
    }
    let page = async {
        match read.await {
            Err(error)
                if crate::http::authentication_expired(&error)
                    && matches!(backend.authentication_status().await, Ok(false)) =>
            {
                Err(PageFailure::AuthenticationExpired)
            }
            result => result.map_err(PageFailure::Read),
        }
    };
    let content = async {
        match reading {
            Some(reading) => {
                futures_lite::future::race(
                    async {
                        reading.demand.changed_after(generation).await;
                        None
                    },
                    async { Some(page.await) },
                )
                .await
            }
            None => Some(page.await),
        }
    };
    let result = futures_lite::future::race(
        content,
        futures_lite::future::race(
            async {
                wire.stream_closed().await;
                Some(Err(PageFailure::StreamClosed))
            },
            async {
                futures_lite::future::race(wire.placement_changed(), fence.invalidated(wire)).await;
                if wire.is_placement_changed() || wire.placement_closed() {
                    None
                } else if !wire.alive.load(SeqCst) {
                    Some(Err(PageFailure::StreamClosed))
                } else {
                    None
                }
            },
        ),
    )
    .await;
    match classify_fenced_result(
        wire.is_placement_changed(),
        reading.is_some_and(|reading| reading.demand.current().generation != generation),
        wire.is_stream_closed(),
        matches!(result, Some(Err(PageFailure::Read(_)))),
        wire.alive.load(SeqCst),
        fence.valid(wire),
    ) {
        PostReadOutcome::Invalidate => None,
        PostReadOutcome::StreamClosed => Some(Err(PageFailure::StreamClosed)),
        PostReadOutcome::Keep => result,
    }
}
