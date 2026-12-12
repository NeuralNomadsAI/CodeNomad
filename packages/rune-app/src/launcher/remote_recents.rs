//! Saved servers have their own UI state. The primary host uses the Settings observer.
use super::Launcher;
use codenomad_client::{Receiver, TryRecvError, bounded, runtime::until_closed, settings::Owner};
use serde_json::Value;

pub(super) fn folders(mut state: Value) -> Option<Vec<Value>> {
    match state.get_mut("recentFolders") {
        Some(Value::Array(rows)) => Some(std::mem::take(rows)),
        None | Some(Value::Null) => Some(Vec::new()),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Refresh {
    pub(super) flight: Option<Receiver<Option<Vec<Value>>>>,
    pub(super) failed: bool,
    pub(super) requested: bool,
}

pub(super) fn poll(l: &mut Launcher, visible: bool) -> bool {
    let (Some(server), Some(backend)) = (&l.saved_server, &l.connection) else {
        return false;
    };
    let refresh = &mut l.remote_recents;
    if !visible || l.recent_writes.iter().any(|q| q.matches(backend)) {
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
                let _ = out.send(result.ok().and_then(folders)).await;
                wake();
            }
        });
        changed |= refresh.failed;
    }
    changed
}
