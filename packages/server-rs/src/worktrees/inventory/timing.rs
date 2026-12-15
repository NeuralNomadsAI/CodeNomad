use crate::host::log_file::{self, Level};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) const SLOW_SCAN_WARN: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    ProbeRoot,
    Acquire,
    Location,
    RootProof,
    ConfigBefore,
    NativeRefresh,
    ListLock,
    NativeList,
    GitWorktreeList,
    Resolve,
    Siblings,
    Project,
    ConfigAfter,
    FinalLive,
}

impl Phase {
    const COUNT: usize = 14;

    fn index(self) -> usize {
        self as usize
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::ProbeRoot => "probe_root",
            Self::Acquire => "acquire",
            Self::Location => "location",
            Self::RootProof => "root_proof",
            Self::ConfigBefore => "config_before",
            Self::NativeRefresh => "native_refresh",
            Self::ListLock => "list_lock",
            Self::NativeList => "native_list",
            Self::GitWorktreeList => "git_worktree_list",
            Self::Resolve => "resolve",
            Self::Siblings => "siblings",
            Self::Project => "project",
            Self::ConfigAfter => "config_after",
            Self::FinalLive => "final_live",
        }
    }
}

#[derive(Default)]
pub(super) struct FallbackTiming {
    slot_wait_ns: AtomicU64,
    calls: AtomicU64,
}

impl FallbackTiming {
    pub(super) fn record(&self, wait: Duration) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let ns = wait.as_nanos().min(u64::MAX as u128) as u64;
        self.slot_wait_ns.fetch_add(ns, Ordering::Relaxed);
    }

    fn slot_wait(&self) -> Duration {
        Duration::from_nanos(self.slot_wait_ns.load(Ordering::Relaxed))
    }

    fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }
}

pub(super) struct ScanPhases {
    source: &'static str,
    read: &'static str,
    workspace_id: Uuid,
    started: Instant,
    pub(super) git: Arc<crate::git_exec::GitTiming>,
    pub(super) fallback: Arc<FallbackTiming>,
    durations: [Duration; Phase::COUNT],
    active: Option<(Phase, Instant)>,
    failed: Arc<std::sync::Mutex<Option<Phase>>>,
    pub(super) verifier: &'static str,
    pub(super) entries: usize,
    pub(super) trees: usize,
    pub(super) timed_out: bool,
}

impl ScanPhases {
    pub(super) fn new(source: &'static str, read: &'static str, workspace_id: Uuid) -> Self {
        Self {
            source,
            read,
            workspace_id,
            started: Instant::now(),
            git: Arc::new(crate::git_exec::GitTiming::default()),
            fallback: Arc::new(FallbackTiming::default()),
            durations: [Duration::ZERO; Phase::COUNT],
            active: None,
            failed: Default::default(),
            verifier: "none",
            entries: 0,
            trees: 0,
            timed_out: false,
        }
    }

    pub(super) fn enter(&mut self, phase: Phase) {
        self.leave();
        self.active = Some((phase, Instant::now()));
    }

    pub(super) fn record(&mut self, phase: Phase, elapsed: Duration) {
        self.durations[phase.index()] += elapsed;
    }

    pub(super) fn leave(&mut self) {
        if let Some((phase, started)) = self.active.take() {
            self.durations[phase.index()] += started.elapsed();
        }
    }

    pub(super) fn clear_active(&mut self) {
        self.active = None;
    }

    // The sibling runs concurrently with the active phase. Record only a returned
    // error, never cancellation when try_join! drops the losing future.
    pub(super) fn sibling<T, E, F: Future<Output = Result<T, E>>>(
        phases: Option<&Self>,
        phase: Phase,
        future: F,
    ) -> impl Future<Output = Result<T, E>> + use<T, E, F> {
        let failed = phases.map(|p| p.failed.clone());
        async move {
            future.await.inspect_err(|_| {
                if let Some(slot) = failed {
                    *slot.lock().unwrap() = Some(phase);
                }
            })
        }
    }

    pub(super) fn finish(&mut self, outcome: &'static str) {
        let stopped_in = self.failed.lock().unwrap().or(self.active.map(|(phase, _)| phase)).map(Phase::name);
        self.leave();
        let total = self.started.elapsed();
        let warn = total >= SLOW_SCAN_WARN || outcome == "timeout";
        if !warn && !log_file::enabled(Level::Debug) {
            return;
        }
        let ms = |phase: Phase| self.durations[phase.index()].as_millis();
        let mut line = format!(
            "worktree scan source={} read={} workspace={} outcome={} total_ms={} verifier={} entries={} trees={} \
             probe_root_ms={} acquire_ms={} location_ms={} root_proof_ms={} config_before_ms={} \
             native_refresh_ms={} list_lock_ms={} native_list_ms={} git_worktree_list_ms={} resolve_ms={} \
             siblings_ms={} project_ms={} config_after_ms={} final_live_ms={} \
             git_calls={} git_slot_ms={} git_exec_ms={} fallback_calls={} fallback_slot_ms={}",
            self.source,
            self.read,
            self.workspace_id,
            outcome,
            total.as_millis(),
            self.verifier,
            self.entries,
            self.trees,
            ms(Phase::ProbeRoot),
            ms(Phase::Acquire),
            ms(Phase::Location),
            ms(Phase::RootProof),
            ms(Phase::ConfigBefore),
            ms(Phase::NativeRefresh),
            ms(Phase::ListLock),
            ms(Phase::NativeList),
            ms(Phase::GitWorktreeList),
            ms(Phase::Resolve),
            ms(Phase::Siblings),
            ms(Phase::Project),
            ms(Phase::ConfigAfter),
            ms(Phase::FinalLive),
            self.git.calls(),
            self.git.slot_wait().as_millis(),
            self.git.exec().as_millis(),
            self.fallback.calls(),
            self.fallback.slot_wait().as_millis(),
        );
        if let Some(phase) = stopped_in {
            line.push_str(" stopped_in=");
            line.push_str(phase);
        }
        if warn {
            log_file::warn("worktrees", &line);
        } else {
            log_file::debug("worktrees", &line);
        }
    }
}
