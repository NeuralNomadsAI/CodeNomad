#[cfg(not(target_arch = "wasm32"))]
use super::Owner;
#[cfg(any(not(target_arch = "wasm32"), test))]
use super::Preferences;
#[cfg(any(not(target_arch = "wasm32"), test))]
use crate::platform;

#[cfg(any(mobile, test))]
pub(in crate::settings) struct CloseDrain {
    started: std::time::Instant,
    last_progress: std::time::Instant,
    last_revs: Option<(u64, u64, u64)>,
    settled_ops: u32,
    max_ops: u32,
    stall_budget: std::time::Duration,
    total_budget: std::time::Duration,
    _cancel: codenomad_client::Sender<()>,
}

#[cfg(any(not(target_arch = "wasm32"), test))]
impl Preferences {
    #[cfg(not(target_arch = "wasm32"))]
    fn prepare_all_drains(&mut self, check_revisions: bool, retry_failed: bool) {
        for destination in self.destinations() {
            destination
                .borrow_mut()
                .prepare_all_drains(check_revisions, retry_failed);
        }
        let Some(backend) = &self.backend else {
            return;
        };
        let config_rev =
            check_revisions.then(|| backend.client.preferences_revision(Owner::Config));
        let state_rev = check_revisions.then(|| backend.client.preferences_revision(Owner::State));
        let server_rev =
            check_revisions.then(|| backend.client.preferences_revision(Owner::Server));
        let atomic = backend.client.supports_atomic_settings_patches();
        self.config.prepare_drain(
            config_rev,
            retry_failed,
            atomic,
            self.missions.needs_config_revalidation(),
        );
        self.state
            .prepare_drain(state_rev, retry_failed, atomic, false);
        self.server
            .prepare_drain(server_rev, retry_failed, atomic, false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn preferences_revisions(&self) -> Option<(u64, u64, u64)> {
        let backend = self.backend.as_ref()?;
        Some((
            backend.client.preferences_revision(Owner::Config),
            backend.client.preferences_revision(Owner::State),
            backend.client.preferences_revision(Owner::Server),
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::settings) fn has_unconfirmed_writes(&self) -> bool {
        let base = self.config.has_unconfirmed()
            || self
                .closing_visibility
                .as_ref()
                .is_some_and(|vis| vis.has_unresolved_write())
            || self.state.has_unconfirmed()
            || self.server.has_unconfirmed()
            || self.missions.has_unconfirmed()
            || self.speech.has_unconfirmed()
            || self.memory.has_unconfirmed_write()
            || self
                .destinations()
                .any(|destination| destination.borrow().has_unconfirmed_writes());
        #[cfg(mobile)]
        {
            base || self.opencode_install.has_unresolved_write() || self.refusal_restart_unconfirmed
        }
        #[cfg(not(mobile))]
        {
            base
        }
    }

    #[cfg(any(
        all(not(target_arch = "wasm32"), not(mobile)),
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(in crate::settings) fn flush(&mut self) -> bool {
        use std::time::{Duration, Instant};
        self.missions.suspend_reads();
        if self.backend.is_some() && !self.authentication_required {
            self.observe_transport_drops();
            self.take_invalidations();
            let mut last_revs = self.preferences_revisions();
            self.prepare_all_drains(true, true);
            // Coalesced queues hold at most 1 in-flight + 2 unsent transcript batches (Preset + Rows);
            // bound both per-flight inactivity and overall wall-clock close wait.
            if self.documents_draining() {
                let started = Instant::now();
                let stall_budget =
                    codenomad_client::http::REQUEST_TIMEOUT * 3 + Duration::from_millis(100);
                let total_budget =
                    codenomad_client::http::REQUEST_TIMEOUT * 6 + Duration::from_millis(100);
                let max_ops = 16u32.saturating_add(self.missions.pending_ops().saturating_mul(4));
                platform::block_on(async {
                    let mut last_progress = Instant::now();
                    let mut settled_ops = 0u32;
                    while self.documents_draining()
                        && started.elapsed() < total_budget
                        && last_progress.elapsed() < stall_budget
                        && settled_ops < max_ops
                    {
                        let transport_or_watch =
                            self.observe_transport_drops() | self.take_invalidations();
                        let revs = self.preferences_revisions();
                        let rev_changed = revs != last_revs;
                        last_revs = revs;
                        if transport_or_watch || rev_changed {
                            self.prepare_all_drains(rev_changed, false);
                        }
                        let (_, dropped_mid_poll, settled) = self.poll_documents_inner(false);
                        let settled = self.poll_closing_visibility() | settled;
                        if settled {
                            settled_ops += 1;
                            if !rev_changed && !dropped_mid_poll {
                                last_progress = Instant::now();
                            }
                        }
                        if dropped_mid_poll || settled {
                            self.prepare_all_drains(false, false);
                        }
                        if self.documents_draining() {
                            platform::sleep(Duration::from_millis(10)).await;
                        }
                    }
                });
            }
        }
        for destination in self.destinations() {
            destination.borrow_mut().flush();
        }
        !self.has_unconfirmed_writes()
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn begin_close_drain(
        &mut self,
        wake: Option<rune::Waker>,
    ) -> Option<CloseDrain> {
        use std::time::{Duration, Instant};
        self.missions.suspend_reads();
        if self.backend.is_none() || self.authentication_required {
            return None;
        }
        self.observe_transport_drops();
        self.take_invalidations();
        let last_revs = self.preferences_revisions();
        self.prepare_all_drains(true, true);
        if !self.documents_draining() {
            return None;
        }
        let stall_budget = codenomad_client::http::REQUEST_TIMEOUT * 3 + Duration::from_millis(100);
        let total_budget = codenomad_client::http::REQUEST_TIMEOUT * 6 + Duration::from_millis(100);
        let max_ops = 16u32.saturating_add(self.missions.pending_ops().saturating_mul(4));
        let (cancel, cancelled) = codenomad_client::bounded(1);
        if let Some(wake) = wake {
            platform::spawn(async move {
                while platform::reads::cancellable(
                    &cancelled,
                    platform::sleep(Duration::from_millis(250)),
                )
                .await
                .is_some()
                {
                    wake();
                }
            });
        }
        let now = Instant::now();
        Some(CloseDrain {
            started: now,
            last_progress: now,
            last_revs,
            settled_ops: 0,
            max_ops,
            stall_budget,
            total_budget,
            _cancel: cancel,
        })
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn step_close_drain(&mut self, drain: &mut CloseDrain) -> (bool, bool) {
        use std::time::Instant;
        if self.backend.is_none() || self.authentication_required {
            return (false, true);
        }
        if !self.documents_draining()
            || drain.started.elapsed() >= drain.total_budget
            || drain.last_progress.elapsed() >= drain.stall_budget
            || drain.settled_ops >= drain.max_ops
        {
            return (false, true);
        }
        let transport_or_watch = self.observe_transport_drops() | self.take_invalidations();
        let revs = self.preferences_revisions();
        let rev_changed = revs != drain.last_revs;
        drain.last_revs = revs;
        if transport_or_watch || rev_changed {
            self.prepare_all_drains(rev_changed, false);
        }
        let (doc_changed, dropped_mid_poll, settled) = self.poll_documents_inner(false);
        let settled = self.poll_closing_visibility() | settled;
        if settled {
            drain.settled_ops += 1;
            if !rev_changed && !dropped_mid_poll {
                drain.last_progress = Instant::now();
            }
        }
        if dropped_mid_poll || settled {
            self.prepare_all_drains(false, false);
        }
        let still_draining = self.documents_draining()
            && drain.started.elapsed() < drain.total_budget
            && drain.last_progress.elapsed() < drain.stall_budget
            && drain.settled_ops < drain.max_ops;
        (
            still_draining,
            doc_changed
                | transport_or_watch
                | rev_changed
                | dropped_mid_poll
                | settled
                | !still_draining,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn documents_draining(&self) -> bool {
        let config_refreshing = self.can_retry() && self.config.read_refreshing();
        let can_start_missions_write = self.can_retry()
            && (config_refreshing
                || (self.config_loaded()
                    && !self.config.busy_for_external_write()
                    && self
                        .backend
                        .as_ref()
                        .is_some_and(crate::settings::ServerOwner::backend_verified)));
        self.config.draining()
            || self
                .destinations()
                .any(|destination| destination.borrow().documents_draining())
            || self.visibility_draining()
            || self.state.draining()
            || self.server.draining()
            || self
                .missions
                .draining(can_start_missions_write, config_refreshing)
            || self.speech.draining()
            || self.memory.has_pending_write()
            || (self.speech.needs_reconciliation()
                && !self.server.read_failed()
                && self.server.refreshing())
    }
}
