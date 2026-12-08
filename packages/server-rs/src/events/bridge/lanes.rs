//! Per-lane FIFO queues, memory/job backpressure budget and placement-change ingress tracking.
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{
    delivery::{deliver, route},
    routes::Routes,
};
use crate::{Shared, shared::panic_guard::Lock};

/// Bound the work held by one connection and stop a blocked lane monopolizing it.
const ROUTING_JOBS: usize = 2048;
pub(super) const LANE_JOBS: usize = 256;
pub(super) const ROUTING_BYTES: usize = 32 << 20;
pub(super) const ROUTING_TIMEOUT: Duration = Duration::from_secs(60);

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
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        generation: u64,
        app_generation: u64,
    },
    Deliver {
        workspace: crate::Workspace,
        event: Arc<Value>,
        endpoint: Arc<crate::opencode::Endpoint>,
        received: (Instant, i64),
        directory: Option<Arc<str>>,
        foreign_workspace: bool,
        session_id: Option<Arc<str>>,
        app_generation: u64,
    },
}

pub(super) struct Job {
    pub(super) received_at: Instant,
    pub(super) lease: Arc<BytesLease>,
    pub(super) work: JobWork,
}

#[derive(Clone, Copy)]
enum Recovery {
    Route { generation: u64, app_generation: u64 },
    Deliver { workspace: uuid::Uuid, app_generation: u64 },
}

