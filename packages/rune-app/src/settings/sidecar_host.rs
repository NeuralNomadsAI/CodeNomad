use super::ServerOwner;
#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
use crate::{State, backend::Backend};

pub(crate) fn take_pending_sidecar_open(
    s: &mut State,
) -> Option<(codenomad_client::sidecars::SideCar, Backend)> {
    let mut prefs = s.settings.shared.borrow_mut();
    let preview_allowed = prefs.managed_backend().is_some_and(|b| b.client.relayed())
        || s.settings.sidecar_host_support.sidecars_allowed(&prefs)
        || {
            #[cfg(any(target_arch = "wasm32", mobile, test))]
            {
                s.settings.web.sidecars_allowed(&prefs)
            }
            #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
            {
                false
            }
        };
    if !preview_allowed && s.settings.sidecar_host_support.pending(&prefs) {
        return None;
    }
    let pending = prefs.managed_sidecars_mut().take_pending_open()?;
    if !preview_allowed
        || prefs.authentication_required()
        || !prefs.can_retry()
        || prefs.transport_lost()
        || pending.binding_epoch != prefs.binding_epoch()
        || !pending.owner.verified_for_write(&pending.backend)
        || pending.backend.client.drop_generation() != pending.drop_generation
        || pending.backend.client.stream_drop_epoch() != pending.stream_drop_epoch
        || prefs.managed_sidecars().owner() != Some(pending.backend.client_id.as_str())
        || prefs.managed_backend().is_none_or(|backend| {
            backend.client_id != pending.backend.client_id
                || !pending.owner.verified_for_write(backend)
        })
    {
        return None;
    }
    let live = prefs
        .managed_sidecars()
        .items()
        .iter()
        .find(|item| item.id == pending.sidecar.id && item.status.is_running())?
        .clone();
    Some((live, pending.backend))
}

pub(crate) fn finish_sidecar_open(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some(opener) = &s.settings.opener {
        opener.focus();
    }
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::finish_server_open(s);
}

pub(crate) fn ensure_sidecars_loaded(s: &State) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    let backend = (!prefs.authentication_required())
        .then(|| sidecar_host(s))
        .flatten()
        .filter(|b| b.client.supports("sidecars"));
    prefs.sidecars.ensure_loaded(backend, Some(&s.wake), false)
}

fn sidecar_host(s: &State) -> Option<&Backend> {
    let launcher = s.screen.launcher()?;
    if launcher.saved_server.is_none() && launcher.authentication_required {
        return None;
    }
    crate::launcher::saved_server::host(launcher)
}

pub(crate) fn can_pick_sidecar(s: &State) -> bool {
    let prefs = s.settings.shared.borrow();
    sidecar_host(s)
        .zip(prefs.sidecars_backend())
        .is_some_and(|(host, owner)| {
            host.client_id == owner.client_id
                && s.settings.sidecar_host_support.sidecars_allowed(&prefs)
        })
}

/// The SideCars the authenticated host listed in its last successful read, kept current by its
/// events; `None` while a read is pending or after a failed one.
pub(crate) fn listed_sidecar_ids(s: &State) -> Option<Vec<String>> {
    let host = sidecar_host(s)?;
    let prefs = s.settings.shared.borrow();
    if prefs.authentication_required() {
        return None;
    }
    let listed = prefs.sidecars.listed(host)?;
    Some(listed.iter().map(|i| i.id.clone()).collect())
}

/// Rereads the host's SideCars once when the last successful read belongs to an earlier
/// connection, so `listed_sidecar_ids` answers again.
pub(crate) fn reread_stale_sidecars(s: &State) {
    // An unverified host fails the read at once, and a failed read that is not parked would retry
    // every poll: wait for verification.
    let Some(host) = sidecar_host(s)
        .filter(|b| b.client.supports("sidecars") && ServerOwner::backend_verified(b))
    else {
        return;
    };
    let mut prefs = s.settings.shared.borrow_mut();
    if !prefs.authentication_required() && prefs.sidecars.stale_for(host) {
        prefs.sidecars.request_fresh_load(Some(host), Some(&s.wake));
    }
}

pub(crate) fn sidecars_snapshot(s: &State) -> Vec<codenomad_client::sidecars::SideCar> {
    let mut items = s.settings.shared.borrow().sidecars.items().to_vec();
    items.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    items
}

#[cfg(test)]
pub(crate) fn seed_sidecars_for_test(
    s: &mut State,
    items: Vec<codenomad_client::sidecars::SideCar>,
) {
    if let Some(host) = sidecar_host(s).cloned() {
        s.settings
            .shared
            .borrow_mut()
            .sidecars
            .seed_read_for_test(&host, items);
    } else {
        s.settings.shared.borrow_mut().sidecars.seed_for_test(items);
    }
}

#[cfg(test)]
pub(crate) fn seed_host_sidecars_for_test(
    s: &mut State,
    items: Vec<codenomad_client::sidecars::SideCar>,
) {
    let host = sidecar_host(s).expect("a SideCar host").clone();
    s.settings
        .shared
        .borrow_mut()
        .sidecars
        .seed_read_for_test(&host, items);
}

pub(crate) fn apply_sidecar_event(
    s: &mut State,
    source_owner: Option<&str>,
    event: codenomad_client::transport::WorkspaceEvent,
) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    let session = s.transcript_display.messages.backend();
    if let Some(source) = source_owner
        && !prefs.backend.as_ref().is_some_and(|host| match session {
            Some(session) => {
                session.client_id == source && session.client.same_connection(&host.client)
            }
            None => host.client_id == source,
        })
    {
        return false;
    }
    let changed = prefs.sidecars.apply_event(event);
    if changed {
        prefs.revision += 1;
        if let Some(wake) = &prefs.window_wake {
            wake();
        }
    }
    changed
}
