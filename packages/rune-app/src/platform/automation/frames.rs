//! Accessibility frame capture, demand-driven freshness waits, and live ref resolution.
use super::{
    AutomationBridge, WindowContext, actions,
    dispatch::{
        TASK_ABANDONED, TASK_PENDING, TASK_RUNNING, UI_DISPATCH_TIMEOUT, dispatched_context,
        wait_channel,
    },
    lock_recover,
    snapshot::{CapturedTree, RefStore, RefTarget},
};
use rune::Runtime;
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const SNAPSHOT_WAIT_TIMEOUT: Duration = Duration::from_millis(600);
const COVERED_DRAW_RETRY_BUDGET: Duration = Duration::from_millis(1_500);
const MAX_STALE_FRAME_ATTEMPTS: usize = 3;
const FRESH_REDRAW_GRACE: Duration = Duration::from_millis(40);

pub(in crate::platform) struct FreshSnapshot {
    pub(in crate::platform) tree: Arc<CapturedTree>,
    pub(in crate::platform) context: WindowContext,
    pub(in crate::platform) document_id: String,
}

#[derive(Debug)]
pub(in crate::platform) enum SnapshotRequestError {
    Unavailable,
    Expired,
    NoFrame,
    Stale,
}

pub(super) struct FrameState {
    pub(super) generation: u64,
    pub(super) tree: Option<Arc<CapturedTree>>,
    pub(super) focused_key: Option<String>,
    pub(super) stale: bool,
}

