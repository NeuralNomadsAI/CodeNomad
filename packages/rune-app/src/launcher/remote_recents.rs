//! Saved servers have their own UI state. The primary host uses the Settings observer.
use super::Launcher;
use crate::backend::Backend;
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    runtime::until_closed,
    settings::{Owner, PatchOutcome},
};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default, PartialEq)]
pub(super) struct Snapshot {
    pub(super) folders: Vec<Value>,
    pub(super) sidecars: HashMap<String, u64>,
    pub(super) devices: Value,
}

pub(super) fn snapshot(mut state: Value) -> Option<Snapshot> {
    let folders = match state.get_mut("recentFolders") {
        Some(Value::Array(rows)) => std::mem::take(rows),
        None | Some(Value::Null) => Vec::new(),
        _ => return None,
    };
    let sidecars = state["sidecarRecents"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, time)| Some((id.clone(), time.as_u64()?)))
        .collect();
    let devices = state
        .get_mut("deviceTabs")
        .map(Value::take)
        .unwrap_or_default();
    Some(Snapshot {
        folders,
        sidecars,
        devices,
    })
}

pub(super) struct SidecarWrite {
    backend: Backend,
    pending: serde_json::Map<String, Value>,
    sent: serde_json::Map<String, Value>,
    result: Receiver<PatchOutcome>,
}

impl SidecarWrite {
    fn matches(&self, backend: &Backend) -> bool {
        self.backend.client.same_connection(&backend.client)
            || self.backend.client.same_relay_generation(&backend.client)
    }

    fn start(backend: Backend, sent: serde_json::Map<String, Value>, wake: rune::Waker) -> Self {
        let (tx, result) = bounded(1);
        let target = backend.clone();
        let patch = serde_json::json!({"sidecarRecents": sent});
        crate::platform::spawn(async move {
            let outcome = Owner::State.patch(&target, &patch, false).await;
            let _ = tx.send(outcome).await;
            wake();
        });
        Self {
            backend,
            sent,
            pending: Default::default(),
            result,
        }
    }
}

pub(super) fn record(l: &mut Launcher, backend: Backend, id: &str, time: Option<u64>) {
    let writes = &mut l.remote_sidecar_writes;
    if let Some(write) = writes.iter_mut().find(|q| q.matches(&backend)) {
        write.pending.insert(id.into(), time.into());
    } else {
        let changes = [(id.to_owned(), Value::from(time))].into_iter().collect();
        writes.push(SidecarWrite::start(backend, changes, l.wake.clone()));
    }
}

pub(super) fn sidecar_times(l: &Launcher, backend: &Backend) -> HashMap<String, u64> {
    let mut times = l
        .saved_server
        .as_ref()
        .and_then(|s| {
            s.recent_folders
                .lock()
                .unwrap()
                .as_ref()
                .map(|r| r.sidecars.clone())
        })
        .unwrap_or_default();
    if let Some(write) = l.remote_sidecar_writes.iter().find(|q| q.matches(backend)) {
        for (id, value) in write.sent.iter().chain(&write.pending) {
            if let Some(time) = value.as_u64() {
                times.insert(id.clone(), time);
            } else {
                times.remove(id);
            }
        }
    }
    times
}

pub(super) fn settle_sidecars(l: &mut Launcher) -> (bool, bool) {
    let mut changed = false;
    let mut failed = false;
    l.remote_sidecar_writes.retain_mut(|write| {
        let result = match write.result.try_recv() {
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Closed) => PatchOutcome::Uncertain,
            Ok(result) => result,
        };
        changed = true;
        if let PatchOutcome::Applied(value) = result {
            if let Some(history) = l.saved_histories.iter().find(|h| h.matches(&write.backend))
                && let Some(rows) = history.rows.lock().unwrap().as_mut()
                && let Some(next) = snapshot(value)
            {
                rows.sidecars = next.sidecars;
            }
        } else {
            failed = true;
        }
        if l.connection.as_ref().is_some_and(|b| write.matches(b)) {
            l.remote_recents.requested = true;
        }
        if write.pending.is_empty() {
            return false;
        }
        *write = SidecarWrite::start(
            write.backend.clone(),
            std::mem::take(&mut write.pending),
            l.wake.clone(),
        );
        true
    });
    (changed, failed)
}

#[derive(Default)]
pub(super) struct Refresh {
    pub(super) flight: Option<Receiver<Option<Snapshot>>>,
    pub(super) failed: bool,
    pub(super) requested: bool,
}

pub(super) fn poll(l: &mut Launcher, visible: bool) -> bool {
    let (Some(server), Some(backend)) = (&l.saved_server, &l.connection) else {
        return false;
    };
    let refresh = &mut l.remote_recents;
    if !visible
        || l.recent_writes.iter().any(|q| q.matches(backend))
        || l.remote_sidecar_writes.iter().any(|q| q.matches(backend))
    {
        if refresh.flight.take().is_some() {
            refresh.requested = true;
        }
        return false;
    }
    let mut changed = false;
    if let Some(rx) = &refresh.flight {
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => None,
            Ok(rows) => rows,
        };
        refresh.flight = None;
        changed = refresh.failed || result.is_none();
        refresh.failed = result.is_none();
        if let Some(rows) = result {
            let mut snapshot = server.recent_folders.lock().unwrap();
            if snapshot.as_ref() != Some(&rows) {
                *snapshot = Some(rows);
                changed = true;
            }
        }
    }
    // Leave invalidations on the watch during a read, then consume them together.
    let invalidated = l
        .catalogue_watch
        .as_ref()
        .is_some_and(|watch| watch.take_ui_state_changed());
    if std::mem::take(&mut refresh.requested) || invalidated {
        let backend = backend.clone();
        let wake = l.wake.clone();
        let (out, rx) = bounded(1);
        refresh.flight = Some(rx);
        crate::platform::spawn(async move {
            if let Some(result) = until_closed(&out, Owner::State.read(&backend)).await {
                let _ = out.send(result.ok().and_then(snapshot)).await;
                wake();
            }
        });
        changed |= refresh.failed;
    }
    changed
}
