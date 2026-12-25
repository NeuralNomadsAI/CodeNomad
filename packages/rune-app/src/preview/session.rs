//! Session web preview lifecycle, ownership, proxy flight management, and cleanup hooks.
use super::{
    MAIN_WINDOW_ID, PreviewHost, ProxyFlight, SessionPreview, ViewKind, active_backend,
    active_session_id, active_tab_key, conflict_for_active, needs_backend_proxy,
    owns_session_preview,
    sidecar::{close_sidecar_platform, close_sidecar_preview, release_sidecar},
    sync,
};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use super::{detached, native_browser_views};
use crate::{State, backend::Backend, platform, strings};
use codenomad_client::{
    bounded,
    http::ServerSource,
    previews::{self, DEFAULT_PREVIEW_URL},
};
use rune::{Tx, edit::TextEdit};

pub(crate) fn toggle_active_session(s: &mut State, tx: &mut Tx) {
    if s.preview.active_sidecar.is_some() {
        close_active(s, tx);
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached_from(s, &session_id, &tab_key) {
        detached::redock(s, tx);
        return;
    }
    if s.preview
        .shown
        .contains(&(tab_key.clone(), session_id.clone()))
    {
        close_active(s, tx);
        return;
    }
    open_session_preview(s, &session_id, &tab_key, None, None, tx);
}

pub(crate) fn open_session_preview(
    s: &mut State,
    session_id: &str,
    tab_key: &str,
    url: Option<&str>,
    transfer_revision: Option<u64>,
    tx: &mut Tx,
) {
    // The owning tab's floating preview keeps its session: navigate it there instead of opening
    // a second view. Another tab goes through the revision-checked transfer below.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached_from(s, session_id, tab_key) {
        match url.map(previews::normalize_url) {
            Some(Ok(url)) => detached::navigate(s, &url, tx),
            Some(Err(key)) => {
                let message = strings::with_locale(crate::settings::app_locale(s), || {
                    strings::t(key).to_owned()
                });
                if let Some(entry) = s.preview.sessions.get_mut(session_id) {
                    entry.error = Some(message);
                }
            }
            None => {}
        }
        return;
    }
    if let Some(closed) = s.preview.active_sidecar.take() {
        release_sidecar(Some(closed));
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if super::elsewhere(s, session_id).is_some() {
        s.preview
            .offers
            .insert(session_id.to_owned(), url.map(str::to_owned));
        s.preview
            .shown
            .insert((tab_key.to_owned(), session_id.to_owned()));
        sync(s);
        tx.instant();
        return;
    }
    let backend = active_backend(s);
    open_docked_preview(s, session_id, tab_key, url, transfer_revision, backend, tx);
}

/// Takes the conversation's preview over from another computer, at the address a link asked for,
/// else at the one shown there.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn open_here(s: &mut State, tx: &mut Tx) {
    let Some(session) = active_session_id(s) else {
        return;
    };
    let Some(other) = super::elsewhere(s, &session) else {
        return;
    };
    let asked = s.preview.offers.remove(&session).flatten();
    let url = asked.unwrap_or(other.url);
    let (tab, backend) = (active_tab_key(s), active_backend(s));
    open_docked_preview(s, &session, &tab, Some(&url), None, backend, tx);
}

/// Closes the previews another computer took over, and the offers whose preview is gone.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn follow_other_computer(s: &mut State) {
    let mut changed = false;
    for (session, opened) in s.preview.native_browser_hold.taken_over() {
        if s.preview
            .owners
            .get(&session)
            .is_some_and(|owner| owner.opened == opened)
        {
            if detached::is_detached(s, &session) {
                detached::take(s);
            }
            s.preview.owners.release_session(&session);
            close_session_content(s, &session);
            changed = true;
        }
    }
    for session in s.preview.offers.keys().cloned().collect::<Vec<_>>() {
        if super::elsewhere(s, &session).is_none() {
            s.preview.offers.remove(&session);
            if s.preview.owners.get(&session).is_none() {
                s.preview.shown.retain(|(_, shown)| *shown != session);
                changed = true;
            }
        }
    }
    if changed {
        sync(s);
    }
}

/// The address of a link that names the computer of the conversation's server, not this one.
pub(crate) fn host_link(s: &State, href: &str) -> Option<String> {
    let url = crate::links::openable_http(href)?;
    (codenomad_client::http::is_loopback_http_url(&url)
        && active_backend(s).is_some_and(|backend| on_other_computer(&backend)))
    .then_some(url)
}

fn on_other_computer(backend: &Backend) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        backend.client.relayed()
            || platform::web_origin()
                .is_some_and(|origin| !codenomad_client::http::is_loopback_http_url(&origin))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        needs_backend_proxy(backend)
    }
}