impl AutomationBridge {
    /// Publish a committed layout only while a caller is waiting for the accessibility tree.
    pub(crate) fn on_frame_drawn<S: 'static>(&self, rt: &Runtime<S>) {
        if self.inspect_demand.load(Ordering::Acquire) > 0 {
            let focused_key = rt.presented_focus_key().map(str::to_owned);
            self.publish_accessibility_frame(&rt.accessibility_json(), focused_key);
        } else {
            self.mark_frame_stale();
        }
    }

    pub(crate) fn mark_frame_stale(&self) {
        if self.frame_stale.load(Ordering::Acquire) {
            return;
        }
        let mut guard = lock_recover(&self.frame);
        guard.stale = true;
        self.frame_stale.store(true, Ordering::Release);
        self.frame_ready.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn publish_accessibility_json(&self, a11y_json: &rune::rune_json::Value) {
        self.publish_accessibility_frame(a11y_json, None);
    }

    pub(crate) fn publish_accessibility_frame(
        &self,
        a11y_json: &rune::rune_json::Value,
        focused_key: Option<String>,
    ) {
        let Some(tree) = CapturedTree::from_accessibility_json(a11y_json) else {
            return;
        };
        let resolved_focus = if focused_key.as_deref() == Some("trigger") {
            tree.focused_key().or(focused_key)
        } else {
            focused_key.or_else(|| tree.focused_key())
        };
        let mut guard = lock_recover(&self.frame);
        let next_gen = guard.generation.wrapping_add(1).max(1);
        guard.generation = next_gen;
        self.frame_gen.store(next_gen, Ordering::Release);
        guard.focused_key = resolved_focus;
        guard.tree = Some(Arc::new(tree));
        guard.stale = false;
        self.frame_stale.store(false, Ordering::Release);
        self.frame_ready.notify_all();
    }

    pub(in crate::platform) fn frame_generation(&self) -> u64 {
        lock_recover(&self.frame).generation
    }

    pub(in crate::platform) fn frame_focus_snapshot(&self) -> (u64, Option<String>, bool) {
        let guard = lock_recover(&self.frame);
        (guard.generation, guard.focused_key.clone(), guard.stale)
    }

    pub(in crate::platform) fn hold_inspect_demand(&self) -> DemandGuard<'_> {
        DemandGuard::new(self)
    }

    pub(in crate::platform) fn ensure_fresh_tree(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Arc<CapturedTree>, SnapshotRequestError> {
        if self.active_window().is_none() {
            return Err(SnapshotRequestError::Unavailable);
        }
        if cancelled() || Instant::now() >= expires {
            return Err(SnapshotRequestError::Expired);
        }
        {
            let guard = lock_recover(&self.frame);
            if !guard.stale
                && let Some(ref tree) = guard.tree
            {
                return Ok(Arc::clone(tree));
            }
        }
        let _demand = DemandGuard::new(self);
        let has_dispatcher = self.dispatcher().is_some();
        let before_gen = self
            .sync_ui_turn(expires, cancelled)
            .unwrap_or_else(|| self.frame_generation());
        let (tree, stale, _retried) =
            self.wait_for_fresh_frame_with_retry(before_gen, has_dispatcher, expires, cancelled);
        if stale {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::Stale
            });
        }
        tree.ok_or_else(|| {
            if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::NoFrame
            }
        })
    }

    fn wait_for_fresh_frame_with_retry(
        &self,
        mut before_gen: u64,
        has_dispatcher: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> (Option<Arc<CapturedTree>>, bool, bool) {
        let max_attempts = if has_dispatcher {
            MAX_STALE_FRAME_ATTEMPTS
        } else {
            1
        };
        let budget = expires.min(Instant::now() + COVERED_DRAW_RETRY_BUDGET);
        let mut retried = false;
        for attempt in 0..max_attempts {
            if attempt > 0 {
                if cancelled() || Instant::now() >= budget {
                    break;
                }
                retried = true;
                before_gen = self
                    .sync_ui_turn(budget, cancelled)
                    .unwrap_or_else(|| self.frame_generation());
            }
            let wait_limit = budget
                .min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
                .saturating_duration_since(Instant::now());
            if !wait_limit.is_zero() {
                let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
            }
            let (tree, stale) = {
                let guard = lock_recover(&self.frame);
                (guard.tree.clone(), guard.stale)
            };
            if !stale && tree.is_some() {
                return (tree, false, retried);
            }
            if !has_dispatcher || cancelled() || Instant::now() >= budget {
                return (tree, stale, retried);
            }
        }
        let guard = lock_recover(&self.frame);
        (guard.tree.clone(), guard.stale, retried)
    }

    pub(in crate::platform) fn lookup_live_ref(
        &self,
        ref_id: &str,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<RefTarget, Value> {
        let identity = lock_recover(&self.refs)
            .get(ref_id)
            .map(|target| target.identity.clone())
            .ok_or_else(|| {
                actions::action_error(&format!("{ref_id} is no longer in the page; inspect again"))
            })?;
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        tree.resolve_ref_target(ref_id, &identity).ok_or_else(|| {
            actions::action_error(&format!("{ref_id} is no longer in the page; inspect again"))
        })
    }

    pub(in crate::platform) fn current_ref_target(&self, ref_id: &str) -> Option<RefTarget> {
        let identity = lock_recover(&self.refs)
            .get(ref_id)
            .map(|target| target.identity.clone())?;
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return None;
        }
        guard.tree.as_ref()?.resolve_ref_target(ref_id, &identity)
    }

    pub(in crate::platform) fn describe_focused(&self) -> Option<String> {
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return None;
        }
        let tree = guard.tree.as_ref()?;
        Some(
            tree.describe_focused()
                .or_else(|| guard.focused_key.clone())
                .unwrap_or_else(|| "window".to_owned()),
        )
    }

    pub(in crate::platform) fn with_refs<R>(&self, f: impl FnOnce(&mut RefStore) -> R) -> R {
        let mut guard = lock_recover(&self.refs);
        f(&mut guard)
    }

    pub(in crate::platform) fn first_scrollable_key(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<(String, [f32; 3])>, Value> {
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        Ok(tree.first_scrollable_key())
    }

    pub(in crate::platform) fn first_scrollable_center(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<[f32; 2]>, Value> {
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        Ok(tree.first_scrollable_center())
    }

    pub(in crate::platform) fn capture_fresh_snapshot(
        &self,
        session_id: Option<&str>,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<FreshSnapshot, SnapshotRequestError> {
        let Some(window) = self.active_window() else {
            return Err(SnapshotRequestError::Unavailable);
        };
        if cancelled() || Instant::now() >= expires {
            return Err(SnapshotRequestError::Expired);
        }
        let _demand = DemandGuard::new(self);
        let fallback_gen = self.frame_generation();

        // Clone the dispatcher before branching so `self.window` is never held across the UI wait.
        let dispatcher = self.dispatcher();
        let has_dispatcher = dispatcher.is_some();
        let (context, before_gen) = if let Some(dispatcher) = dispatcher {
            let (tx, rx) = mpsc::sync_channel(1);
            let state = Arc::new(AtomicU8::new(TASK_PENDING));
            let task_state = state.clone();
            let frame_gen = self.frame_gen.clone();
            let session_owned = session_id.map(str::to_owned);
            let wid = window.window_id.clone();
            let winst = window.window_instance.clone();
            if dispatcher.read_layout(Box::new(move |s| {
                if task_state
                    .compare_exchange(
                        TASK_PENDING,
                        TASK_RUNNING,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let ctx = dispatched_context(s, &wid, &winst, session_owned.as_deref());
                let _ = tx.try_send((ctx, frame_gen.load(Ordering::Acquire)));
            })) {
                wait_channel(
                    &rx,
                    expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
                    cancelled,
                )
                .or_else(|| {
                    if state
                        .compare_exchange(
                            TASK_PENDING,
                            TASK_ABANDONED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_err()
                    {
                        rx.recv_timeout(Duration::from_millis(50)).ok()
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| {
                    (
                        WindowContext::minimal(&window.window_id, &window.window_instance),
                        fallback_gen,
                    )
                })
            } else {
                (
                    WindowContext::minimal(&window.window_id, &window.window_instance),
                    fallback_gen,
                )
            }
        } else {
            (
                WindowContext::minimal(&window.window_id, &window.window_instance),
                fallback_gen,
            )
        };

        let needs_fresh_draw = {
            let guard = lock_recover(&self.frame);
            guard.stale || guard.tree.is_none()
        };
        let (tree, stale, retried) = if needs_fresh_draw {
            self.wait_for_fresh_frame_with_retry(before_gen, has_dispatcher, expires, cancelled)
        } else {
            let wait_limit = expires
                .min(Instant::now() + FRESH_REDRAW_GRACE)
                .saturating_duration_since(Instant::now());
            if !wait_limit.is_zero() {
                let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
            }
            let (tree, stale) = {
                let guard = lock_recover(&self.frame);
                (guard.tree.clone(), guard.stale)
            };
            if stale || tree.is_none() {
                self.wait_for_fresh_frame_with_retry(
                    self.frame_generation(),
                    has_dispatcher,
                    expires,
                    cancelled,
                )
            } else {
                (tree, stale, false)
            }
        };
        if stale {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::Stale
            });
        }
        let Some(tree) = tree else {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::NoFrame
            });
        };
        let context = if retried {
            self.read_context(session_id, expires, cancelled)
                .unwrap_or(context)
        } else {
            context
        };

        Ok(FreshSnapshot {
            tree,
            context,
            document_id: window.document_id,
        })
    }

    pub(in crate::platform) fn read_fresh_tree_for_wait(
        &self,
        observed_gen: u64,
        checked_once: bool,
        wait_deadline: Instant,
        request_expires: Instant,
        timeout_zero: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(u64, Arc<CapturedTree>), SnapshotRequestError> {
        if self.active_window().is_none() {
            return Err(SnapshotRequestError::Unavailable);
        }
        if cancelled() || Instant::now() >= request_expires {
            return Err(SnapshotRequestError::Expired);
        }
        {
            let guard = lock_recover(&self.frame);
            if !guard.stale
                && let Some(ref tree) = guard.tree
                && guard.generation != observed_gen
            {
                return Ok((guard.generation, Arc::clone(tree)));
            }
        }
        let effective_deadline = if !checked_once && timeout_zero {
            request_expires.min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
        } else {
            wait_deadline.min(request_expires)
        };
        if Instant::now() >= effective_deadline {
            return Err(SnapshotRequestError::Expired);
        }
        if let Some(dispatcher) = self.dispatcher() {
            let _ = dispatcher.read_layout(Box::new(|_| {}));
        }
        let step_cap = if !checked_once {
            SNAPSHOT_WAIT_TIMEOUT
        } else {
            Duration::from_millis(80)
        };
        let wait_limit = effective_deadline
            .min(Instant::now() + step_cap)
            .saturating_duration_since(Instant::now());
        let _ = self.wait_for_frame_change(observed_gen, wait_limit, cancelled);
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return Err(SnapshotRequestError::Stale);
        }
        if guard.generation == observed_gen {
            return Err(SnapshotRequestError::NoFrame);
        }
        match guard.tree.clone() {
            Some(tree) => Ok((guard.generation, tree)),
            None => Err(SnapshotRequestError::NoFrame),
        }
    }

    pub(in crate::platform) fn wait_for_frame_change(
        &self,
        since_generation: u64,
        timeout: Duration,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = lock_recover(&self.frame);
        while guard.generation == since_generation || guard.stale {
            if cancelled() || self.closed.load(Ordering::SeqCst) {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let slice = remaining.min(Duration::from_millis(25));
            let (next, _) = self
                .frame_ready
                .wait_timeout(guard, slice)
                .unwrap_or_else(|poison| poison.into_inner());
            guard = next;
        }
        true
    }
}

pub(in crate::platform) struct DemandGuard<'a> {
    bridge: &'a AutomationBridge,
}

impl<'a> DemandGuard<'a> {
    fn new(bridge: &'a AutomationBridge) -> Self {
        bridge.inspect_demand.fetch_add(1, Ordering::AcqRel);
        Self { bridge }
    }
}

impl Drop for DemandGuard<'_> {
    fn drop(&mut self) {
        if self.bridge.inspect_demand.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut guard = lock_recover(&self.bridge.frame);
            // Re-check under the frame lock so a concurrent request that started after
            // `fetch_sub` cannot have its freshly captured frame clobbered.
            if self.bridge.inspect_demand.load(Ordering::Acquire) == 0 {
                guard.stale = true;
                self.bridge.frame_stale.store(true, Ordering::Release);
                self.bridge.frame_ready.notify_all();
            }
        }
    }
}