impl JobWork {
    fn recovery(&self) -> Recovery {
        match self {
            Self::Route { generation, app_generation, .. } => {
                Recovery::Route { generation: *generation, app_generation: *app_generation }
            }
            Self::Deliver { workspace, app_generation, .. } => {
                Recovery::Deliver { workspace: workspace.id, app_generation: *app_generation }
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<(Option<Recovery>, Job)>,
    /// One marker for a run of refused jobs. It stays behind already admitted events.
    gap: Option<Recovery>,
}

/// One upstream connection's lanes. `closed` is cancelled only by the upstream owner.
#[derive(Default)]
pub(super) struct Lanes {
    queues: Lock<HashMap<String, Queue>>,
    jobs: AtomicUsize,
    bytes: AtomicUsize,
    pub(super) closed: CancellationToken,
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
    /// Queues a root event behind its lane, resynchronizing on a budget refusal.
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
        observe_native_placement_change(app, &event);
        if self.bytes.fetch_add(bytes, Relaxed) + bytes > ROUTING_BYTES {
            self.bytes.fetch_sub(bytes, Relaxed);
            self.reject_root(app, routes, &key, generation, app_generation);
            return false;
        }
        let lease = Arc::new(BytesLease { lanes: Arc::downgrade(self), bytes });
        let job = Job {
            received_at: received.0,
            lease,
            work: JobWork::Route {
                lane_key: key.clone(),
                event: Arc::new(event),
                endpoint,
                received,
                generation,
                app_generation,
            },
        };
        self.enqueue_job(app, routes, key, job)
    }

    pub(super) fn enqueue_job(self: &Arc<Self>, app: &Shared, routes: &Arc<Routes>, key: String, job: Job) -> bool {
        let mut queues = self.queues.lock().unwrap();
        if self.jobs.load(Relaxed) >= ROUTING_JOBS
            || queues.get(&key).is_some_and(|queue| queue.jobs.len() >= LANE_JOBS)
        {
            let recovery = job.work.recovery();
            if let Some(queue) = queues.get_mut(&key) {
                queue.gap = Some(recovery);
                return false;
            }
            drop(queues);
            self.recover(app, routes, &key, recovery);
            return false;
        }
        self.jobs.fetch_add(1, Relaxed);
        if let Some(queue) = queues.get_mut(&key) {
            queue.jobs.push_back((queue.gap.take(), job));
            return true;
        }
        queues.insert(key.clone(), Queue { jobs: VecDeque::from([(None, job)]), gap: None });
        tokio::spawn(self.clone().drain(app.clone(), routes.clone(), key));
        true
    }

    pub(super) fn reject_root(
        &self,
        app: &Shared,
        routes: &Arc<Routes>,
        key: &str,
        generation: u64,
        app_generation: u64,
    ) {
        let recovery = Recovery::Route { generation, app_generation };
        if !self.mark_gap(key, recovery) {
            self.recover(app, routes, key, recovery);
        }
    }

    fn mark_gap(&self, key: &str, recovery: Recovery) -> bool {
        let mut queues = self.queues.lock().unwrap();
        let Some(queue) = queues.get_mut(key) else { return false };
        queue.gap = Some(recovery);
        true
    }

    fn recover(&self, app: &Shared, routes: &Arc<Routes>, key: &str, recovery: Recovery) {
        match recovery {
            Recovery::Route { generation, app_generation } => {
                routes.forget_lane(key, generation);
                // Before workspace fanout, ownership (including move destinations) is unresolved.
                // Place each pulse after that recipient's already routed events of this lane.
                let recipients: Vec<_> = app.inner.lock().unwrap().workspaces.iter().map(|w| w.id).collect();
                for workspace in recipients {
                    if !self.mark_gap(
                        &format!("deliver:{workspace}:{key}"),
                        Recovery::Deliver { workspace, app_generation },
                    ) {
                        self.resync_workspace(app, routes, workspace, app_generation);
                    }
                }
            }
            Recovery::Deliver { workspace, app_generation } => {
                self.resync_workspace(app, routes, workspace, app_generation);
            }
        }
    }

    fn resync_workspace(&self, app: &Shared, routes: &Arc<Routes>, workspace: uuid::Uuid, app_generation: u64) {
        self.receipts.rescan_workspace(workspace);
        routes.request_routing_resync(app, workspace, app_generation);
    }

    async fn drain(self: Arc<Self>, app: Shared, routes: Arc<Routes>, key: String) {
        loop {
            let (gap, job) = {
                let mut queues = self.queues.lock().unwrap();
                let Some(queue) = queues.get_mut(&key) else { return };
                if self.closed.is_cancelled() {
                    self.jobs.fetch_sub(queue.jobs.len(), Relaxed);
                    queues.remove(&key);
                    return;
                }
                if let Some((gap, job)) = queue.jobs.pop_front() {
                    (gap, Some(job))
                } else if let Some(gap) = queue.gap.take() {
                    (Some(gap), None)
                } else {
                    queues.remove(&key);
                    return;
                }
            };
            if let Some(gap) = gap {
                self.recover(&app, &routes, &key, gap);
            }
            let Some(job) = job else { continue };
            let timeout = ROUTING_TIMEOUT.saturating_sub(job.received_at.elapsed());
            let recovery = job.work.recovery();
            if timeout.is_zero() {
                drop(job);
                self.jobs.fetch_sub(1, Relaxed);
                self.recover(&app, &routes, &key, recovery);
                tokio::task::consume_budget().await;
                continue;
            }
            let done = tokio::select! {
                biased;
                _ = self.closed.cancelled() => None,
                done = tokio::time::timeout(timeout, async {
                    match job.work {
                        JobWork::Route { lane_key, event, endpoint, received, generation, app_generation } => {
                            route(
                                &app,
                                &routes,
                                &self,
                                lane_key,
                                event,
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
                            endpoint,
                            received,
                            directory,
                            foreign_workspace,
                            session_id,
                            app_generation,
                        } => {
                            let _lease = job.lease;
                            deliver(
                                &app,
                                &routes,
                                workspace,
                                event,
                                endpoint,
                                received,
                                directory,
                                foreign_workspace,
                                session_id,
                                app_generation,
                            )
                            .await;
                        }
                    }
                }) => Some(done),
            };
            self.jobs.fetch_sub(1, Relaxed);
            if matches!(done, Some(Err(_))) {
                self.recover(&app, &routes, &key, recovery);
            }
            tokio::task::consume_budget().await;
        }
    }
}
