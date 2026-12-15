use super::{Target, polled_section::PolledSection, write_barrier::Domain};
use crate::platform;
use codenomad_client::settings::images::{self, Mutation, Snapshot};
use rune::Waker;

mod view;
pub(super) use view::view;

enum ReadOutcome {
    Snapshot(Snapshot),
    Unsupported,
    Failed,
}

pub(super) struct Images {
    poll: PolledSection<ReadOutcome>,
    snapshot: Option<Snapshot>,
    unsupported: bool,
    generation_picker_open: bool,
    generation_info_open: bool,
    storage_info_open: bool,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            poll: PolledSection::new(Domain::Images),
            snapshot: None,
            unsupported: false,
            generation_picker_open: false,
            generation_info_open: false,
            storage_info_open: false,
        }
    }
}

impl Images {
    pub fn toggle(&mut self) {
        self.generation_picker_open = false;
        let (snapshot, unsupported, picker_open) = (
            &mut self.snapshot,
            &mut self.unsupported,
            &mut self.generation_picker_open,
        );
        self.poll.toggle(|| {
            *snapshot = None;
            *unsupported = false;
            *picker_open = false;
        });
    }

    pub fn suspend(&mut self) -> bool {
        let changed = self.poll.has_active_state()
            || self.snapshot.is_some()
            || self.unsupported
            || self.generation_picker_open;
        self.poll.suspend();
        self.reset_domain_state();
        changed
    }

    fn reset_domain_state(&mut self) {
        self.snapshot = None;
        self.unsupported = false;
        self.generation_picker_open = false;
    }

    pub fn poll(&mut self, target: Option<&Target>, wake: Option<&Waker>) -> bool {
        let Some((target, wake)) = target.zip(wake).filter(|(target, _)| target.online()) else {
            let changed = self
                .poll
                .go_offline(self.snapshot.is_some() || self.unsupported);
            self.reset_domain_state();
            return changed;
        };

        let step = self.poll.step_online(
            target,
            wake,
            self.snapshot.is_some() || self.unsupported,
            self.snapshot.is_some(),
        );
        if step.reset {
            self.reset_domain_state();
        }
        if step.location_changed {
            self.generation_picker_open = false;
        }
        if let Some(outcome) = step.outcome {
            let confirmed = match outcome {
                ReadOutcome::Snapshot(snapshot) => {
                    #[cfg(mobile)]
                    self.poll.clear_unconfirmed(target);
                    self.snapshot = Some(snapshot);
                    self.unsupported = false;
                    true
                }
                ReadOutcome::Unsupported => {
                    self.snapshot = None;
                    self.unsupported = true;
                    true
                }
                ReadOutcome::Failed => false,
            };
            self.poll.finish_read(confirmed);
        }
        if step.needs_read {
            self.spawn_read(target, wake);
        }
        step.changed
    }

    fn busy(&self) -> bool {
        self.poll.busy()
    }

    fn mutations_disabled(&self) -> bool {
        self.poll.mutations_disabled()
    }

    fn request_refresh(&mut self) {
        self.poll.request_refresh();
    }

    fn spawn_read(&mut self, target: &Target, wake: &Waker) {
        let (cancelled, out) = self.poll.start_read();
        let (backend, workspace, session, wake) = (
            target.backend.clone(),
            target.workspace.clone(),
            target.session.clone(),
            wake.clone(),
        );
        platform::spawn(async move {
            let Some(result) = platform::reads::cancellable(
                &cancelled,
                images::load(&backend, &workspace, session.as_deref()),
            )
            .await
            else {
                return;
            };
            let outcome = match result {
                Ok(Some(snapshot)) => ReadOutcome::Snapshot(snapshot),
                Ok(None) => ReadOutcome::Unsupported,
                Err(_) => ReadOutcome::Failed,
            };
            if out.send(outcome).await.is_ok() {
                wake();
            }
        });
    }

    fn save(&mut self, mutation: Mutation) {
        if self.mutations_disabled() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if snapshot.blocked_by.is_some() {
            return;
        }
        let directory = snapshot.directory.clone();
        let Some((live, guard)) = self.poll.try_begin_write() else {
            return;
        };
        self.generation_picker_open = false;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                .await
                .is_err()
            {
                guard.finish(false);
                return;
            }
            let ok = images::save(&live.backend, &live.workspace, &directory, &mutation)
                .await
                .is_ok();
            guard.finish(ok);
        });
    }

    #[cfg(test)]
    pub(super) fn is_expanded(&self) -> bool {
        self.poll.expanded
    }

    #[cfg(test)]
    pub(super) fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }

    #[cfg(test)]
    pub(super) fn is_unsupported(&self) -> bool {
        self.unsupported
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        self.poll.is_idle()
    }

    #[cfg(test)]
    pub(super) fn is_blocked(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snap| snap.blocked_by.is_some())
    }

    #[cfg(test)]
    pub(super) fn seed_for_view_test(
        &mut self,
        expanded: bool,
        snapshot: Option<Snapshot>,
        loading: bool,
    ) {
        self.poll.expanded = expanded;
        self.snapshot = snapshot;
        self.poll.seed_loading_for_test(loading);
    }
}
