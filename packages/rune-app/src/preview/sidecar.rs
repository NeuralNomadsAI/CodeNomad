//! Integrated SideCar preview lifecycle, remote registration polling, and content capabilities.
use super::{
    PreviewHost, PreviewKey, SideCarPreview, ViewKind, active_backend, close_active,
    session::cleanup_proxy_token, sync,
};
use crate::{State, backend::Backend, platform, strings};
use codenomad_client::{
    bounded,
    previews::{self, PreviewError},
    sidecars::SideCar,
};
use rune::Tx;

pub(crate) fn open_sidecar(s: &mut State, sidecar: SideCar, tx: &mut Tx) -> bool {
    let Some(backend) = active_backend(s) else {
        return false;
    };
    open_sidecar_with_backend(s, sidecar, backend, tx);
    true
}

pub(crate) fn open_sidecar_with_backend(
    s: &mut State,
    sidecar: SideCar,
    backend: Backend,
    tx: &mut Tx,
) {
    s.close_timeline_search();
    let own_server = s.screen.launcher().is_some_and(|l| l.runs_server(&backend));
    let preview = SideCarPreview::new(sidecar, backend, own_server);
    // Only the initial mount gets a layout report at unchanged dimensions.
    s.preview.viewport_bounds = None;
    show_sidecar(s, preview, tx);
    poll_remote_registration(s, tx);
}

fn show_sidecar(s: &mut State, preview: SideCarPreview, tx: &mut Tx) {
    install_sidecar(s, preview);
    tx.instant();
}

fn install_sidecar(s: &mut State, preview: SideCarPreview) {
    let url = preview.current_url.clone();
    let key = preview.platform_key();
    if let Some((_, backend, stale)) = s.preview.sidecar_flight.take() {
        s.preview.draining_proxy_flights.push((backend, stale));
    }
    release_sidecar(s.preview.active_sidecar.replace(preview));
    request_sidecar_content(s);
    if s.preview
        .is_target(ViewKind::SideCar, &PreviewKey::sidecar(key))
    {
        if url.is_empty() {
            // Same SideCar, new capability: ensure must not reuse the revoked page.
            s.preview.platform.close();
        } else if let Err(key) = s.preview.platform.navigate(&url)
            && let Some(active) = &mut s.preview.active_sidecar
        {
            active.error = Some(strings::t(key).to_owned());
        }
    }
    sync(s);
}

fn same_sidecar_target(a: &SideCar, b: &SideCar) -> bool {
    a.port == b.port
        && a.insecure == b.insecure
        && a.prefix_mode == b.prefix_mode
        && a.status == b.status
}

fn replace_changed_endpoint(s: &mut State, saved: &SideCar) -> bool {
    if let Some(active) = &s.preview.active_sidecar
        && !same_sidecar_target(&active.sidecar, saved)
    {
        // Retire the old capability and any late creation before revalidating the new target.
        let next = SideCarPreview::new(saved.clone(), active.backend.clone(), active.own_server);
        install_sidecar(s, next);
        return true;
    }
    false
}

pub(crate) fn saved_remote_sidecar(s: &mut State, saved: &SideCar, tx: &mut Tx) {
    if replace_changed_endpoint(s, saved) {
        tx.instant();
    }
    refresh_remote_sidecar(s, tx);
}

pub(crate) fn refresh_remote_sidecar(s: &mut State, tx: &mut Tx) {
    if let Some(active) = &mut s.preview.active_sidecar
        && let Some(remote) = &mut active.remote
    {
        remote.registrations = Default::default();
        if remote.release.is_none() && s.preview.sidecar_flight.is_none() {
            remote.verified = false;
        }
        poll_remote_registration(s, tx);
    }
}

// A tab remembers the registration's ID and connection. Only a fresh list can authorize
// its initial endpoint; later reads replace the capability when that endpoint changes.
pub(super) fn poll_remote_registration(s: &mut State, tx: &mut Tx) -> bool {
    let Some(active) = &mut s.preview.active_sidecar else {
        return false;
    };
    let Some(remote) = &mut active.remote else {
        return false;
    };
    let Some(result) = remote.registrations.poll(&active.backend, &s.wake, tx) else {
        return false;
    };
    let catalog = result.ok();
    let complete = catalog.as_ref().is_some_and(|c| c.complete);
    let Some(item) = catalog.and_then(|c| {
        c.items
            .into_iter()
            .find(|item| item.id == active.sidecar.id)
    }) else {
        if complete {
            close_active(s, tx);
            return true;
        }
        if !remote.verified {
            active.error = Some(strings::t("rune.connect_error").to_owned());
        }
        return !remote.verified;
    };
    if remote.verified && active.sidecar == item {
        return false;
    }
    if let Some(ui) = &mut s.workspace {
        ui.update_remote_sidecar(&active.backend, &item.id, Some(&item));
    }
    if remote.verified && same_sidecar_target(&active.sidecar, &item) {
        active.sidecar = item;
        return true;
    }
    let running = item.status.is_running();
    let mut next = SideCarPreview::new(item, active.backend.clone(), active.own_server);
    if let Some(state) = &mut next.remote {
        state.registrations = std::mem::take(&mut remote.registrations);
        state.verified = true;
    }
    if !running {
        next.error = Some(strings::t("sidecars.open.notRunning").to_owned());
    }
    show_sidecar(s, next, tx);
    true
}