/// Opens such a link in the conversation's preview. Returns whether it was one.
pub(crate) fn open_host_link(s: &mut State, href: &str, tx: &mut Tx) -> bool {
    let (Some(url), Some(session)) = (host_link(s, href), active_session_id(s)) else {
        return false;
    };
    let tab = active_tab_key(s);
    open_session_preview(s, &session, &tab, Some(&url), None, tx);
    true
}

pub(super) fn open_docked_preview(
    s: &mut State,
    session_id: &str,
    tab_key: &str,
    url: Option<&str>,
    transfer_revision: Option<u64>,
    backend: Option<Backend>,
    tx: &mut Tx,
) {
    if backend
        .as_ref()
        .is_some_and(|b| b.client.server_identity_mismatch())
    {
        return;
    }
    let (owner, _previous) =
        s.preview
            .owners
            .request(session_id, MAIN_WINDOW_ID, tab_key, transfer_revision);
    s.preview
        .owners
        .used(session_id.to_owned(), MAIN_WINDOW_ID, tab_key.to_owned());
    if owner.window == MAIN_WINDOW_ID && owner.instance_id == tab_key {
        // A transfer to this tab retires the previous owner's floating window.
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if detached::is_detached(s, session_id) {
            detached::take(s);
        }
        let target = url.map(previews::normalize_url).transpose().map_err(|key| {
            strings::with_locale(crate::settings::app_locale(s), || {
                strings::t(key).to_owned()
            })
        });
        let source = backend.as_ref().map(ServerSource::from);
        let restored = match s.preview.sessions.get(session_id) {
            Some(entry) if entry.matches_source(source.as_ref()) => None,
            previous => {
                let key = (source.is_some() || s.workspace.is_none())
                    .then(|| super::persistence::history_key(session_id, source.as_ref()))
                    .flatten();
                if previous.is_some() {
                    close_session_content(s, session_id);
                    s.preview.stash_history(session_id, key.as_deref());
                }
                key.and_then(|key| s.preview.take_history(session_id, &key))
            }
        };
        let restricted = backend.as_ref().is_some_and(needs_backend_proxy);
        let mut inserted = false;
        let entry = s
            .preview
            .sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| {
                if let Some(history) = restored {
                    return SessionPreview::from_history(history, restricted);
                }
                inserted = true;
                let initial = match &target {
                    Ok(Some(url)) => url.as_str(),
                    _ => DEFAULT_PREVIEW_URL,
                };
                SessionPreview::new(initial.to_owned(), restricted)
            });
        entry.source = source;
        match target {
            Ok(url) => {
                if inserted && url.is_none() {
                    s.preview.note_history_changed(session_id);
                }
                navigate_session(s, session_id, url.as_deref(), backend);
            }
            Err(error) => {
                entry.error = Some(error);
                if inserted {
                    s.preview.note_history_changed(session_id);
                }
            }
        }
    }
    s.preview
        .shown
        .insert((tab_key.to_owned(), session_id.to_owned()));
    sync(s);
    tx.instant();
}

/// A missing URL reveals the existing document. History steps have already moved the journal.
pub(super) fn navigate_session(
    s: &mut State,
    session_id: &str,
    url: Option<&str>,
    backend: Option<Backend>,
) {
    let Some(entry) = s.preview.sessions.get_mut(session_id) else {
        return;
    };
    entry.error = None;
    let remote = backend.as_ref().filter(|b| needs_backend_proxy(b));
    let target = url.unwrap_or(&entry.target_url);
    let resolved = remote.and_then(|b| entry.proxy_url_for(b, target));
    if url.is_none()
        && entry.restricted == remote.is_some()
        && (!entry.restricted || resolved.is_some())
    {
        return;
    }
    if let Some(url) = url {
        entry.address = TextEdit::new(url);
        entry.target_url = url.to_owned();
        entry.visit(url.to_owned());
    }
    let history_changed = url.is_some();
    entry.restricted = remote.is_some();
    if let Some(resolved) = resolved {
        entry.resolved_url = resolved;
        #[cfg(target_arch = "wasm32")]
        entry.history.await_frame();
    } else {
        if let Some((token, issuer)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(issuer, token);
        }
        if entry.restricted {
            let target = entry.target_url.clone();
            if history_changed {
                s.preview.note_history_changed(session_id);
            }
            start_proxy_preview_on(s, session_id, &target, backend);
            return;
        }
        entry.resolved_url.clone_from(&entry.target_url);
    }
    entry.loading = false;
    let resolved = entry.resolved_url.clone();
    if history_changed {
        s.preview.note_history_changed(session_id);
    }
    cancel_session_proxy_flight(s, session_id);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    let host = if detached::is_detached(s, session_id) {
        s.preview.detached.as_mut().map(|d| &mut d.platform)
    } else {
        native_browser_views::platform_mut(s, session_id)
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let host = s
        .preview
        .is_target(ViewKind::WebPreview, session_id)
        .then_some(&mut s.preview.platform);
    if let Some(host) = host
        && let Err(key) = host.navigate(&resolved)
    {
        let error = strings::with_locale(crate::settings::app_locale(s), || {
            strings::t(key).to_owned()
        });
        if let Some(entry) = s.preview.sessions.get_mut(session_id) {
            entry.error = Some(error);
        }
    }
}

pub(crate) fn transfer_active_ownership(s: &mut State, revision: u64, tx: &mut Tx) {
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    open_session_preview(s, &session_id, &tab_key, None, Some(revision), tx);
}

pub(crate) fn focus_active_owner(s: &mut State, tx: &mut Tx) {
    let (Some(session_id), Some(owner)) = (active_session_id(s), conflict_for_active(s)) else {
        return;
    };
    // The owner shows the preview in its floating window.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::focus(s, &session_id) {
        return;
    }
    if owner.window == MAIN_WINDOW_ID {
        let select_tab = s.preview.hooks.select_tab;
        select_tab(s, &owner.instance_id, tx);
        if active_tab_key(s) == owner.instance_id {
            if active_session_id(s).as_ref() == Some(&session_id) {
                open_session_preview(s, &session_id, &owner.instance_id, None, None, tx);
            } else {
                s.preview
                    .shown
                    .insert((owner.instance_id, session_id.clone()));
                crate::launcher::choose(s, session_id, tx);
                sync(s);
            }
        }
    }
}

