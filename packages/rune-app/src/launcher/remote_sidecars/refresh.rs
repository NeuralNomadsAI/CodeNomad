use super::super::{Launcher, device_tabs};
use super::{OPEN_FAILED, Read, RemoteSideCars, browsed_server, clear_retry};
use crate::{backend::Backend, history::Result};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    runtime::{Instant, until_closed},
    sidecars::{Catalog, SideCar},
};
use std::time::Duration;

pub(super) const REFRESH: Duration = Duration::from_secs(5);

pub(crate) fn same_remote_server(a: &Backend, b: &Backend) -> bool {
    // Closing a Settings observer expires its live attestation, not the relay identity.
    if a.client.relayed() || b.client.relayed() {
        return a.client.same_relay_generation(&b.client)
            && a.client.server_identity() == b.client.server_identity();
    }
    a.base == b.base
        && !a.client.attestation_revoked()
        && !b.client.attestation_revoked()
        && a.client.server_identity() == b.client.server_identity()
}

pub(crate) fn apply_change(
    s: &mut crate::State,
    backend: &Backend,
    id: &str,
    saved: Option<&SideCar>,
) {
    if let Some(l) = s.screen.launcher_mut()
        && browsed_server(l).is_some_and(|b| same_remote_server(b, backend))
    {
        let list = &mut l.remote_sidecars;
        if list.generation != Some(l.connection_generation) {
            *list = RemoteSideCars {
                generation: Some(l.connection_generation),
                ..Default::default()
            };
        }
        // Drop the pre-write read. The visible surface will start a fresh one.
        list.refresh = ListRefresh::default();
        list.read = Read::Waiting;
        list.snapshot.retain(|item| item.id != id);
        list.snapshot.extend(saved.cloned());
        list.partial.retain(|sc| sc.id != id);
        list.retained.retain(|sc| sc.id != id);
    }
    if let Some(ui) = &mut s.workspace {
        ui.update_remote_sidecar(backend, id, saved);
    }
}

/// One reader per visible surface. Dropping it cancels the previous selection's read.
#[derive(Clone, Default)]
pub(crate) struct ListRefresh {
    pub(super) flight: Option<Receiver<Result<Catalog>>>,
    pub(super) next_read: Option<Instant>,
}

impl ListRefresh {
    pub(crate) fn poll(
        &mut self,
        backend: &Backend,
        wake: &codenomad_client::Wake,
        tx: &mut rune::Tx,
    ) -> Option<Result<Catalog>> {
        let now = Instant::now();
        if let Some(flight) = &self.flight {
            let result = match flight.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Closed) => Err("SideCar catalogue unavailable".into()),
                Ok(result) => result,
            };
            self.flight = None;
            self.next_read = Some(now + REFRESH);
            tx.wake_after(REFRESH);
            return Some(result);
        }
        if let Some(next) = self.next_read
            && now < next
        {
            tx.wake_after(next.saturating_duration_since(now));
            return None;
        }
        let (out, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        let backend = backend.clone();
        crate::platform::spawn(async move {
            let read = async {
                if backend.client.needs_capability_recheck()
                    || backend.client.has_unattested_stream_drop()
                {
                    backend.attest_server().await?;
                }
                codenomad_client::sidecars::catalog(&backend).await
            };
            if let Some(result) = until_closed(&out, read).await {
                let _ = out.send(result).await;
                wake();
            }
        });
        None
    }
}

// Called only for a device lookup that didn't match any confirmed registration.
pub(in crate::launcher) fn loaded(l: &mut Launcher) -> bool {
    let list = &mut l.remote_sidecars;
    if list.generation != Some(l.connection_generation) {
        return false;
    }
    list.failed_lookup = matches!(list.read, Read::Partial | Read::Failed);
    list.read == Read::Complete
}

pub(in crate::launcher) fn poll_device_tabs(s: &mut crate::State, tx: &mut rune::Tx) -> bool {
    let changed = device_tabs::poll(s, tx);
    // History can also deselect a phone when it disappears from the inventory.
    if let Some(l) = s.screen.launcher_mut()
        && l.remote_sidecars
            .retry
            .as_ref()
            .is_some_and(|retry| retry.device != l.device_tabs.selected)
    {
        clear_retry(l);
        return true;
    }
    // History queues an unresolved miss again. Only a read still in flight warrants waiting.
    if let Some(l) = s.screen.launcher_mut()
        && std::mem::take(&mut l.remote_sidecars.failed_lookup)
    {
        l.device_tabs.cancel_open();
        l.error = Some(OPEN_FAILED);
        return true;
    }
    changed
}

pub(in crate::launcher) fn poll(
    l: &mut Launcher,
    visible: bool,
    wake: &codenomad_client::Wake,
    tx: &mut rune::Tx,
) -> bool {
    let generation = l.connection_generation;
    let backend = browsed_server(l).filter(|_| visible).cloned();
    let list = &mut l.remote_sidecars;
    let scope = backend.as_ref().map(|_| generation);
    let mut changed = false;
    if list.generation != scope {
        changed = !list.snapshot.is_empty() || list.has_overlay();
        *list = RemoteSideCars {
            generation: scope,
            retry: list.retry.take().filter(|retry| {
                l.saved_server
                    .as_ref()
                    .is_some_and(|p| p.profile.id == retry.target.profile)
                    && l.server_id
                        .as_ref()
                        .is_none_or(|id| id == &retry.target.server)
            }),
            ..Default::default()
        };
    }
    let Some(backend) = backend else {
        return changed;
    };
    match list.refresh.poll(&backend, wake, tx) {
        Some(Ok(catalog)) if catalog.complete => {
            list.read = Read::Complete;
            changed |= list.has_overlay() || list.snapshot != catalog.items;
            list.snapshot = catalog.items;
            list.partial.clear();
            list.retained.clear();
        }
        Some(Ok(catalog)) => {
            list.read = Read::Partial;
            if list.partial != catalog.items {
                list.replace_partial(catalog.items);
                changed = true;
            }
        }
        Some(Err(_)) => list.read = Read::Failed,
        None if list.refresh.flight.is_some() => list.read = Read::Waiting,
        None => {}
    }
    changed
}
