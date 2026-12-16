use super::{LoadStamp, PendingSideCarOpen, SharedSideCars};
use crate::{platform, strings::t};
use codenomad_client::{
    bounded,
    sidecars::{self, SideCar},
    transport::WorkspaceEvent,
};

impl SharedSideCars {
    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn has_unconfirmed(&self) -> bool {
        self.uncertain.is_some()
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn has_unacknowledged_unconfirmed(&self) -> bool {
        self.uncertain
            .as_ref()
            .is_some_and(|u| !u.close_warning_acknowledged)
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn acknowledge_close_warning(&mut self) {
        if let Some(uncertain) = &mut self.uncertain {
            uncertain.close_warning_acknowledged = true;
        }
    }

    pub(in crate::settings) fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub(crate) fn items(&self) -> &[SideCar] {
        &self.items
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn loaded(&self) -> bool {
        self.loaded
    }

    pub(crate) fn parked(&self) -> bool {
        self.parked
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn mutation_blocked(&self) -> bool {
        self.settings_mutation_active.get() || self.uncertain.is_some()
    }

    pub(crate) fn request_open(
        &mut self,
        pending: PendingSideCarOpen,
        main_wake: Option<&rune::Waker>,
    ) {
        self.pending_open = Some(pending);
        if let Some(wake) = main_wake {
            wake();
        }
    }

    pub(crate) fn take_pending_open(&mut self) -> Option<PendingSideCarOpen> {
        self.pending_open.take()
    }

    pub(crate) fn reset_for_owner(&mut self, owner: Option<&str>) {
        if self.owner.as_deref() != owner
            || (owner.is_none()
                && (!self.items.is_empty()
                    || self.loaded
                    || self.parked
                    || self.error.is_some()
                    || self.flight.is_some()
                    || self.pending_open.is_some()))
        {
            self.owner = owner.map(str::to_owned);
            self.items.clear();
            self.loading = false;
            self.loaded = false;
            self.parked = false;
            self.error = None;
            self.last_ok_load = None;
            self.last_failed_load = None;
            self.flight = None;
            self.trailing_refresh = false;
            self.trailing_wake = None;
            self.flight_events.clear();
            self.pending_open = None;
        }
    }

    pub(crate) fn upsert(&mut self, sidecar: SideCar) {
        if let Some(slot) = self.items.iter_mut().find(|item| item.id == sidecar.id) {
            *slot = sidecar;
        } else {
            self.items.push(sidecar);
        }
        self.items
            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
    }

    /// The list of the host's last successful read, kept current by its events, while no read
    /// is pending and the last one succeeded.
    pub(crate) fn listed(&self, backend: &crate::backend::Backend) -> Option<&[SideCar]> {
        (self.loaded && self.flight.is_none() && !self.parked)
            .then_some(())
            .and(self.ok_load_seq_for(backend))
            .map(|_| self.items.as_slice())
    }

    /// Whether the last successful read belongs to an earlier connection of `backend`'s host and
    /// none is pending or failed since: one fresh read settles it.
    pub(crate) fn stale_for(&self, backend: &crate::backend::Backend) -> bool {
        self.loaded
            && self.flight.is_none()
            && !self.parked
            && self.ok_load_seq_for(backend).is_none()
    }

    pub(crate) fn apply_event(&mut self, event: WorkspaceEvent) -> bool {
        if self.flight.is_some() {
            let (id, value) = match &event {
                WorkspaceEvent::SidecarUpdated(item) => (&item.id, Some(item.clone())),
                WorkspaceEvent::SidecarRemoved { id } => (id, None),
                _ => return false,
            };
            self.flight_events.insert(id.clone(), value);
        }
        if !self.loaded {
            return false;
        }
        match event {
            WorkspaceEvent::SidecarUpdated(sidecar) => {
                self.upsert(sidecar);
                true
            }
            WorkspaceEvent::SidecarRemoved { id } => {
                let before = self.items.len();
                self.remove(&id);
                self.items.len() != before
            }
            _ => false,
        }
    }

    pub(crate) fn ok_load_seq_for(&self, backend: &crate::backend::Backend) -> Option<u64> {
        self.last_ok_load
            .as_ref()
            .filter(|stamp| stamp.matches(backend))
            .map(|stamp| stamp.seq)
    }

    pub(crate) fn failed_load_seq_for(&self, backend: &crate::backend::Backend) -> Option<u64> {
        self.last_failed_load
            .as_ref()
            .filter(|stamp| stamp.matches(backend))
            .map(|stamp| stamp.seq)
    }

    fn drop_stale_flight(&mut self, backend: &crate::backend::Backend) {
        if self
            .flight
            .as_ref()
            .is_some_and(|(stamp, _)| !stamp.matches(backend))
        {
            self.flight = None;
            self.trailing_refresh = false;
            self.trailing_wake = None;
            self.flight_events.clear();
            self.loading = false;
        }
    }

    pub(crate) fn ensure_loaded(
        &mut self,
        backend: Option<&crate::backend::Backend>,
        wake: Option<&rune::Waker>,
        force: bool,
    ) -> bool {
        let Some(backend) = backend else {
            self.reset_for_owner(None);
            return false;
        };
        self.reset_for_owner(Some(&backend.client_id));
        self.drop_stale_flight(backend);
        if !crate::settings::ServerOwner::backend_verified(backend) {
            return false;
        }
        if self.flight.is_some() {
            if force {
                self.trailing_refresh = true;
                if let Some(wake) = wake {
                    self.trailing_wake = Some(wake.clone());
                }
            }
            return false;
        }
        // The observer wakes us after reattestation. Starting a rejected read here would
        // wake the poller again immediately while the connection is still down.
        if (self.loaded || self.parked) && !force {
            return false;
        }
        self.start_load(backend, wake);
        true
    }

    /// Starts a fresh post-mutation `GET /api/sidecars` only when no older load is in flight,
    /// returning its monotonic sequence number so callers never settle against an older read.
    pub(crate) fn request_fresh_load(
        &mut self,
        backend: Option<&crate::backend::Backend>,
        wake: Option<&rune::Waker>,
    ) -> Option<u64> {
        let backend = backend?;
        self.reset_for_owner(Some(&backend.client_id));
        self.drop_stale_flight(backend);
        if self.flight.is_some() || !crate::settings::ServerOwner::backend_verified(backend) {
            return None;
        }
        Some(self.start_load(backend, wake))
    }

    fn start_load(&mut self, backend: &crate::backend::Backend, wake: Option<&rune::Waker>) -> u64 {
        self.loading = true;
        self.parked = false;
        self.error = None;
        self.trailing_refresh = false;
        self.trailing_wake = None;
        self.flight_events.clear();
        self.next_load_seq = self.next_load_seq.wrapping_add(1).max(1);
        let seq = self.next_load_seq;
        let (out, rx) = bounded(1);
        let stamp = LoadStamp::for_backend(backend, seq);
        let stamp_check = stamp.clone();
        self.flight = Some((stamp, rx));
        let backend = backend.clone();
        let wake = wake.cloned();
        let connect_error = t("rune.connect_error").to_owned();
        platform::spawn(async move {
            let attested_ok = || {
                stamp_check.matches(&backend)
                    && crate::settings::ServerOwner::backend_verified(&backend)
            };
            // Re-attest live HTTP routing before and after listing when server attestation is
            // tracked so a replacement server on the same URL cannot falsely confirm a mutation.
            let result = if !attested_ok() {
                Err(connect_error)
            } else if backend.client.tracks_server_attestation()
                && (backend.attest_server().await.is_err() || !attested_ok())
            {
                Err(connect_error)
            } else {
                match sidecars::catalog(&backend).await {
                    Ok(catalog) => {
                        let post_ok = attested_ok()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && attested_ok();
                        if post_ok {
                            Ok(catalog)
                        } else {
                            Err(connect_error)
                        }
                    }
                    Err(e) => Err(e.to_string()),
                }
            };
            let _ = out.send(result).await;
            if let Some(wake) = wake {
                wake();
            }
        });
        seq
    }

    pub(crate) fn poll(&mut self, current_backend: Option<&crate::backend::Backend>) -> bool {
        let Some((stamp, rx)) = &self.flight else {
            return false;
        };
        let stale = current_backend.is_none_or(|backend| {
            !stamp.matches(backend) || !crate::settings::ServerOwner::backend_verified(backend)
        });
        if stale {
            if current_backend.is_some_and(|backend| {
                backend.client_id == stamp.owner
                    && !crate::settings::ServerOwner::backend_verified(backend)
            }) {
                self.parked = true;
                self.error = Some(t("rune.connect_error").to_owned());
            }
            self.flight = None;
            self.trailing_refresh = false;
            self.trailing_wake = None;
            self.flight_events.clear();
            self.loading = false;
            return true;
        }
        let stamp = stamp.clone();
        match rx.try_recv() {
            Ok(result) => {
                self.flight = None;
                self.loading = false;
                let events = std::mem::take(&mut self.flight_events);
                let trailing = std::mem::take(&mut self.trailing_refresh);
                let trailing_wake = self.trailing_wake.take();
                match result {
                    Ok(catalog) => {
                        if !trailing {
                            self.items = catalog.items;
                            self.loaded = true;
                            self.parked = !catalog.complete;
                            self.error = None;
                            // Partial rows are displayable, but cannot settle writes or prune tabs.
                            if catalog.complete {
                                self.last_ok_load = Some(stamp);
                            } else {
                                self.last_ok_load = None;
                                self.last_failed_load = Some(stamp);
                            }
                            for (id, update) in events {
                                // The server stamps updates in fixed-width UTC. On a tie the
                                // list wins: an older event may still be in transit.
                                if let Some(item) = update {
                                    if !self.items.iter().any(|listed| {
                                        listed.id == id && listed.updated_at >= item.updated_at
                                    }) {
                                        self.upsert(item);
                                    }
                                } else {
                                    self.remove(&id);
                                }
                            }
                        }
                    }
                    Err(err) => {
                        if !trailing {
                            self.parked = true;
                            self.error = Some(err);
                            self.last_failed_load = Some(stamp);
                        }
                    }
                }
                if trailing
                    && let Some(backend) = current_backend.filter(|b| {
                        self.owner.as_deref() == Some(b.client_id.as_str())
                            && crate::settings::ServerOwner::backend_verified(b)
                    })
                {
                    self.start_load(backend, trailing_wake.as_ref());
                }
                true
            }
            Err(codenomad_client::TryRecvError::Closed) => {
                self.flight = None;
                self.flight_events.clear();
                self.loading = false;
                let trailing = std::mem::take(&mut self.trailing_refresh);
                let trailing_wake = self.trailing_wake.take();
                if trailing
                    && let Some(backend) = current_backend.filter(|b| {
                        self.owner.as_deref() == Some(b.client_id.as_str())
                            && crate::settings::ServerOwner::backend_verified(b)
                    })
                {
                    self.start_load(backend, trailing_wake.as_ref());
                } else {
                    self.parked = true;
                    self.last_failed_load = Some(stamp);
                }
                true
            }
            Err(codenomad_client::TryRecvError::Empty) => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test(&mut self, items: Vec<SideCar>) {
        self.items = items;
        self.loaded = true;
        self.loading = false;
        self.error = None;
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test_with_owner(&mut self, owner: &str, items: Vec<SideCar>) {
        self.owner = Some(owner.to_owned());
        self.seed_for_test(items);
    }

    /// As a successful read from `backend` listing `items`.
    #[cfg(test)]
    pub(crate) fn seed_read_for_test(
        &mut self,
        backend: &crate::backend::Backend,
        items: Vec<SideCar>,
    ) {
        self.seed_for_test_with_owner(&backend.client_id, items);
        self.last_ok_load = Some(LoadStamp::for_backend(backend, 1));
    }
}
