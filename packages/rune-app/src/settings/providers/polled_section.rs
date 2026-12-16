//! Shared write-barrier and read-flight polling state for expandable provider sections.
use super::{
    Target,
    write_barrier::{self, Domain},
};
use crate::backend::Backend;
use codenomad_client::{Receiver, Sender, bounded};
use rune::Waker;

use std::future::Future;

#[cfg(not(target_arch = "wasm32"))]
pub(super) trait SectionFuture: Future + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Future + Send + 'static> SectionFuture for T {}

#[cfg(target_arch = "wasm32")]
pub(super) trait SectionFuture: Future + 'static {}
#[cfg(target_arch = "wasm32")]
impl<T: Future + 'static> SectionFuture for T {}

pub(super) fn online_pair<'a>(
    target: Option<&'a Target>,
    wake: Option<&'a Waker>,
) -> Option<(&'a Target, &'a Waker)> {
    target.zip(wake).filter(|(target, _)| target.online())
}

pub(super) fn spawn_write<Fut>(guard: write_barrier::Guard, write: Fut)
where
    Fut: SectionFuture<Output = bool>,
{
    #[cfg(mobile)]
    let marker_gen = crate::platform::storage::android_startup_generation();
    crate::platform::spawn(async move {
        #[cfg(mobile)]
        if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
            .await
            .is_err()
        {
            guard.finish(false);
            return;
        }
        let ok = write.await;
        guard.finish(ok);
    });
}

type ScopeKey = (String, String, Option<String>);

#[derive(Clone)]
pub(super) struct LiveTarget {
    pub(super) backend: Backend,
    pub(super) workspace: String,
    pub(super) wake: Waker,
}

pub(super) struct OnlineStep<R> {
    pub(super) changed: bool,
    pub(super) reset: bool,
    pub(super) location_changed: bool,
    pub(super) outcome: Option<R>,
    pub(super) needs_read: bool,
}

pub(super) struct PolledSection<R> {
    domain: Domain,
    observer: u64,
    pub(super) expanded: bool,
    scope_id: Option<ScopeKey>,
    authority: u64,
    seen: Option<u64>,
    seen_location: Option<u64>,
    live: Option<LiveTarget>,
    read_flight: Option<(Sender<()>, Receiver<R>)>,
    write_active: bool,
    seen_settled_id: Option<u64>,
    trailing: bool,
    keep_error: bool,
    stale_after_write: bool,
    pub(super) error: bool,
}

impl<R> PolledSection<R> {
    pub(super) fn new(domain: Domain) -> Self {
        Self {
            domain,
            observer: write_barrier::next_observer(),
            expanded: false,
            scope_id: None,
            authority: 0,
            seen: None,
            seen_location: None,
            live: None,
            read_flight: None,
            write_active: false,
            seen_settled_id: None,
            trailing: false,
            keep_error: false,
            stale_after_write: false,
            error: false,
        }
    }

    pub(super) fn toggle(&mut self, on_collapse: impl FnOnce()) {
        self.expanded = !self.expanded;
        if !self.expanded {
            self.reset_read_state();
            on_collapse();
        }
        if let Some(live) = &self.live {
            (live.wake)();
        }
    }

    pub(super) fn has_active_state(&self) -> bool {
        self.live.is_some()
            || self.write_active
            || self.seen_settled_id.is_some()
            || self.scope_id.is_some()
            || self.read_flight.is_some()
            || self.error
    }

    pub(super) fn suspend(&mut self) {
        self.live = None;
        self.write_active = false;
        self.seen_settled_id = None;
        self.reset_read_state();
    }

    fn reset_read_state(&mut self) {
        self.scope_id = None;
        self.authority = 0;
        self.seen = None;
        self.seen_location = None;
        self.read_flight = None;
        self.trailing = false;
        self.keep_error = false;
        self.stale_after_write = false;
        self.error = false;
    }