pub(crate) fn close_active(s: &mut State, tx: &mut Tx) {
    s.preview.viewport_picker_scope = None;
    #[cfg(any(
        test,
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    {
        s.preview.comment = Default::default();
    }
    if s.preview.active_sidecar.is_some() {
        if let Some(tab_key) = s
            .workspace
            .as_ref()
            .and_then(|ui| ui.active_sidecar_tab_key())
        {
            let close_tab = s.preview.hooks.close_tab;
            close_tab(s, &tab_key, tx);
            return;
        }
        close_sidecar_preview(s, tx);
        return;
    }
    if let Some(session_id) = active_session_id(s) {
        let tab_key = active_tab_key(s);
        s.preview
            .shown
            .remove(&(tab_key.clone(), session_id.clone()));
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        s.preview.offers.remove(&session_id);
        release_session_owner(s, &session_id, &tab_key);
        s.preview.viewport_bounds = None;
        sync(s);
        tx.instant();
    }
}

pub(super) fn release_session_owner(s: &mut State, session_id: &str, tab_key: &str) {
    if s.preview
        .owners
        .release_session_owner(session_id, MAIN_WINDOW_ID, tab_key)
    {
        close_session_content(s, session_id);
    }
}

fn close_session_content(s: &mut State, session_id: &str) {
    // Other tabs showing the conflict prompt lose that surface with its owner.
    s.preview.shown.retain(|(_, sid)| sid != session_id);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview.parked.close_and_remove(session_id);
    cancel_session_proxy_flight(s, session_id);
    if let Some(entry) = s.preview.sessions.get_mut(session_id) {
        entry.loading = false;
        entry.native_history_known = false;
        entry.native_restore = None;
        entry.address = TextEdit::new(&entry.target_url);
        if let Some((token, backend)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(backend, token);
        }
        if entry.restricted {
            entry.resolved_url.clear();
        }
    }
    if s.preview.is_target(ViewKind::WebPreview, session_id) {
        s.preview.viewport_bounds = None;
        s.preview.platform.close();
    }
}

/// Takes the entry's live preview as the key `cleanup_proxy_token` releases.
pub(super) fn take_entry_proxy_token(entry: &mut SessionPreview) -> Option<(String, Backend)> {
    #[cfg(not(target_arch = "wasm32"))]
    drop(entry.bridge.take());
    let token = entry.proxy_token.take();
    let key = entry.proxy_capability.take().or(token);
    let backend = entry.proxy_backend.take();
    key.zip(backend)
}

fn cancel_session_proxy_flight(s: &mut State, session_id: &str) {
    if let Some(flight) = s.preview.proxy_flights.remove(session_id) {
        s.preview
            .draining_proxy_flights
            .push((flight.backend, flight.rx));
    }
}

pub(crate) fn on_tab_closed(s: &mut State, tab_key: &str) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.tab_key == tab_key)
    {
        detached::take(s);
    }
    let released = s.preview.owners.release(MAIN_WINDOW_ID, Some(tab_key));
    s.preview.shown.retain(|(tab, _)| tab != tab_key);
    for (session_id, _, _) in released {
        // A duplicate tab can explicitly reopen the session at its saved location.
        if s.preview.shown.iter().any(|(_, sid)| sid == &session_id) {
            close_session_content(s, &session_id);
        } else {
            remove_session_preview(s, &session_id);
        }
    }
    sync(s);
}

