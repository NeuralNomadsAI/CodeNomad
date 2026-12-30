use super::task_rows::TaskRows;
use crate::platform::{
    self,
    reads::{self, Reads},
};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    history::{Result, valid_id},
    missions::{MapHeader, MissionMap, Report},
    runtime::timeout,
};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const BUDGET: Duration = Duration::from_secs(30);

/// Two-phase cancellation token shared by Missions background reads.
///
/// Calling `mark_aborted()` flags all flights aborted before any channel closes and wakes workers,
/// so a worker releasing a `Reads::background` permit on a multi-threaded executor cannot wake a
/// queued sibling flight into opening a new socket before its own cancellation runs.
pub(super) struct CancelToken {
    aborted: Arc<AtomicBool>,
    tx: Sender<()>,
}

#[derive(Clone)]
pub(super) struct CancelSignal {
    aborted: Arc<AtomicBool>,
    rx: Receiver<()>,
}

impl CancelToken {
    pub(super) fn new() -> (Self, CancelSignal) {
        let aborted = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded(1);
        (
            Self {
                aborted: aborted.clone(),
                tx,
            },
            CancelSignal { aborted, rx },
        )
    }

    pub(super) fn mark_aborted(&self) {
        self.aborted.store(true, Ordering::Release);
    }

    pub(super) fn cancel(self) {
        self.mark_aborted();
        self.tx.close();
    }
}

impl Drop for CancelToken {
    fn drop(&mut self) {
        self.aborted.store(true, Ordering::Release);
        self.tx.close();
    }
}

impl CancelSignal {
    pub(super) fn is_cancelled(&self) -> bool {
        self.aborted.load(Ordering::Acquire) || self.rx.is_closed()
    }

    pub(super) async fn with_background<T>(
        &self,
        reads: &Reads,
        fut: impl Future<Output = T>,
    ) -> Option<T> {
        if self.is_cancelled() {
            return None;
        }
        let _permit = reads.background(&self.rx).await?;
        if self.is_cancelled() {
            return None;
        }
        reads::cancellable(&self.rx, fut).await
    }

    pub(super) async fn run<T>(&self, fut: impl Future<Output = T>) -> Option<T> {
        if self.is_cancelled() {
            return None;
        }
        reads::cancellable(&self.rx, fut).await
    }
}

#[derive(Default)]
pub(super) struct Detail {
    id: String,
    observed: Option<u64>,
    pub snapshot: Option<Snapshot>,
    active: Option<(CancelToken, Receiver<Result<MissionMap>>)>,
    pending: bool,
    auth_expired: Option<Backend>,
    pub failed: bool,
    pub map_reads: u64,
}

pub(super) struct Snapshot {
    pub header: MapHeader,
    pub tasks: Rc<TaskRows>,
    pub reports: HashMap<String, Report>,
    /// The latest change of the Mission or of a step.
    pub through: f64,
    /// The coordinator's conversation and those of the steps.
    actors: Rc<HashSet<String>>,
}

impl Snapshot {
    pub fn new(map: MissionMap) -> Self {
        let actors = std::iter::once(map.header.root.coordinator_session_id())
            .chain(map.tasks.iter().filter_map(|task| task.actor_session_id()))
            .filter(|id| valid_id(id))
            .map(str::to_owned)
            .collect();
        Self {
            header: map.header,
            tasks: Rc::new(TaskRows::new(map.tasks)),
            reports: map
                .reports
                .into_iter()
                .map(|report| (report.id.clone(), report))
                .collect(),
            through: map.through,
            actors: Rc::new(actors),
        }
    }

    pub fn task_reports(&self, task_key: &str) -> Vec<&Report> {
        let mut list: Vec<&Report> = self
            .reports
            .values()
            .filter(|report| report.task_key == task_key)
            .collect();
        list.sort_unstable_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    pub fn actors(&self) -> &HashSet<String> {
        &self.actors
    }
}

impl Detail {
    pub fn header_authoritative(&self) -> bool {
        !self.busy()
            && !self.failed
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| Some(s.header.root.revision) >= self.observed)
    }

    /// The Mission's conversations, unless a newer revision is known or its read failed.
    pub fn live_actors(&self) -> Option<&Rc<HashSet<String>>> {
        self.snapshot
            .as_ref()
            .filter(|s| !self.failed && Some(s.header.root.revision) >= self.observed)
            .map(|s| &s.actors)
    }

