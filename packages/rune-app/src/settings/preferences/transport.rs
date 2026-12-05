use super::Preferences;
use crate::{backend::Backend, platform};
use codenomad_client::settings::PreferencesWatch;
use std::sync::atomic::Ordering;

impl Preferences {
    pub(in crate::settings) fn set_native_stream_online(
        &mut self,
        workspace: &str,
        connected: bool,
    ) {
        if connected {
            self.native_stream_offline.remove(workspace);
        } else {
            if !self.native_stream_offline.contains(workspace)
                && self.native_stream_offline.len() >= 128
            {
                self.native_stream_offline.clear();
            }
            self.native_stream_offline.insert(workspace.to_owned());
        }
    }

    pub(in crate::settings) fn is_native_stream_online(&self, workspace: &str) -> bool {
        !self.native_stream_offline.contains(workspace)
    }

    pub(in crate::settings) fn clear_native_stream_state(&mut self) {
        self.native_stream_offline.clear();
        self.pending_native_outage = false;
    }

    pub(in crate::settings) fn set_pending_native_outage(&mut self, pending: bool) {
        self.pending_native_outage = pending;
    }

    pub(in crate::settings) fn take_pending_native_outage(&mut self) -> bool {
        std::mem::take(&mut self.pending_native_outage)
    }

    pub(in crate::settings) fn set_direct_access_lock(
        &self,
        owner: String,
        lock: codenomad_client::Receiver<()>,
    ) {
        *self.direct_access_lock.lock().unwrap() = Some((owner, lock));
    }

    pub(in crate::settings) fn clear_direct_access_lock(&self) {
        *self.direct_access_lock.lock().unwrap() = None;
    }

    pub(in crate::settings) fn direct_access_locked(&self, owner: Option<&str>) -> bool {
        let Some(owner) = owner else {
            return false;
        };
        let guard = self.direct_access_lock.lock().unwrap();
        guard
            .as_ref()
            .is_some_and(|(lock_owner, rx)| lock_owner == owner && !rx.is_closed())
    }

    pub(in crate::settings) fn take_finished_direct_access_lock(
        &self,
        owner: Option<&str>,
    ) -> bool {
        let mut guard = self.direct_access_lock.lock().unwrap();
        let finished = guard.as_ref().is_some_and(|(_, rx)| rx.is_closed());
        if !finished {
            return false;
        }
        let lock_owner = guard.take().map(|(id, _)| id);
        owner.is_some() && owner == lock_owner.as_deref()
    }

    fn seen_drop(&self, client_id: &str) -> u64 {
        self.seen_drops
            .iter()
            .find(|(seen_id, _)| seen_id == client_id)
            .map_or(0, |(_, count)| *count)
    }

