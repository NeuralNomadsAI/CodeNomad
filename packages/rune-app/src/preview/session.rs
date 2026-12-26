//! Session web preview lifecycle, proxy flight management, and cleanup hooks.
use super::{
    PreviewHost, PreviewKey, ProxyFlight, SessionPreview, ViewKind, active_backend, active_page,
    active_session_id, active_tab_key, needs_backend_proxy,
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
    let Some(page) = active_page(s) else {
        return;
    };
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached(s, &page) {
        detached::redock(s, tx);
        return;
    }
    if s.preview.shown.contains(&page) {
        close_active(s, tx);
        return;
    }
    // On another computer, the button shows the page open on the server's.
    s.preview.host_page = true;
    open_session_preview(s, &page.session, &page.tab, None, tx);
    s.preview.host_page = false;
}

pub(crate) fn open_session_preview(
    s: &mut State,
    session_id: &str,
    tab_key: &str,
    url: Option<&str>,
    tx: &mut Tx,
) {
    let page = PreviewKey::new(tab_key, session_id);
    // The floating preview is this tab's page: navigate it there instead of opening a second view.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached(s, &page) {
        match url.map(previews::normalize_url) {
            Some(Ok(url)) => detached::navigate(s, &url, tx),
            Some(Err(key)) => {
                let message = strings::with_locale(crate::settings::app_locale(s), || {
                    strings::t(key).to_owned()
                });
                if let Some(entry) = s.preview.sessions.get_mut(&page) {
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
    let backend = active_backend(s);
    open_docked_preview(s, &page, url, backend, tx);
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
        // The iOS app has no preview.
        !cfg!(target_os = "ios") && needs_backend_proxy(backend)
    }
}

/// Opens such a link in the conversation's preview. Returns whether it was one.
pub(crate) fn open_host_link(s: &mut State, href: &str, tx: &mut Tx) -> bool {
    let (Some(url), Some(session)) = (host_link(s, href), active_session_id(s)) else {
        return false;
    };
    let tab = active_tab_key(s);
    open_session_preview(s, &session, &tab, Some(&url), tx);
    true
}

pub(super) fn open_docked_preview(
    s: &mut State,
    page: &PreviewKey,
    url: Option<&str>,
    backend: Option<Backend>,
    tx: &mut Tx,
) {
    if backend
        .as_ref()
        .is_some_and(|b| b.client.server_identity_mismatch())
    {
        return;
    }
    let target = url.map(previews::normalize_url).transpose().map_err(|key| {
        strings::with_locale(crate::settings::app_locale(s), || {
            strings::t(key).to_owned()
        })
    });
    let source = backend.as_ref().map(ServerSource::from);
    let restored = match s.preview.sessions.get(page) {
        Some(entry) if entry.matches_source(source.as_ref()) => None,
        previous => {
            let key = (source.is_some() || s.workspace.is_none())
                .then(|| super::persistence::history_key(&page.session, source.as_ref()))
                .flatten();
            if previous.is_some() {
                close_page(s, page);
                s.preview.stash_history(page, key.as_deref());
            }
            key.and_then(|key| s.preview.starting_history(page, &key))
        }
    };
    let restricted = backend.as_ref().is_some_and(needs_backend_proxy);
    let mut inserted = false;
    let entry = s.preview.sessions.entry(page.clone()).or_insert_with(|| {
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
    entry.open = true;
    entry.source = source;
    match target {
        Ok(url) => {
            if inserted && url.is_none() {
                s.preview.note_history_changed(page);
            }
            navigate_session(s, page, url.as_deref(), backend);
        }
        Err(error) => {
            entry.error = Some(error);
            if inserted {
                s.preview.note_history_changed(page);
            }
        }
    }
    s.preview.shown.insert(page.clone());
    sync(s);
    tx.instant();
}

/// A missing URL reveals the existing document. History steps have already moved the journal.
pub(super) fn navigate_session(
    s: &mut State,
    page: &PreviewKey,
    url: Option<&str>,
    backend: Option<Backend>,
) {
    let Some(entry) = s.preview.sessions.get_mut(page) else {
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
                s.preview.note_history_changed(page);
            }
            start_proxy_preview_on(s, page, &target, backend);
            return;
        }
        entry.resolved_url.clone_from(&entry.target_url);
    }
    entry.loading = false;
    let resolved = entry.resolved_url.clone();
    if history_changed {
        s.preview.note_history_changed(page);
    }
    cancel_session_proxy_flight(s, page);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    let host = page_host(s, page);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let host = s
        .preview
        .is_target(ViewKind::WebPreview, page)
        .then_some(&mut s.preview.platform);
    if let Some(host) = host
        && let Err(key) = host.navigate(&resolved)
    {
        let error = strings::with_locale(crate::settings::app_locale(s), || {
            strings::t(key).to_owned()
        });
        if let Some(entry) = s.preview.sessions.get_mut(page) {
            entry.error = Some(error);
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn page_host<'a>(
    s: &'a mut State,
    page: &PreviewKey,
) -> Option<&'a mut super::PlatformHost> {
    if detached::is_detached(s, page) {
        s.preview.detached.as_mut().map(|d| &mut d.platform)
    } else {
        native_browser_views::platform_mut(s, page)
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
    if let Some(page) = active_page(s) {
        close_page(s, &page);
        s.preview.viewport_bounds = None;
        sync(s);
        tx.instant();
    }
}

/// Closes the tab's page, keeping its history for a quick reopen.
pub(super) fn close_page(s: &mut State, page: &PreviewKey) {
    s.preview.shown.remove(page);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview.parked.close_and_remove(page);
    cancel_session_proxy_flight(s, page);
    if let Some(entry) = s.preview.sessions.get_mut(page) {
        entry.open = false;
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
    if s.preview.is_target(ViewKind::WebPreview, page) {
        s.preview.viewport_bounds = None;
        s.preview.platform.close();
    }
}

/// Takes the entry's live preview as the key `cleanup_proxy_token` releases.
pub(super) fn take_entry_proxy_token(entry: &mut SessionPreview) -> Option<(String, Backend)> {
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    ))]
    {
        entry.proxy_site = None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    drop(entry.bridge.take());
    let token = entry.proxy_token.take();
    let key = entry.proxy_capability.take().or(token);
    let backend = entry.proxy_backend.take();
    key.zip(backend)
}

fn cancel_session_proxy_flight(s: &mut State, page: &PreviewKey) {
    if let Some(flight) = s.preview.proxy_flights.remove(page) {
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
        .is_some_and(|d| d.page.tab == tab_key)
    {
        detached::take(s);
    }
    let pages: Vec<PreviewKey> = s
        .preview
        .sessions
        .keys()
        .filter(|page| page.tab == tab_key)
        .cloned()
        .collect();
    // The history of each page outlives the tab, as where the next one starts.
    for page in &pages {
        close_page(s, page);
        s.preview.stash_history(page, None);
    }
    sync(s);
}

pub(crate) fn on_session_deleted(s: &mut State, session_id: &str, source: &ServerSource) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview
        .native_browser_hold
        .forget_session(session_id, |held| source.matches(held));
    s.preview.forget_saved_history(session_id, source);
    remove_conversation(s, session_id, source, |s, tab| {
        s.workspace
            .as_ref()
            .map_or_else(|| tab == "direct", |ui| ui.tab_uses_server(tab, source))
    });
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
    remove_conversation(s, session_id, &source, |_, reporting| reporting == tab);
}

/// Removes the conversation's pages of that server. A page without a recorded server is removed
/// when `tab_concerned` accepts its tab.
fn remove_conversation(
    s: &mut State,
    session_id: &str,
    source: &ServerSource,
    tab_concerned: impl Fn(&State, &str) -> bool,
) {
    let pages: Vec<PreviewKey> = s
        .preview
        .sessions
        .iter()
        .filter(|(page, entry)| {
            page.session == session_id
                && entry.source.as_ref().map_or_else(
                    || tab_concerned(s, &page.tab),
                    |origin| origin.same_server(source),
                )
        })
        .map(|(page, _)| page.clone())
        .collect();
    for page in &pages {
        remove_page(s, page);
    }
}

fn remove_page(s: &mut State, page: &PreviewKey) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached(s, page) {
        detached::take(s);
    }
    close_page(s, page);
    if s.preview.sessions.remove(page).is_some() {
        s.preview.note_history_removed(page);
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
        .filter_map(|entry| {
            entry.open = false;
            take_entry_proxy_token(entry)
        })
        .collect();
    for (token, backend) in tokens {
        cleanup_proxy_token(backend, token);
    }
}

pub(super) fn start_proxy_preview(s: &mut State, page: &PreviewKey, url: &str) {
    let backend = active_backend(s);
    start_proxy_preview_on(s, page, url, backend);
}

/// Issues a proxy preview through `backend`, the connection of the page.
pub(super) fn start_proxy_preview_on(
    s: &mut State,
    page: &PreviewKey,
    url: &str,
    backend: Option<Backend>,
) {
    let Some(backend) = backend else {
        if let Some(entry) = s.preview.sessions.get_mut(page) {
            entry.loading = false;
            entry.resolved_url.clear();
            entry.error = Some(strings::t("rune.connect_error").to_owned());
        }
        return;
    };
    cancel_session_proxy_flight(s, page);
    s.preview.proxy_seq += 1;
    let request_id = s.preview.proxy_seq;
    if let Some(entry) = s.preview.sessions.get_mut(page) {
        entry.loading = true;
        #[cfg(target_arch = "wasm32")]
        entry.history.await_frame();
        entry.proxy_request_id = request_id;
        entry.resolved_url.clear();
    }
    let (out, rx) = bounded(1);
    let sid = page.session.clone();
    let target = url.to_owned();
    let wake = s.wake.clone();
    let flight_backend = backend.clone();
    let host_page = s.preview.host_page;
    s.preview.proxy_flights.insert(
        page.clone(),
        ProxyFlight {
            request_id,
            host_page,
            backend: flight_backend,
            rx,
        },
    );
    platform::spawn(async move {
        let result = previews::create(&backend, &sid, &target, host_page).await;
        let _ = out.send(result).await;
        wake();
    });
}

pub(super) fn cleanup_proxy_token(backend: Backend, key: String) {
    platform::spawn(async move {
        let _ = previews::delete(&backend, &key).await;
    });
}
