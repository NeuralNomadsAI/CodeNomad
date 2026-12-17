//! The SideCars a browsed saved server registered, listed through the local host's relay and
//! shown as that server's preview content.

mod open;
mod refresh;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(super) use open::{can_retry, clear_retry, content_allowed, open_recent_by_id, retry_open};
pub(crate) use open::{open_device, open_recent_sidecar, open_remote_sidecar, remember};
pub(crate) use refresh::{ListRefresh, apply_change, same_remote_server};
pub(super) use refresh::{loaded, poll, poll_device_tabs};

use super::{Launcher, device_tabs};
use crate::backend::Backend;
use codenomad_client::sidecars::SideCar;

const OPEN_FAILED: &str = "sidecars.open.errorTitle";

struct Retry {
    device: Option<String>,
    target: device_tabs::Target,
}

#[derive(PartialEq)]
enum Read {
    Waiting,
    Complete,
    Partial,
    Failed,
}

impl Default for Read {
    fn default() -> Self {
        Self::Waiting
    }
}

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    snapshot: Vec<SideCar>,
    partial: Vec<SideCar>,
    retained: Vec<SideCar>,
    read: Read,
    failed_lookup: bool,
    retry: Option<Retry>,
    refresh: ListRefresh,
}

impl RemoteSideCars {
    fn has_overlay(&self) -> bool {
        !self.partial.is_empty() || !self.retained.is_empty()
    }

    fn replace_partial(&mut self, items: Vec<SideCar>) {
        let previous = std::mem::replace(&mut self.partial, items);
        let current: std::collections::HashMap<_, _> = self
            .partial
            .iter()
            .map(|sc| (sc.id.as_str(), sc.status))
            .collect();
        // Even if an older observation is evicted, never revive a stopped registration.
        for sc in &mut self.snapshot {
            if let Some(status) = current.get(sc.id.as_str()) {
                sc.status = *status;
            }
        }
        // Keep omitted rows for display only, newest first, within one response budget.
        let mut bytes = 0;
        self.retained = previous
            .into_iter()
            .chain(std::mem::take(&mut self.retained))
            .filter(|sc| !current.contains_key(sc.id.as_str()))
            .take_while(|sc| {
                bytes += size_of::<SideCar>()
                    + sc.id.capacity()
                    + sc.name.capacity()
                    + sc.created_at.capacity()
                    + sc.updated_at.capacity();
                bytes <= 2 * 1024 * 1024
            })
            .collect();
    }
}

/// The browsed saved server's connection, when its SideCars can be listed.
pub(crate) fn browsed_server(l: &Launcher) -> Option<&Backend> {
    l.saved_server.as_ref()?;
    l.connection.as_ref().filter(|backend| {
        !l.authentication_required
            && backend.client.relayed()
            && backend.client.supports("sidecars")
    })
}

// A partial response can confirm an ID, but never remove a row from the last full snapshot.
pub(crate) fn display_items(l: &Launcher) -> impl Iterator<Item = &SideCar> {
    let list = &l.remote_sidecars;
    let current = browsed_server(l).is_some() && list.generation == Some(l.connection_generation);
    let observed = list.partial.iter().chain(&list.retained);
    let updated: std::collections::HashSet<_> = observed.clone().map(|sc| sc.id.as_str()).collect();
    observed
        .chain(
            list.snapshot
                .iter()
                .filter(move |item| !updated.contains(item.id.as_str())),
        )
        .filter(move |_| current)
}

pub(crate) fn items(l: &Launcher) -> &[SideCar] {
    if browsed_server(l).is_some() && l.remote_sidecars.generation == Some(l.connection_generation)
    {
        let list = &l.remote_sidecars;
        match list.read {
            Read::Complete => &list.snapshot,
            Read::Partial => &list.partial,
            Read::Waiting | Read::Failed => &[],
        }
    } else {
        &[]
    }
}