    pub(super) fn active_client_ids(&self, backend: &Backend) -> Vec<String> {
        let mut ids = Vec::new();
        let healthy_observed: Vec<_> = self
            .observed_clients
            .iter()
            .filter(|(id, healthy)| {
                *healthy && backend.client.transport_drops(id) == self.seen_drop(id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        if !healthy_observed.is_empty() {
            ids.extend(healthy_observed);
        } else {
            ids.extend(self.observed_clients.iter().map(|(id, _)| id.clone()));
        }
        if let Some(stream) = &self.stream {
            let id = stream.client_id();
            if !ids.iter().any(|existing| existing == id) {
                ids.push(id.to_owned());
            }
        }
        if let Some(id) = &self.closing_stream_client_id
            && !ids.iter().any(|existing| existing == id)
        {
            ids.push(id.clone());
        }
        if ids.is_empty() {
            ids.push(backend.client_id.clone());
        }
        ids
    }

    pub(super) fn seen_drops_sum(&self, client_ids: &[String]) -> u64 {
        client_ids.iter().map(|id| self.seen_drop(id)).sum()
    }

    pub(super) fn sync_drop_watch(&mut self) {
        let Some(backend) = &self.backend else {
            self.observed_drop_watch = None;
            return;
        };
        let mut ids = Vec::new();
        for (id, _) in &self.observed_clients {
            ids.push(id.clone());
        }
        if let Some(stream) = &self.stream {
            ids.push(stream.client_id().to_owned());
        }
        if let Some(id) = &self.closing_stream_client_id {
            ids.push(id.clone());
        }
        if ids.is_empty() {
            ids.push(backend.client_id.clone());
        }
        self.observed_drop_watch = Some(backend.client.watch_drops(&ids));
    }

    fn is_tracked_client(&self, client_id: &str) -> bool {
        self.observed_clients.iter().any(|(id, _)| id == client_id)
            || self
                .stream
                .as_ref()
                .is_some_and(|stream| stream.client_id() == client_id)
            || self.closing_stream_client_id.as_deref() == Some(client_id)
    }

    fn record_seen_drop(&mut self, client_id: &str, count: u64) -> bool {
        if let Some((_, seen)) = self.seen_drops.iter_mut().find(|(id, _)| id == client_id) {
            let dropped = count > *seen;
            *seen = count;
            dropped
        } else {
            if count == 0 {
                return false;
            }
            while self.seen_drops.len() >= 64 {
                if let Some(index) = self
                    .seen_drops
                    .iter()
                    .position(|(id, _)| !self.is_tracked_client(id))
                {
                    self.seen_drops.remove(index);
                } else {
                    break;
                }
            }
            self.seen_drops.push((client_id.to_owned(), count));
            true
        }
    }

    pub(in crate::settings) fn has_healthy_watch_stream(&self) -> bool {
        let Some(backend) = &self.backend else {
            return false;
        };
        self.stream.as_ref().is_some_and(|stream| {
            stream.is_connected() && !backend.client.is_in_outage(stream.client_id())
        })
    }

    pub(in crate::settings) fn observe_conversation_clients(&mut self, clients: &[(String, bool)]) {
        if self.observed_clients != clients {
            let previous = self.observed_clients.clone();
            let old_dropped = self.observe_transport_drops();
            let revalidated = self.config.transport_revalidated()
                || self.state.transport_revalidated()
                || self.server.transport_revalidated();
            let watch_healthy = self.has_healthy_watch_stream();
            let newly_unhealthy = revalidated
                && !watch_healthy
                && !clients.is_empty()
                && clients.iter().all(|(_, healthy)| !*healthy);
            self.observed_clients = clients.to_vec();
            self.sync_drop_watch();
            // A stream that dropped while hidden and has since reconnected (re-attesting /api/meta
            // and finishing its sync while another tab kept Preferences healthy) baselines its old
            // drop counter so closing the original tab later does not look like a new outage.
            if !self.transport_lost
                && let Some(backend) = self.backend.clone()
            {
                let still_healthy = watch_healthy
                    || clients.iter().any(|(id, healthy)| {
                        *healthy && backend.client.transport_drops(id) == self.seen_drop(id)
                    });
                if still_healthy {
                    for (id, healthy) in clients {
                        if *healthy
                            && previous
                                .iter()
                                .any(|(prev_id, prev_healthy)| prev_id == id && !*prev_healthy)
                        {
                            let drops = backend.client.transport_drops(id);
                            let _ = self.record_seen_drop(id, drops);
                        }
                    }
                }
            }
            let new_dropped = self.observe_transport_drops();
            if !old_dropped && !new_dropped && newly_unhealthy {
                self.mark_transport_lost();
            }
            let recovered = clients.iter().any(|(id, healthy)| {
                *healthy && !previous.iter().any(|(old, healthy)| old == id && *healthy)
            });
            if (old_dropped || new_dropped || self.transport_lost && recovered)
                && (self.has_healthy_watch_stream() || clients.iter().any(|(_, healthy)| *healthy))
            {
                self.revalidate_transport();
            }
        }
    }

    pub(in crate::settings) fn revalidate_transport(&mut self) {
        self.config.retry_revalidation(self.transport_lost);
        self.state.retry_revalidation(self.transport_lost);
        if self.server_active() {
            self.server.retry_revalidation(self.transport_lost);
        }
    }

    pub(in crate::settings) fn is_transport_lost(&self) -> bool {
        self.transport_lost
    }

    pub(in crate::settings) fn is_repeated_outage(&self, client_id: &str) -> bool {
        let Some(backend) = self.backend.as_ref() else {
            return false;
        };
        let seen = self.seen_drop(client_id);
        seen > 0
            && backend.client.is_in_outage(client_id)
            && backend.client.transport_drops(client_id) == seen
    }

    pub(in crate::settings) fn note_client_outage(&mut self, client_id: &str) {
        if let Some(backend) = self.backend.clone() {
            let drops = backend.client.transport_drops(client_id);
            let _ = self.record_seen_drop(client_id, drops);
        }
    }

    pub(super) fn revoke_send_authority(&self) {
        self.authority.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(in crate::settings) fn clear_transport_lost_for_test(&mut self) {
        self.transport_lost = false;
    }

    pub(in crate::settings) fn mark_transport_lost(&mut self) {
        self.revoke_send_authority();
        if let Some(backend) = self.backend.clone() {
            self.seen_drop_generation = backend.client.drop_generation();
            let mut ids = self.active_client_ids(&backend);
            for (id, _) in &self.observed_clients {
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.clone());
                }
            }
            for id in ids {
                let drops = backend.client.transport_drops(&id);
                let _ = self.record_seen_drop(&id, drops);
            }
        }
        self.config.mark_transport_lost();
        self.state.mark_transport_lost();
        self.server.mark_transport_lost();
        self.missions.on_transport_lost();
        if !self.transport_lost {
            self.transport_lost = true;
            self.revision += 1;
            for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                wake();
            }
        }
    }

    pub(super) fn observe_transport_drops(&mut self) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        let mut dropped = false;
        let stream_id = self.stream.as_ref().map(|s| s.client_id().to_owned());
        let closing_id = self.closing_stream_client_id.clone();
        let mut watch_dropped = false;
        for id in stream_id.iter().chain(closing_id.iter()) {
            let drops = backend.client.transport_drops(id);
            if self.record_seen_drop(id, drops) {
                dropped = true;
                if stream_id.as_deref() == Some(id.as_str()) {
                    watch_dropped = true;
                }
            }
        }
        let watch_continuously_healthy = !watch_dropped && self.has_healthy_watch_stream();
        let any_continuously_healthy = watch_continuously_healthy
            || (!self.observed_clients.is_empty()
                && self.observed_clients.iter().any(|(id, healthy)| {
                    *healthy && backend.client.transport_drops(id) == self.seen_drop(id)
                }));
        if self.observed_clients.is_empty() && stream_id.is_none() && closing_id.is_none() {
            let drops = backend.client.transport_drops(&backend.client_id);
            if self.record_seen_drop(&backend.client_id, drops) {
                dropped = true;
            }
        } else if !self.observed_clients.is_empty() && !any_continuously_healthy {
            let clients = self.observed_clients.clone();
            for (id, _) in &clients {
                let drops = backend.client.transport_drops(id);
                if self.record_seen_drop(id, drops) {
                    dropped = true;
                }
            }
        }
        if self
            .closing_stream
            .as_ref()
            .is_none_or(codenomad_client::Receiver::is_closed)
        {
            self.closing_stream = None;
            if self.closing_stream_client_id.take().is_some() {
                self.sync_drop_watch();
            }
        }
        let current_drop_gen = backend.client.drop_generation();
        let drop_gen_changed = current_drop_gen != self.seen_drop_generation;
        self.seen_drop_generation = current_drop_gen;
        if ((!any_continuously_healthy && drop_gen_changed) || backend.client.attestation_revoked())
            && (self.config.transport_revalidated()
                || self.state.transport_revalidated()
                || self.server.transport_revalidated())
        {
            dropped = true;
        }
        if !dropped {
            return false;
        }
        self.revoke_send_authority();
        self.config.mark_transport_lost();
        self.state.mark_transport_lost();
        self.server.mark_transport_lost();
        self.missions.on_transport_lost();
        if !self.transport_lost {
            self.transport_lost = true;
            self.revision += 1;
            for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                wake();
            }
        }
        if watch_continuously_healthy || self.observed_clients.iter().any(|(_, healthy)| *healthy) {
            self.revalidate_transport();
        }
        true
    }

    pub fn watch(&mut self, wake: &rune::Waker) {
        self.watch_project(None, wake);
    }

    pub fn watch_project(&mut self, project: Option<&str>, wake: &rune::Waker) {
        if self.authentication_required {
            return;
        }
        if self
            .stream
            .as_ref()
            .is_some_and(|watch| watch.project() != project)
        {
            self.unwatch();
        }
        if self
            .closing_stream
            .as_ref()
            .is_some_and(|reader| !reader.is_closed())
        {
            return;
        }
        self.observe_transport_drops();
        self.closing_stream = None;
        self.closing_stream_client_id = None;
        if self.stream.is_none()
            && let Some(backend) = &self.backend
        {
            let (watch, task) = PreferencesWatch::task(backend.clone(), project, wake.clone());
            self.stream = Some(watch);
            self.stream_backend = Some(backend.clone());
            self.sync_drop_watch();
            platform::spawn(task);
        }
    }

    pub fn unwatch(&mut self) {
        if self.stream.is_some() {
            self.observe_transport_drops();
            self.take_invalidations();
        }
        if let Some(watch) = self.stream.take() {
            self.stream_backend = None;
            self.closing_stream_client_id = Some(watch.client_id().to_owned());
            self.closing_stream = Some(watch.stop());
            self.sync_drop_watch();
        }
    }

    pub fn stop_before_conversation(&mut self) -> Option<codenomad_client::Receiver<()>> {
        self.unwatch();
        self.closing_stream
            .clone()
            .filter(|reader| !reader.is_closed())
    }
}