    pub fn current_actors(&self) -> Rc<HashSet<String>> {
        self.live_actors().cloned().unwrap_or_default()
    }

    pub fn includes_actor(&self, session_id: &str) -> bool {
        self.live_actors()
            .is_some_and(|actors| actors.contains(session_id))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn retained_bytes(&self) -> usize {
        let Some(snapshot) = &self.snapshot else {
            return 0;
        };
        let tasks = snapshot.tasks.iter().fold(0usize, |total, task| {
            total
                .saturating_add(task.id.len())
                .saturating_add(task.key.len())
                .saturating_add(task.title.len())
                .saturating_add(task.role().len())
                .saturating_add(128)
        });
        let reports = snapshot.reports.iter().fold(0usize, |total, (id, report)| {
            total
                .saturating_add(id.len())
                .saturating_add(report.task_key.len())
                .saturating_add(report.session_id.len())
                .saturating_add(report.excerpt().map_or(0, str::len))
                .saturating_add(128)
        });
        tasks.saturating_add(reports)
    }

    pub fn evict_snapshot(&mut self) -> usize {
        let before = self.retained_bytes();
        if before == 0 {
            return 0;
        }
        self.cancel();
        self.snapshot = None;
        if !self.id.is_empty() {
            self.pending = true;
        }
        before
    }

    pub fn mark_cancel(&self) {
        if let Some((cancel, _)) = &self.active {
            cancel.mark_aborted();
        }
    }

    pub fn cancel(&mut self) {
        self.active = None;
        self.pending = false;
    }

    pub fn busy(&self) -> bool {
        self.active.is_some() || self.pending
    }

    pub fn refresh(&mut self) {
        self.pending = true;
    }

    pub fn observe(&mut self, id: &str, revision: u64) {
        if self.id != id {
            self.clear();
            self.id = id.into();
        }
        self.observed = self.observed.max(Some(revision));
    }

    pub fn retry(&mut self) {
        self.pending |= self.failed;
    }

    pub fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }

    /// Mission `id` is the one shown and its read is still in flight.
    pub(in crate::missions) fn loading(&self, id: &str) -> bool {
        self.id == id && self.busy()
    }

    pub fn poll(
        &mut self,
        backend: &Backend,
        project: &str,
        id: &str,
        revision: Option<u64>,
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        let mut changed = false;
        if self.id != id {
            self.clear();
            self.id = id.into();
            self.refresh();
            changed = true;
        }
        if revision > self.observed {
            self.observed = revision;
            self.refresh();
        }
        if let Some(result) = self
            .active
            .as_ref()
            .and_then(|(_, inbox)| inbox.try_recv().ok())
        {
            self.active = None;
            self.failed = match result {
                Ok(map) if Some(map.header.root.revision) < self.observed => true,
                Ok(map) => {
                    self.observed = self.observed.max(Some(map.header.root.revision));
                    self.map_reads = self.map_reads.saturating_add(1);
                    self.snapshot = Some(Snapshot::new(map));
                    false
                }
                Err(error) => {
                    if codenomad_client::missions::is_auth_expired(&error) {
                        self.auth_expired = Some(backend.clone());
                    }
                    true
                }
            };
            changed = true;
        }
        if self.active.is_some() || !std::mem::take(&mut self.pending) {
            return changed;
        }
        let (out, inbox) = bounded(1);
        let backend = backend.clone();
        let project = project.to_owned();
        let id = self.id.clone();
        let reads = reads.clone();
        let wake = wake.clone();
        let floor = self.observed;
        let (cancel, signal) = CancelToken::new();
        self.active = Some((cancel, inbox));
        platform::spawn(async move {
            let read = async || {
                signal
                    .with_background(&reads, backend.mission_map(&project, &id))
                    .await
                    .ok_or("cancelled Mission read")?
            };
            let task = async {
                timeout(BUDGET, async {
                    let map = read().await?;
                    // An answer older than a revision already known is read once more.
                    if Some(map.header.root.revision) < floor {
                        read().await
                    } else {
                        Ok(map)
                    }
                })
                .await
                .ok_or("Mission detail read timed out")?
            };
            if let Some(answer) = signal.run(task).await
                && !signal.is_cancelled()
                && out.send(answer).await.is_ok()
            {
                wake();
            }
        });
        true
    }
}

#[cfg(test)]
mod tests;