pub(crate) fn on_session_deleted(s: &mut State, session_id: &str, source: &ServerSource) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview
        .native_browser_hold
        .forget_session(session_id, |held| source.matches(held));
    s.preview.forget_saved_history(session_id, source);
    if other_server(s, session_id, source) {
        return;
    }
    if let Some(owner) = s.preview.owners.get(session_id)
        && (owner.window != MAIN_WINDOW_ID
            || !s.workspace.as_ref().map_or_else(
                || owner.instance_id == "direct",
                |ui| ui.tab_uses_server(&owner.instance_id, source),
            ))
    {
        return;
    }
    remove_session_preview(s, session_id);
    sync(s);
}

pub(crate) fn on_catalogue_session_deleted(
    s: &mut State,
    session_id: &str,
    tab: &str,
    backend: &Backend,
) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview
        .native_browser_hold
        .forget_session(session_id, |held| {
            held.base == backend.base && held.client.same_connection(&backend.client)
        });
    let source = ServerSource::from(backend);
    s.preview.forget_saved_history(session_id, &source);
    if other_server(s, session_id, &source) {
        return;
    }
    if owns_session_preview(s, session_id, tab) {
        remove_session_preview(s, session_id);
    } else if s.preview.owners.get(session_id).is_none()
        && s.preview.sessions.remove(session_id).is_some()
    {
        s.preview.note_history_removed(session_id);
    }
}

fn other_server(s: &State, session: &str, source: &ServerSource) -> bool {
    s.preview
        .sessions
        .get(session)
        .and_then(|entry| entry.source.as_ref())
        .is_some_and(|origin| !origin.same_server(source))
}

fn remove_session_preview(s: &mut State, session_id: &str) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached(s, session_id) {
        detached::take(s);
    }
    s.preview.owners.release_session(session_id);
    close_session_content(s, session_id);
    if s.preview.sessions.remove(session_id).is_some() {
        s.preview.note_history_removed(session_id);
    }
}

pub(crate) fn close_all(s: &mut State) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        s.preview.native_browser_bridge = None;
        s.preview.parked.clear();
        detached::take(s);
    }
    s.preview.platform.close();
    s.preview.viewport_bounds = None;
    s.preview.owners.release(MAIN_WINDOW_ID, None);
    s.preview.shown.clear();
    s.preview.viewport_picker_scope = None;
    #[cfg(any(
        test,
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    {
        s.preview.comment = Default::default();
    }
    release_sidecar(s.preview.active_sidecar.take());
    if let Some((_, backend, rx)) = s.preview.sidecar_flight.take() {
        s.preview.draining_proxy_flights.push((backend, rx));
    }
    for (_, flight) in s.preview.proxy_flights.drain() {
        s.preview
            .draining_proxy_flights
            .push((flight.backend, flight.rx));
    }
    let tokens: Vec<(String, Backend)> = s
        .preview
        .sessions
        .values_mut()
        .filter_map(take_entry_proxy_token)
        .collect();
    for (token, backend) in tokens {
        cleanup_proxy_token(backend, token);
    }
}

pub(super) fn start_proxy_preview(s: &mut State, session_id: &str, url: &str) {
    let backend = active_backend(s);
    start_proxy_preview_on(s, session_id, url, backend);
}

/// Issues a proxy preview through `backend`, the connection owning the session's preview.
pub(super) fn start_proxy_preview_on(
    s: &mut State,
    session_id: &str,
    url: &str,
    backend: Option<Backend>,
) {
    let Some(backend) = backend else {
        if let Some(entry) = s.preview.sessions.get_mut(session_id) {
            entry.loading = false;
            entry.resolved_url.clear();
            entry.error = Some(strings::t("rune.connect_error").to_owned());
        }
        return;
    };
    cancel_session_proxy_flight(s, session_id);
    s.preview.proxy_seq += 1;
    let request_id = s.preview.proxy_seq;
    if let Some(entry) = s.preview.sessions.get_mut(session_id) {
        entry.loading = true;
        #[cfg(target_arch = "wasm32")]
        entry.history.await_frame();
        entry.proxy_request_id = request_id;
        entry.resolved_url.clear();
    }
    let (out, rx) = bounded(1);
    let sid = session_id.to_owned();
    let target = url.to_owned();
    let wake = s.wake.clone();
    let flight_backend = backend.clone();
    s.preview.proxy_flights.insert(
        sid.clone(),
        ProxyFlight {
            request_id,
            backend: flight_backend,
            rx,
        },
    );
    platform::spawn(async move {
        let result = previews::create(&backend, &sid, &target).await;
        let _ = out.send(result).await;
        wake();
    });
}

pub(super) fn cleanup_proxy_token(backend: Backend, key: String) {
    platform::spawn(async move {
        let _ = previews::delete(&backend, &key).await;
    });
}
