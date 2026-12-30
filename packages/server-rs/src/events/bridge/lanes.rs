//! Per-lane FIFO queues, memory/job backpressure budget and placement-change ingress tracking.
use std::{
    collections::{HashMap, VecDeque},
    future::poll_fn,
    sync::{
        Arc,
        atomic::{
            AtomicUsize,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    task::Poll,
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{
    delivery::{deliver_with_resolved, route_with_raw},
    routes::Routes,
};
use crate::{Shared, shared::panic_guard::Lock};

/// Routing work one upstream connection may hold, and one event's routing time, before it
/// reconnects: the UI then reconciles every workspace (TS `InstanceEventQueue` limits).
pub(super) const ROUTING_JOBS: usize = 2048;
pub(super) const ROUTING_BYTES: usize = 32 << 20;
const ROUTING_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct BytesLease {
    pub(super) lanes: std::sync::Weak<Lanes>,
    pub(super) bytes: usize,
}

impl Drop for BytesLease {
    fn drop(&mut self) {
        if let Some(lanes) = self.lanes.upgrade() {
            lanes.bytes.fetch_sub(self.bytes, Relaxed);
        }
    }
}

pub(super) enum JobWork {
    Route {
        lane_key: String,
        event: Arc<Value>,
        raw_event: Option<Arc<str>>,
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        generation: u64,
        app_generation: u64,
    },
    Deliver {
        workspace: Arc<crate::Workspace>,
        event: Arc<Value>,
        raw_event: Option<Arc<str>>,
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        directory: Option<Arc<str>>,
        resolved_directory: Option<Arc<std::path::Path>>,
        foreign_workspace: bool,
        session_id: Option<Arc<str>>,
        app_generation: u64,
    },
}

impl JobWork {
    fn route_key(&self) -> Option<&str> {
        match self {
            Self::Route { lane_key, .. } => Some(lane_key.as_str()),
            Self::Deliver { .. } => None,
        }
    }

    fn trace_label(&self) -> (&'static str, &str, bool) {
        let (stage, event) = match self {
            Self::Route { event, .. } => ("route", event),
            Self::Deliver { event, .. } => ("deliver", event),
        };
        (stage, event["type"].as_str().unwrap_or("?"), event.get("location").is_some())
    }
}

fn trace_lane(key: &str) -> &str {
    key.split_once("location:").map_or(key, |(prefix, _)| &key[..prefix.len() + "location".len()])
}

pub(super) struct Job {
    pub(super) received_at: Instant,
    pub(super) lease: Arc<BytesLease>,
    pub(super) work: JobWork,
}

/// One upstream connection's lanes; `failed` ends the connection.
#[derive(Default)]
pub(super) struct Lanes {
    queues: Lock<HashMap<Arc<str>, VecDeque<Job>>>,
    jobs: AtomicUsize,
    bytes: AtomicUsize,
    deliver_lanes: AtomicUsize,
    workspaces_cache: Lock<Arc<[Arc<crate::Workspace>]>>,
    pub(super) failed: CancellationToken,
    pub(super) receipts: Arc<crate::sessions::receipts::Recovery>,
}

/// Records `session.moved` / `session.deleted` placement changes immediately at native event
/// ingress (before per-session lane queueing) so an in-flight `/api/session/active` publication
/// guard sees the change even when an earlier routing job on that lane is still blocked.
pub(super) fn observe_native_placement_change(app: &crate::App, event: &Value) {
    let kind = event["type"].as_str().unwrap_or_default();
    if matches!(kind, "session.moved" | "session.deleted") {
        let affected = event["data"]["sessionID"]
            .as_str()
            .or_else(|| event["data"]["session"]["id"].as_str())
            .or_else(|| event["data"]["id"].as_str())
            .filter(|s| *s != "global" && crate::opencode::valid_id(s));
        app.note_session_placement_change(affected);
    }
}

impl Lanes {
    /// Queues a root event job behind its lane, starting the lane when idle; false past the budget.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_root(
        self: &Arc<Self>,
        app: &Shared,
        routes: &Arc<Routes>,
        key: String,
        bytes: usize,
        event: Value,
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        generation: u64,
        app_generation: u64,
    ) -> bool {
        self.enqueue_root_with_raw(app, routes, key, bytes, event, None, endpoint, received, generation, app_generation)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_root_with_raw(
        self: &Arc<Self>,
        app: &Shared,
        routes: &Arc<Routes>,
        key: String,
        bytes: usize,
        event: Value,
        raw_event: Option<Arc<str>>,
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        generation: u64,
        app_generation: u64,
    ) -> bool {
        observe_native_placement_change(app, &event);
        if self.bytes.fetch_add(bytes, Relaxed) + bytes > ROUTING_BYTES {
            self.bytes.fetch_sub(bytes, Relaxed);
            if crate::bench::fixture_route_tracing() {
                crate::bench::route_trace(format_args!(
                    "lane-failure byte-limit lane={:?} kind={} bytes={bytes} retained={}",
                    trace_lane(&key),
                    event["type"].as_str().unwrap_or("?"),
                    self.bytes.load(Relaxed)
                ));
            }
            return false;
        }
        let lease = Arc::new(BytesLease { lanes: Arc::downgrade(self), bytes });
        let job = Job {
            received_at: received.0,
            lease,
            work: JobWork::Route {
                lane_key: key,
                event: Arc::new(event),
                raw_event,
                endpoint,
                received,
                generation,
                app_generation,
            },
        };
        self.enqueue_with_key(app, routes, None, job)
    }

    pub(super) fn enqueue_deliver_job(
        self: &Arc<Self>,
        app: &Shared,
        routes: &Arc<Routes>,
        key: &str,
        job: Job,
    ) -> bool {
        self.enqueue_with_key(app, routes, Some(key), job)
    }

    fn enqueue_with_key(
        self: &Arc<Self>,
        app: &Shared,
        routes: &Arc<Routes>,
        explicit_key: Option<&str>,
        job: Job,
    ) -> bool {
        let key = explicit_key.or_else(|| job.work.route_key()).unwrap_or_default();
        if self.jobs.fetch_add(1, Relaxed) >= ROUTING_JOBS {
            self.jobs.fetch_sub(1, Relaxed);
            if crate::bench::fixture_route_tracing() {
                let queues = self.queues.lock().unwrap();
                let mut busiest: Vec<_> = queues.iter().collect();
                busiest.sort_unstable_by_key(|(_, queue)| std::cmp::Reverse(queue.len()));
                let leaders: Vec<_> = busiest
                    .iter()
                    .take(6)
                    .map(|(lane, queue)| {
                        (
                            trace_lane(lane),
                            queue.len(),
                            queue.front().map(|job| (job.work.trace_label(), job.received_at.elapsed().as_millis())),
                        )
                    })
                    .collect();
                let routes = queues
                    .iter()
                    .filter(|(lane, _)| !lane.starts_with("deliver:"))
                    .map(|(_, queue)| queue.len())
                    .sum::<usize>();
                crate::bench::route_trace(format_args!(
                    "lane-failure job-limit lane={:?} event={:?} route_waiting={routes} delivery_waiting={} busy={:?}",
                    trace_lane(key),
                    job.work.trace_label(),
                    queues.values().map(VecDeque::len).sum::<usize>() - routes,
                    leaders
                ));
            }
            return false;
        }
        let mut queues = self.queues.lock().unwrap();
        if let Some(queue) = queues.get_mut(key) {
            queue.push_back(job);
            return true;
        }
        if matches!(job.work, JobWork::Deliver { .. }) {
            self.deliver_lanes.fetch_add(1, Release);
        }
        let owned_key: Arc<str> = Arc::from(key);
        queues.insert(Arc::clone(&owned_key), VecDeque::from([job]));
        tokio::spawn(self.clone().drain(app.clone(), routes.clone(), owned_key));
        true
    }

    /// Returns a shared `Arc` snapshot of the open workspaces, reusing the previous snapshot
    /// without allocating whenever the workspace list is unchanged. Leaf lock only.
    pub(super) fn snapshot_workspaces(&self, current: &[crate::Workspace]) -> Arc<[Arc<crate::Workspace>]> {
        let mut cache = self.workspaces_cache.lock().unwrap();
        if cache.len() == current.len() && cache.iter().zip(current).all(|(cached, live)| cached.as_ref() == live) {
            return Arc::clone(&cache);
        }
        let next: Arc<[Arc<crate::Workspace>]> = current.iter().cloned().map(Arc::new).collect();
        *cache = Arc::clone(&next);
        next
    }

    /// Releases any cached workspace snapshot when a workspace closes while the stream is idle.
    pub(super) fn clear_workspaces_cache(&self) {
        *self.workspaces_cache.lock().unwrap() = Arc::default();
    }

    /// If a `deliver:{workspace_id}:{lane_key}` queue is already draining (for example after
    /// transitioning from multiple open workspaces down to one), appends `build_job()` to it
    /// so strict FIFO ordering behind earlier delivery jobs is preserved. Returns `Ok(true)`
    /// when queued, `Ok(false)` when no active delivery queue exists so the caller can deliver
    /// inline, or `Err(())` when the job budget is exhausted.
    pub(super) fn enqueue_deliver_if_active(
        &self,
        workspace_id: uuid::Uuid,
        lane_key: &str,
        build_job: impl FnOnce() -> Job,
    ) -> Result<bool, ()> {
        if self.deliver_lanes.load(Acquire) == 0 {
            return Ok(false);
        }
        let deliver_key = format!("deliver:{workspace_id}:{lane_key}");
        let mut queues = self.queues.lock().unwrap();
        let Some(queue) = queues.get_mut(deliver_key.as_str()) else {
            return Ok(false);
        };
        if self.jobs.fetch_add(1, Relaxed) >= ROUTING_JOBS {
            self.jobs.fetch_sub(1, Relaxed);
            return Err(());
        }
        queue.push_back(build_job());
        Ok(true)
    }

    #[cfg(test)]
    pub(super) fn active_deliver_lanes(&self) -> usize {
        self.deliver_lanes.load(Acquire)
    }

    pub(super) async fn run_before_deadline(&self, received_at: Instant, work: impl Future<Output = ()>) -> bool {
        let deadline = tokio::time::Instant::from_std(received_at) + ROUTING_TIMEOUT;
        let mut timed = std::pin::pin!(tokio::time::timeout_at(deadline, work));
        // Timeout polls work first. Fence every resume, including a wake with both sides ready.
        let completed = poll_fn(|cx| {
            if tokio::time::Instant::now() >= deadline {
                return Poll::Ready(false);
            }
            timed.as_mut().poll(cx).map(|result| result.is_ok())
        })
        .await;
        if !completed {
            self.failed.cancel();
        }
        completed
    }

    async fn drain(self: Arc<Self>, app: Shared, routes: Arc<Routes>, key: Arc<str>) {
        loop {
            let job = {
                let mut queues = self.queues.lock().unwrap();
                let Some(job) = queues.get_mut(&key).and_then(VecDeque::pop_front) else {
                    if queues.remove(&key).is_some() && key.starts_with("deliver:") {
                        self.deliver_lanes.fetch_sub(1, Release);
                    }
                    return;
                };
                job
            };
            let received_at = job.received_at;
            let trace = crate::bench::fixture_route_tracing().then(|| {
                let (stage, kind, located) = job.work.trace_label();
                (Instant::now(), (stage, kind.to_owned(), located))
            });
            let done = tokio::select! {
                biased;
                _ = self.failed.cancelled() => {
                    self.jobs.fetch_sub(1, Relaxed);
                    return;
                }
                done = self.run_before_deadline(received_at, async {
                    match job.work {
                        JobWork::Route { lane_key, event, raw_event, endpoint, received, generation, app_generation } => {
                            route_with_raw(
                                &app,
                                &routes,
                                &self,
                                lane_key,
                                event,
                                raw_event,
                                endpoint,
                                received,
                                generation,
                                app_generation,
                                job.lease,
                            )
                            .await;
                        }
                        JobWork::Deliver {
                            workspace,
                            event,
                            raw_event,
                            endpoint,
                            received,
                            directory,
                            resolved_directory,
                            foreign_workspace,
                            session_id,
                            app_generation,
                        } => {
                            let _lease = job.lease;
                            deliver_with_resolved(
                                &app,
                                &routes,
                                workspace,
                                event,
                                raw_event,
                                endpoint,
                                received,
                                directory,
                                resolved_directory,
                                foreign_workspace,
                                session_id,
                                app_generation,
                            )
                            .await;
                        }
                    }
                }) => done,
            };
            self.jobs.fetch_sub(1, Relaxed);
            if !done {
                if let Some((started, event)) = trace {
                    crate::bench::route_trace(format_args!(
                        "lane-failure timeout lane={:?} event={event:?} queued_ms={} running_ms={}",
                        trace_lane(&key),
                        (started - received_at).as_millis(),
                        started.elapsed().as_millis()
                    ));
                }
                return;
            }
        }
    }
}