/// Asks the local host for a content capability standing for a saved server's SideCar. The
/// remote server proxies it like any of its previews: an isolated origin, no cookies and none of
/// the application privileges a host SideCar has.
fn request_sidecar_content(s: &mut State) {
    let Some(preview) = s.preview.active_sidecar.as_mut().filter(|sc| {
        sc.remote.as_ref().is_some_and(|remote| remote.verified) && sc.sidecar.status.is_running()
    }) else {
        return;
    };
    preview.error = None;
    let (out, rx) = bounded(1);
    let backend = preview.backend.clone();
    let session = format!("sidecar:{}", preview.sidecar.id);
    let target = preview.remote_target();
    s.preview.sidecar_flight = Some((preview.platform_key(), backend.clone(), rx));
    let wake = s.wake.clone();
    platform::spawn(async move {
        let _ = out
            .send(previews::create(&backend, &session, &target, false).await)
            .await;
        wake();
    });
}

pub(super) fn poll_sidecar_content(s: &mut State) -> bool {
    let result = match s
        .preview
        .sidecar_flight
        .as_ref()
        .map(|(_, _, rx)| rx.try_recv())
    {
        Some(Ok(result)) => result,
        Some(Err(codenomad_client::TryRecvError::Closed)) => Err(PreviewError::RequestFailed(None)),
        _ => return false,
    };
    let Some((key, backend, _)) = s.preview.sidecar_flight.take() else {
        return false;
    };
    let active = s
        .preview
        .active_sidecar
        .as_mut()
        .filter(|active| active.platform_key() == key && active.remote_release().is_none());
    match (result, active) {
        (Ok(content), Some(active)) => {
            let url = content.resolved_proxy_url(&backend.base);
            active.set_remote_content(&url, content.release_key().to_owned());
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(remote) = active.remote.as_mut() {
                remote.bridge = content.bridge;
            }
        }
        (Ok(content), None) => cleanup_proxy_token(backend, content.release_key().to_owned()),
        (Err(error), Some(active)) => active.error = Some(strings::t(error.i18n_key()).to_owned()),
        (Err(_), None) => {}
    }
    sync(s);
    true
}

/// Releases a saved server's SideCar capability once it stops showing.
pub(super) fn release_sidecar(preview: Option<SideCarPreview>) {
    if let Some(preview) = preview
        && let Some(key) = preview.remote_release()
    {
        cleanup_proxy_token(preview.backend.clone(), key.to_owned());
    }
}

pub(crate) fn close_sidecar_preview(s: &mut State, tx: &mut Tx) {
    if let Some(closed) = s.preview.active_sidecar.take() {
        release_sidecar(Some(closed));
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
        sync(s);
        tx.instant();
    }
}

pub(super) fn close_sidecar_platform(s: &mut State) {
    if s.preview
        .platform
        .active_key()
        .is_some_and(|(kind, _)| *kind == ViewKind::SideCar)
    {
        s.preview.platform.close();
    }
}

pub(crate) fn on_sidecar_updated(s: &mut State, owner: Option<&str>, updated: &SideCar) {
    let Some(owner) = owner else {
        return;
    };
    if let Some(active) = &mut s.preview.active_sidecar
        && active.backend.client_id == owner
        && active.sidecar.id == updated.id
    {
        if let Some(remote) = &mut active.remote {
            if &active.sidecar != updated {
                remote.registrations = Default::default();
                replace_changed_endpoint(s, updated);
            }
        } else {
            let base = active.base_url_prefix();
            active.sidecar = updated.clone();
            // The proxy address follows an edit by itself; a direct one changes with it.
            if active.base_url_prefix() != base {
                let next =
                    SideCarPreview::new(updated.clone(), active.backend.clone(), active.own_server);
                install_sidecar(s, next);
            }
        }
    }
}

pub(crate) fn on_sidecar_removed(s: &mut State, owner: Option<&str>, id: &str) {
    let Some(owner) = owner else {
        return;
    };
    if s.preview
        .active_sidecar
        .as_ref()
        .is_some_and(|active| active.backend.client_id == owner && active.sidecar.id == id)
    {
        release_sidecar(s.preview.active_sidecar.take());
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
}

pub(crate) fn close_sidecar_for_owner(s: &mut State, owner: &str) {
    if s.preview
        .active_sidecar
        .as_ref()
        .is_some_and(|active| active.backend.client_id == owner)
    {
        release_sidecar(s.preview.active_sidecar.take());
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
}