    fn same_scope(&self, target: &Target) -> bool {
        self.scope_id
            .as_ref()
            .is_some_and(|(client, workspace, session)| {
                client == &target.backend.client_id
                    && workspace == &target.workspace
                    && session == &target.session
            })
            && self.authority == target.provider_authority()
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn matches_scope(&self, target: &Target) -> bool {
        self.expanded
            && self.same_scope(target)
            && self.seen_location == Some(target.location_epoch())
    }

    pub(super) fn go_offline(&mut self, has_extra_data: bool) -> bool {
        let changed =
            has_extra_data || self.read_flight.is_some() || self.error || self.write_active;
        self.live = None;
        self.write_active = false;
        self.seen_settled_id = None;
        self.reset_read_state();
        changed
    }

    pub(super) fn step_online(
        &mut self,
        target: &Target,
        wake: &Waker,
        has_extra_data: bool,
        has_snapshot: bool,
    ) -> OnlineStep<R> {
        let next_live = LiveTarget {
            backend: target.backend.clone(),
            workspace: target.workspace.clone(),
            wake: wake.clone(),
        };
        let obs = write_barrier::observe(
            self.domain,
            &target.backend.base,
            &target.workspace,
            self.observer,
            self.expanded,
            wake,
        );

        if !self.expanded {
            let had_data = has_extra_data
                || self.read_flight.is_some()
                || self.error
                || self.write_active != obs.active;
            self.live = Some(next_live);
            self.write_active = obs.active;
            self.seen_settled_id = None;
            if had_data {
                self.reset_read_state();
            }
            return OnlineStep {
                changed: had_data,
                reset: had_data,
                location_changed: false,
                outcome: None,
                needs_read: false,
            };
        }

        let mut changed = false;
        let mut reset = false;
        if !self.same_scope(target) {
            self.reset_read_state();
            self.scope_id = Some((
                target.backend.client_id.clone(),
                target.workspace.clone(),
                target.session.clone(),
            ));
            self.authority = target.provider_authority();
            self.seen_location = Some(target.location_epoch());
            self.seen_settled_id = Some(obs.settled_id);
            changed = true;
            reset = true;
        }
        self.live = Some(next_live);

        let mut location_changed = false;
        let target_location = target.location_epoch();
        if self.seen_location != Some(target_location) {
            self.seen_location = Some(target_location);
            if has_snapshot {
                self.stale_after_write = true;
            }
            self.read_flight = None;
            self.trailing = true;
            location_changed = true;
            changed = true;
        }

        if obs.active {
            if !self.write_active {
                self.write_active = true;
                changed = true;
            }
            if self.read_flight.take().is_some() {
                changed = true;
            }
            self.trailing = true;
        } else {
            let was_writing = std::mem::take(&mut self.write_active);
            let newly_settled = obs.settled_id != 0
                && self
                    .seen_settled_id
                    .is_some_and(|seen| seen != obs.settled_id);
            if was_writing || newly_settled {
                self.seen_settled_id = Some(obs.settled_id);
                self.stale_after_write = true;
                self.read_flight = None;
                self.trailing = true;
                changed = true;
            }
            if obs.unseen_error {
                self.keep_error = true;
                self.error = true;
                changed = true;
            }
        }

        let target_rev = target.revision();
        if self.seen != Some(target_rev) {
            self.seen = Some(target_rev);
            self.trailing = true;
        }

        let mut outcome = None;
        if let Some((_, rx)) = &self.read_flight {
            match rx.try_recv() {
                Ok(result) => {
                    self.read_flight = None;
                    if !self.trailing && !self.write_active {
                        outcome = Some(result);
                    }
                    changed = true;
                }
                Err(_) if rx.is_closed() => {
                    self.read_flight = None;
                    if !self.trailing && !self.write_active {
                        self.error = true;
                        self.keep_error = false;
                    }
                    changed = true;
                }
                Err(_) => {}
            }
        }

        let mut needs_read = false;
        if self.trailing && self.read_flight.is_none() && !self.write_active {
            self.trailing = false;
            needs_read = true;
            changed = true;
        }

        OnlineStep {
            changed,
            reset,
            location_changed,
            outcome,
            needs_read,
        }
    }

    pub(super) fn finish_read(&mut self, confirmed: bool) {
        if confirmed {
            self.stale_after_write = false;
            self.error = self.keep_error;
        } else {
            self.error = true;
        }
        self.keep_error = false;
    }

    #[cfg(mobile)]
    pub(super) fn clear_unconfirmed(&self, target: &Target) {
        write_barrier::clear_unconfirmed(self.domain, &target.backend.base, &target.workspace);
    }

    pub(super) fn busy(&self) -> bool {
        self.read_flight.is_some() || self.write_active
    }

    pub(super) fn mutations_disabled(&self) -> bool {
        self.write_active || self.stale_after_write
    }

    pub(super) fn request_refresh(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        if self.busy() {
            return;
        }
        write_barrier::clear_unseen_error(self.domain, &live.backend.base, &live.workspace);
        self.keep_error = false;
        self.error = false;
        self.trailing = true;
        (live.wake)();
    }

    fn start_read(&mut self) -> (Receiver<()>, Sender<R>) {
        let (cancel, cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        self.read_flight = Some((cancel, rx));
        (cancelled, out)
    }

    pub(super) fn spawn_read<Fut>(
        &mut self,
        target: &Target,
        wake: &Waker,
        load: impl FnOnce(Backend, String, Option<String>) -> Fut,
    ) where
        R: Send + 'static,
        Fut: SectionFuture<Output = R>,
    {
        let (cancelled, out) = self.start_read();
        let task = load(
            target.backend.clone(),
            target.workspace.clone(),
            target.session.clone(),
        );
        let wake = wake.clone();
        crate::platform::spawn(async move {
            let Some(outcome) = crate::platform::reads::cancellable(&cancelled, task).await else {
                return;
            };
            if out.send(outcome).await.is_ok() {
                wake();
            }
        });
    }

    pub(super) fn try_begin_write(&mut self) -> Option<(LiveTarget, write_barrier::Guard)> {
        if self.mutations_disabled() {
            return None;
        }
        let live = self.live.clone()?;
        let Some(guard) = write_barrier::try_begin(
            self.domain,
            &live.backend.base,
            &live.workspace,
            self.observer,
            live.wake.clone(),
        ) else {
            self.write_active = true;
            return None;
        };
        self.read_flight = None;
        self.trailing = false;
        self.keep_error = false;
        self.error = false;
        self.write_active = true;
        Some((live, guard))
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        !self.busy() && !self.trailing
    }

    #[cfg(test)]
    pub(super) fn seed_loading_for_test(&mut self, loading: bool) {
        self.read_flight = loading.then(|| {
            let (cancel, _) = bounded(1);
            let (_, rx) = bounded(1);
            (cancel, rx)
        });
    }
}
