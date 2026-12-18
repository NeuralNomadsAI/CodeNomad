use super::super::{device_tabs, remote_recents, remote_sidecars, saved_server};
use super::{dismiss_recent_menu, recent_diff::MAX_RECENT_FOLDERS};
use crate::State;
use codenomad_client::bounded;
use rune::Tx;

fn spawn_sidecar_recents_patch(
    s: &mut State,
    changes: serde_json::Map<String, serde_json::Value>,
    notify_on_error: bool,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(backend) = saved_server::host(l).cloned() else {
        return;
    };
    let host_client_id = backend.client_id.clone();
    let wake = l.wake.clone();
    let (tx, rx) = bounded(1);
    l.sidecar_recent_save_job = Some((host_client_id, notify_on_error, rx));
    let patch = serde_json::json!({ "sidecarRecents": changes });
    crate::platform::spawn(async move {
        let outcome = codenomad_client::settings::Owner::State
            .patch(&backend, &patch, false)
            .await;
        let _ = tx.send(outcome).await;
        wake();
    });
}

fn queue_sidecar_recents_patch(
    s: &mut State,
    changes: serde_json::Map<String, serde_json::Value>,
    notify_on_error: bool,
) {
    if changes.is_empty() {
        return;
    }
    if s.screen.launcher().and_then(saved_server::host).is_none() {
        return;
    }
    let patch = serde_json::json!({ "sidecarRecents": changes });
    crate::settings::update_sidecar_recents_optimistic(s, &patch);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.sidecar_recent_save_job.is_some() {
        for (id, value) in changes {
            l.pending_sidecar_recent_patch.insert(id, value);
        }
        l.pending_sidecar_recent_notify |= notify_on_error;
    } else {
        spawn_sidecar_recents_patch(s, changes, notify_on_error);
    }
}

/// Records an opened host SideCar in `ui.sidecarRecents`, matching CN Tauri's `state.yaml`
/// schema (`Record<string, number>`) while keeping the list capped at `MAX_RECENT_FOLDERS`.
pub(crate) fn remember_sidecar_recent(s: &mut State, sidecar_id: &str, now_ms: u64) {
    if s.screen.launcher().is_some_and(device_tabs::paired) {
        device_tabs::remember_sidecar(s, None, sidecar_id, now_ms);
        return;
    }
    let id = sidecar_id.trim();
    if id.is_empty() {
        return;
    }
    if s.screen.launcher().and_then(saved_server::host).is_none()
        || (crate::settings::state_loaded(s) && crate::settings::sidecar_recents_raw(s).is_none())
    {
        return;
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.removed_sidecar_recents.remove(id);
        l.local_sidecar_recents
            .retain(|(existing, _)| existing != id);
        l.local_sidecar_recents.insert(0, (id.to_owned(), now_ms));
        if l.local_sidecar_recents.len() > MAX_RECENT_FOLDERS {
            l.local_sidecar_recents.drain(MAX_RECENT_FOLDERS..);
        }
    }
    let mut changes = serde_json::Map::new();
    for (overflow_id, _) in crate::settings::sidecar_recents(s)
        .into_iter()
        .filter(|(existing, _)| existing != id)
        .skip(MAX_RECENT_FOLDERS.saturating_sub(1))
    {
        changes.insert(overflow_id, serde_json::Value::Null);
    }
    changes.insert(id.to_owned(), now_ms.into());
    queue_sidecar_recents_patch(s, changes, false);
}

/// Removes a SideCar from `Recent tabs` without modifying its SideCar configuration.
pub(crate) fn remove_sidecar_recent(s: &mut State, sidecar_id: &str, tx: &mut Tx) {
    let id = sidecar_id.trim();
    if id.is_empty() {
        return;
    }
    dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) {
        if let Some(backend) = remote_sidecars::browsed_server(l).cloned() {
            remote_recents::record(l, backend, id, None);
        }
        tx.instant();
        return;
    }
    if crate::settings::sidecar_recents_raw(s).is_some() {
        if let Some(l) = s.screen.launcher_mut() {
            l.local_sidecar_recents
                .retain(|(existing, _)| existing != id);
            l.removed_sidecar_recents.insert(id.to_owned());
        }
        let mut changes = serde_json::Map::new();
        changes.insert(id.to_owned(), serde_json::Value::Null);
        queue_sidecar_recents_patch(s, changes, true);
    }
    tx.instant();
}

pub(in crate::launcher) fn poll_sidecar_recent_save(s: &mut State) -> bool {
    let finished = s.screen.launcher_mut().and_then(|l| {
        let (target_host, notify_on_error, rx) = l.sidecar_recent_save_job.as_ref()?;
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(codenomad_client::TryRecvError::Closed) => {
                codenomad_client::settings::PatchOutcome::Uncertain
            }
            Err(codenomad_client::TryRecvError::Empty) => return None,
        };
        let same_host =
            saved_server::host(l).is_some_and(|host| host.client_id == target_host.as_str());
        let notify = *notify_on_error || l.pending_sidecar_recent_notify;
        l.sidecar_recent_save_job = None;
        if !same_host {
            l.local_sidecar_recents.clear();
            l.removed_sidecar_recents.clear();
            l.pending_sidecar_recent_patch.clear();
            l.pending_sidecar_recent_notify = false;
            return Some(None);
        }
        Some(Some((notify, outcome)))
    });
    let Some(result) = finished else {
        return false;
    };
    let Some((notify_on_error, outcome)) = result else {
        return true;
    };
    match outcome {
        codenomad_client::settings::PatchOutcome::Applied(value) => {
            let next_queued = s.screen.launcher_mut().and_then(|l| {
                (!l.pending_sidecar_recent_patch.is_empty()).then(|| {
                    (
                        std::mem::take(&mut l.pending_sidecar_recent_patch),
                        std::mem::take(&mut l.pending_sidecar_recent_notify),
                    )
                })
            });
            if let Some((changes, next_notify)) = next_queued {
                spawn_sidecar_recents_patch(s, changes, next_notify);
            } else {
                if let Some(l) = s.screen.launcher_mut() {
                    l.local_sidecar_recents.clear();
                    l.removed_sidecar_recents.clear();
                }
                crate::settings::apply_sidecar_recents_snapshot(s, &value);
            }
        }
        codenomad_client::settings::PatchOutcome::Rejected
        | codenomad_client::settings::PatchOutcome::Uncertain => {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending_sidecar_recent_patch.clear();
                l.pending_sidecar_recent_notify = false;
                l.local_sidecar_recents.clear();
                l.removed_sidecar_recents.clear();
            }
            crate::settings::invalidate_state_snapshot(s);
            if notify_on_error
                && let Some(host) = s.screen.launcher().and_then(saved_server::host).cloned()
            {
                let loc = crate::settings::app_locale(s);
                crate::strings::with_locale(loc, || {
                    crate::shell::notifications::emit_from(
                        s,
                        host,
                        crate::shell::notifications::Category::Settings,
                        crate::strings::t("settings.preferenceSaveFailed").into(),
                        true,
                    );
                });
            }
        }
    }
    true
}
