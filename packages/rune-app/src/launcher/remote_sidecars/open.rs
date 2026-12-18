use super::super::{Launcher, device_tabs, recent, sidecars_supported, view};
use super::{ListRefresh, OPEN_FAILED, Read, Retry, browsed_server, display_items, items};
use crate::backend::Backend;
use codenomad_client::sidecars::SideCar;

pub(in crate::launcher) fn content_allowed(s: &crate::State) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    browsed_server(l).is_some()
        || (sidecars_supported(l)
            && l.version_meta.as_ref().is_some_and(|meta| {
                meta.local_request == Some(true)
                    || (meta.sidecars_allowed && s.version_refresh.sidecar_access_current(l))
            }))
}

pub(crate) fn open_recent_sidecar(s: &mut crate::State, sidecar: SideCar, tx: &mut rune::Tx) {
    open_recent_by_id(s, &sidecar.id, tx);
}

pub(in crate::launcher) fn clear_retry(l: &mut Launcher) {
    l.remote_sidecars.retry = None;
    if matches!(
        l.error,
        Some(OPEN_FAILED | "sidecars.open.notFound" | "sidecars.status.stopped")
    ) {
        l.error = None;
    }
}

pub(crate) fn open_device(s: &mut crate::State, target: device_tabs::Target, tx: &mut rune::Tx) {
    let remote = target.sidecar && !target.profile.is_empty();
    if let Some(l) = s.screen.launcher_mut() {
        clear_retry(l);
    }
    // Joining needs no Browse slot. Activation revalidates the endpoint on the tab's relay.
    if remote
        && let Some(l) = s.screen.launcher()
        && l.server_id.as_ref() == Some(&target.server)
        && let Some(selected) = &l.saved_server
        && selected.profile.id == target.profile
        && view::still_saved(s, &selected.profile)
        && let Some(backend) = browsed_server(l)
        && backend.client.server_identity() == Some(target.server.as_str())
        && let Some(key) = crate::workspace::open_tab_for_remote_sidecar(s, backend, &target.path)
        && display_items(l).any(|item| item.id == target.path && item.status.is_running())
    {
        let backend = backend.clone();
        focus_remote_sidecar(s, key, backend, &target.path, tx);
        return;
    }
    device_tabs::open(s, target.clone(), tx);
    if remote
        && let Some(l) = s.screen.launcher_mut()
        && l.saved_server
            .as_ref()
            .is_some_and(|p| p.profile.id == target.profile)
    {
        l.remote_sidecars.retry = Some(Retry {
            device: l.device_tabs.selected.clone(),
            target,
        });
    }
}

pub(in crate::launcher) fn can_retry(l: &Launcher) -> bool {
    l.error == Some(OPEN_FAILED)
        && l.remote_sidecars.retry.as_ref().is_some_and(|retry| {
            retry.device == l.device_tabs.selected
                && l.saved_server
                    .as_ref()
                    .is_some_and(|p| p.profile.id == retry.target.profile)
                && l.server_id.as_ref() == Some(&retry.target.server)
        })
}

pub(in crate::launcher) fn retry_open(s: &mut crate::State, tx: &mut rune::Tx) {
    let Some(l) = s.screen.launcher_mut().filter(|l| can_retry(l)) else {
        return;
    };
    let Some(retry) = l.remote_sidecars.retry.take() else {
        return;
    };
    if l.remote_sidecars.refresh.flight.is_none() {
        l.remote_sidecars.refresh = ListRefresh::default();
        l.remote_sidecars.read = Read::Waiting;
    }
    open_device(s, retry.target, tx);
}

pub(in crate::launcher) fn open_recent_by_id(s: &mut crate::State, id: &str, tx: &mut rune::Tx) {
    if let Some(l) = s.screen.launcher_mut() {
        l.device_tabs.cancel_open();
        clear_retry(l);
    }
    let Some(l) = s.screen.launcher().filter(|_| content_allowed(s)) else {
        return;
    };
    if let Some(selected) = &l.saved_server
        && !view::still_saved(s, &selected.profile)
    {
        return;
    }
    let running = |sc: &SideCar| sc.id == id && sc.status.is_running();
    if let Some(backend) = browsed_server(l).cloned() {
        if let Some(sidecar) = items(l).iter().find(|sc| running(sc)).cloned() {
            open_remote_sidecar(s, sidecar, backend, tx);
        } else if let (Some(selected), Some(server)) = (&l.saved_server, &l.server_id) {
            let profile = &selected.profile;
            let target = device_tabs::Target {
                key: device_tabs::key(&profile.id, server, id, true),
                profile: profile.id.clone(),
                server: server.clone(),
                path: id.into(),
                sidecar: true,
                source: profile.name.clone(),
            };
            open_device(s, target, tx);
        }
    } else if let Some(sidecar) = crate::settings::sidecars_snapshot(s)
        .into_iter()
        .find(running)
    {
        crate::workspace::open_sidecar_in_tab(s, sidecar, None, tx);
    }
}

pub(crate) fn open_remote_sidecar(
    s: &mut crate::State,
    sidecar: SideCar,
    backend: Backend,
    tx: &mut rune::Tx,
) -> bool {
    if let Some(key) = crate::workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id) {
        return focus_remote_sidecar(s, key, backend, &sidecar.id, tx);
    }
    crate::workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx)
}

fn focus_remote_sidecar(
    s: &mut crate::State,
    key: String,
    backend: Backend,
    id: &str,
    tx: &mut rune::Tx,
) -> bool {
    if let Some(l) = s.screen.launcher_mut() {
        l.device_tabs.cancel_open();
    }
    crate::workspace::select(s, &key, tx);
    if crate::workspace::active_sidecar_tab_key(s).as_ref() != Some(&key) {
        return false;
    }
    remember(s, backend, id);
    true
}

pub(crate) fn remember(s: &mut crate::State, backend: Backend, id: &str) {
    if backend.client.relayed() {
        device_tabs::remember_sidecar(s, Some(&backend), id, recent::now_epoch_ms());
    }
}
