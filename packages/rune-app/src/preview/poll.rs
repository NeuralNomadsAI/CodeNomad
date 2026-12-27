//! Per-frame preview polling, native wake scheduling, and WebView event reconciliation.
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
use super::bridge;
#[cfg(any(
    target_arch = "wasm32",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
use super::comment;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use super::detached;
use super::{
    PreviewHost, PreviewKey, ViewKind, WebViewEvent,
    host_common::event_init_error_key,
    session::{cleanup_proxy_token, take_entry_proxy_token},
    sidecar::{poll_remote_registration, poll_sidecar_content},
    state, sync,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{
    active_page, is_showing_for_active_session, native_browser_bridge, native_browser_views,
};
#[cfg(any(
    all(
        test,
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ),
    target_os = "macos",
    target_os = "linux"
))]
use super::{has_active_preview, is_occluded};
use crate::{State, strings};
use codenomad_client::previews;
use rune::{Tx, edit::TextEdit};

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;

    // 1a. Drain cancelled/obsolete proxy flights so newly issued server tokens are always deleted.
    s.preview
        .draining_proxy_flights
        .retain(|(backend, rx)| match rx.try_recv() {
            Ok(Ok(created)) => {
                cleanup_proxy_token(backend.clone(), created.release_key().to_owned());
                false
            }
            Ok(Err(_)) | Err(codenomad_client::TryRecvError::Closed) => false,
            Err(codenomad_client::TryRecvError::Empty) => true,
        });
    changed |= poll_remote_registration(s, tx);
    changed |= poll_sidecar_content(s);

    // 1b. Drain active per-page backend proxy preview creations (remote & wasm32).
    let flight_keys: Vec<PreviewKey> = s.preview.proxy_flights.keys().cloned().collect();
    for page in flight_keys {
        let outcome = s
            .preview
            .proxy_flights
            .get(&page)
            .map(|flight| flight.rx.try_recv());
        match outcome {
            Some(Ok(Ok(created))) => {
                let flight = s.preview.proxy_flights.remove(&page).unwrap();
                let resolved = created.resolved_proxy_url(&flight.backend.base);
                #[cfg(any(
                    target_os = "windows",
                    target_os = "macos",
                    target_os = "linux",
                    target_os = "android",
                    target_os = "ios"
                ))]
                let mut site = bridge::Site::new(&resolved, &created.target_url, &created.token);
                #[cfg(not(target_arch = "wasm32"))]
                let resolved = if created.direct {
                    created.target_url.clone()
                } else {
                    resolved
                };
                let mut moved = false;
                let accepted = if let Some(entry) = s.preview.sessions.get_mut(&page)
                    && entry.proxy_request_id == flight.request_id
                    && created.session_id == page.session
                {
                    entry.loading = false;
                    entry.error = None;
                    entry.resolved_url = resolved.clone();
                    if let Some((old_token, old_backend)) = take_entry_proxy_token(entry) {
                        cleanup_proxy_token(old_backend, old_token);
                    }
                    #[cfg(any(
                        target_os = "windows",
                        target_os = "macos",
                        target_os = "linux",
                        target_os = "android",
                        target_os = "ios"
                    ))]
                    {
                        if created.direct
                            && let Some(site) = &mut site
                        {
                            site.set_direct(&created.target_url);
                        }
                        entry.proxy_site = site;
                    }
                    entry.proxy_token = Some(created.token.clone());
                    entry.proxy_capability = created.capability.clone();
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        entry.bridge = created.bridge.clone();
                    }
                    entry.proxy_backend = Some(flight.backend.clone());
                    if flight.host_page && created.target_url != entry.target_url {
                        entry.adopt_host_page(created.target_url.clone());
                        moved = true;
                    }
                    true
                } else {
                    false
                };
                if moved {
                    s.preview.note_history_changed(&page);
                }
                if !accepted {
                    if let Some(entry) = s.preview.sessions.get_mut(&page)
                        && entry.proxy_request_id == flight.request_id
                    {
                        entry.loading = false;
                        entry.error = Some(strings::t("rune.connect_error").to_owned());
                    }
                    cleanup_proxy_token(flight.backend, created.release_key().to_owned());
                } else {
                    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                    {
                        if let Some(detached) = &mut s.preview.detached
                            && detached.platform.active_key()
                                == Some(&(ViewKind::WebPreview, page.clone()))
                        {
                            detached.platform.set_site(s.preview.sessions[&page].site());
                            let _ = detached.platform.navigate(&resolved);
                        } else {
                            native_browser_views::proxy_ready(s, &page, &resolved);
                        }
                    }
                    #[cfg(mobile)]
                    native_browser_views::proxy_ready(s, &page, &resolved);
                    #[cfg(target_arch = "wasm32")]
                    if s.preview.is_target(ViewKind::WebPreview, &page) {
                        let _ = s.preview.platform.navigate(&resolved);
                    }
                }
                changed = true;
            }
            Some(Ok(Err(err))) => {
                let flight = s.preview.proxy_flights.remove(&page).unwrap();
                if let Some(entry) = s.preview.sessions.get_mut(&page)
                    && entry.proxy_request_id == flight.request_id
                {
                    entry.loading = false;
                    entry.resolved_url.clear();
                    entry.error = Some(strings::t(err.i18n_key()).to_owned());
                }
                changed = true;
            }
            Some(Err(codenomad_client::TryRecvError::Closed)) => {
                let flight = s.preview.proxy_flights.remove(&page).unwrap();
                if let Some(entry) = s.preview.sessions.get_mut(&page)
                    && entry.proxy_request_id == flight.request_id
                {
                    entry.loading = false;
                    entry.resolved_url.clear();
                    entry.error = Some(strings::t("rune.connect_error").to_owned());
                }
                changed = true;
            }
            Some(Err(codenomad_client::TryRecvError::Empty)) | None => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        changed |= comment::poll_frame(s, tx);
    }

    // 2. Drain native events routed strictly to the platform's active key.
    let active_platform_key = s.preview.platform.active_key().cloned();
    let events = s.preview.platform.poll_events();
    changed |= !events.is_empty();
    match active_platform_key {
        Some((ViewKind::SideCar, key)) => apply_sidecar_events(s, &key.session, events, tx),
        Some((ViewKind::WebPreview, page)) => apply_session_events(s, &page, events, tx),
        Some((ViewKind::OfflineHtml, _)) | None => {}
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        changed |= detached::poll(s, tx);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= native_browser_views::poll(s, tx);
    }
    #[cfg(any(
        target_os = "android",
        target_os = "ios",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    {
        changed |= super::site_links::poll(s);
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let Some(page) = active_page(s)
        && s.preview.is_target(ViewKind::WebPreview, &page)
        && is_showing_for_active_session(s)
        && !s.preview.site_links.contains_key(&page)
        && let Some(entry) = s.preview.sessions.get(&page)
        && let Some(mut target) = s.preview.platform.poll_comment(&entry.resolved_url, tx)
    {
        let valid = !entry.restricted
            || entry.resolved_url == entry.target_url
            || entry.proxy_token.as_ref().is_some_and(|token| {
                let prefix = format!("/previews/{token}");
                if let Some(path) = target
                    .path
                    .strip_prefix(&prefix)
                    .filter(|path| path.starts_with('/'))
                {
                    target.path = path.to_owned();
                    true
                } else {
                    false
                }
            });
        if valid {
            changed |= comment::select(s, &page, target, tx);
        }
    }

    // 3. Always re-sync bounds and occlusion so modals/menus hide the child view immediately.
    sync(s);
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= native_browser_bridge::poll(s, tx);
        changed |= native_browser_views::reap(s);
    }
    // Keep native views and related GTK windows responsive while visible.
    #[cfg(target_os = "linux")]
    if needs_native_wake(s)
        || s.preview
            .native_browser_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.busy())
    {
        tx.wake_after(std::time::Duration::from_millis(16));
    }
    #[cfg(target_os = "macos")]
    if needs_native_wake(s)
        || s.preview
            .native_browser_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.busy())
    {
        tx.wake_after(std::time::Duration::from_millis(250));
    }
    // `WKWebView` reports same-document navigations only when asked.
    #[cfg(target_os = "ios")]
    if s.preview.is_native_active() && super::has_active_preview(s) && !super::is_occluded(s)
        || s.preview
            .native_browser_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.busy())
    {
        tx.wake_after(std::time::Duration::from_millis(250));
    }
    changed
}

#[cfg(any(
    all(
        test,
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ),
    target_os = "macos",
    target_os = "linux"
))]
pub(super) fn should_wake_native(
    docked_active: bool,
    docked_has_preview: bool,
    docked_occluded: bool,
    docked_visible: bool,
    detached_visible: bool,
) -> bool {
    (docked_active && docked_has_preview && !docked_occluded && docked_visible) || detached_visible
}

#[cfg(any(
    all(
        test,
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ),
    target_os = "macos",
    target_os = "linux"
))]
pub(super) fn needs_native_wake(s: &State) -> bool {
    let preview = &s.preview;
    let parked = &preview.parked;
    if std::iter::once(&preview.platform)
        .chain(preview.detached.iter().map(|d| &d.platform))
        .chain(parked.keys().filter_map(|page| parked.get(page)))
        .any(|host| {
            !host.popups.is_empty() || {
                #[cfg(target_os = "linux")]
                {
                    host.webview()
                        .is_some_and(|view| view.needs_background_pump())
                }
                #[cfg(not(target_os = "linux"))]
                {
                    false
                }
            }
        })
    {
        return true;
    }
    should_wake_native(
        s.preview.is_native_active(),
        has_active_preview(s),
        is_occluded(s),
        s.preview.platform.document().visible,
        detached::is_native_visible(s),
    )
}

pub(super) fn apply_sidecar_events(
    s: &mut State,
    key: &str,
    events: Vec<WebViewEvent>,
    tx: &mut Tx,
) {
    use state::PendingSideCarEvent::{History, Source};

    let Some(sidecar) = &mut s.preview.active_sidecar else {
        return;
    };
    if events.is_empty() || sidecar.platform_key() != key {
        return;
    }
    let previously_could_back = sidecar.native_can_back;
    let previously_could_forward = sidecar.native_can_forward;
    let mut committed_url = None;
    let mut reported_history = false;
    for event in events {
        match event {
            WebViewEvent::Ready
            | WebViewEvent::NavigationBlocked
            | WebViewEvent::OfflineHtmlLost => {}
            WebViewEvent::NavigationStarting(_) => sidecar.pending_event = None,
            WebViewEvent::InitFailed(err) => {
                sidecar.error = Some(strings::t(event_init_error_key(err)).to_owned());
            }
            WebViewEvent::SourceChanged(url) => committed_url = Some(url),
            WebViewEvent::NavigationCompleted {
                can_go_back,
                can_go_forward,
                ..
            }
            | WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                reported_history = true;
                sidecar.native_can_back = can_go_back;
                sidecar.native_can_forward = can_go_forward;
            }
            WebViewEvent::NewWindowRequested(url) => {
                if previews::is_allowed_url(&url) {
                    let _ = tx.open_url(&url);
                }
            }
        }
    }
    if reported_history {
        let changed = previously_could_back != sidecar.native_can_back
            || previously_could_forward != sidecar.native_can_forward;
        match (sidecar.pending_event.take(), committed_url.as_deref()) {
            (Some(History(previous)), url) if url.is_none_or(|url| url == sidecar.current_url) => {
                sidecar.history = previous;
                committed_url = Some(sidecar.current_url.clone());
            }
            // A repeated status (such as NavigationCompleted) cannot start a pair.
            (Some(Source), None) => sidecar.pending_event = Some(Source),
            (None, None) if changed => sidecar.pending_event = Some(Source),
            _ => {}
        }
    } else if let Some(url) = &committed_url {
        if matches!(sidecar.pending_event, Some(Source)) {
            sidecar.pending_event = None;
        } else if url != &sidecar.current_url {
            sidecar.pending_event = Some(History(sidecar.history.clone()));
        }
    }
    if let Some(url) = committed_url {
        if !sidecar.path_edit.focused {
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&url));
        }
        if !sidecar.history.reconcile_native_traversal(
            &url,
            sidecar.native_can_forward,
            previously_could_forward,
        ) {
            sidecar.history.visit(url.clone());
        }
        sidecar.current_url = url;
    }
    // HistoryChanged can arrive on its own for a same-URL push. Reconcile a real
    // Forward step first, then drop any branch the live engine has discarded.
    if previously_could_forward && !sidecar.native_can_forward {
        sidecar.history.discard_forward();
    }
}

/// Applies a session view's native events, from the main window or the floating window.
pub(super) fn apply_session_events(
    s: &mut State,
    page: &PreviewKey,
    events: Vec<WebViewEvent>,
    tx: &mut Tx,
) {
    let previously_could_forward = s
        .preview
        .sessions
        .get(page)
        .is_some_and(|entry| entry.native_history_known && entry.native_can_forward);
    let mut gained_back = false;
    let mut committed_url = None;
    for event in events {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if matches!(event, WebViewEvent::NavigationStarting(_)) {
            comment::navigated(s, page);
        }
        match event {
            WebViewEvent::Ready
            | WebViewEvent::NavigationStarting(_)
            | WebViewEvent::OfflineHtmlLost
            | WebViewEvent::NavigationBlocked => {}
            WebViewEvent::InitFailed(err) => {
                if let Some(entry) = s.preview.sessions.get_mut(page) {
                    entry.error = Some(strings::t(event_init_error_key(err)).to_owned());
                }
            }
            WebViewEvent::SourceChanged(url) => {
                if previews::is_allowed_url(&url) {
                    committed_url = Some(url);
                }
            }
            WebViewEvent::NavigationCompleted {
                can_go_back,
                can_go_forward,
                ..
            }
            | WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                if let Some(entry) = s.preview.sessions.get_mut(page) {
                    gained_back |=
                        entry.native_history_known && !entry.native_can_back && can_go_back;
                    entry.native_can_back = can_go_back;
                    entry.native_can_forward = can_go_forward;
                    entry.native_history_known = true;
                }
            }
            // The view never names a content address here: a proxied page opens its outside
            // links like any other.
            WebViewEvent::NewWindowRequested(url) => {
                #[cfg(not(target_arch = "wasm32"))]
                let shown = active_page(s).as_ref() == Some(page)
                    && is_showing_for_active_session(s)
                    && s.preview.is_target(ViewKind::WebPreview, page)
                    && s.preview.platform.document().visible;
                #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                let shown = if detached::is_detached(s, page) {
                    detached::showing(s, page)
                } else {
                    shown
                };
                #[cfg(target_arch = "wasm32")]
                let shown = true;
                if shown && previews::is_allowed_url(&url) {
                    let _ = tx.open_url(&url);
                }
            }
        }
    }

    let Some(entry) = s.preview.sessions.get_mut(page) else {
        return;
    };
    let prev_idx = entry.history.index();
    let prev_len = entry.history.len();
    let mut url_changed = false;
    if let Some(url) = committed_url {
        if !entry.restricted {
            url_changed = entry.target_url != url;
            entry.resolved_url = url.clone();
            entry.record_native_location(url, previously_could_forward);
        } else {
            #[cfg(any(
                target_os = "android",
                target_os = "ios",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            if !entry.loading
                && let Some(site) = &entry.proxy_site
                && let Some(logical) = site.logical(&url)
            {
                s.preview.site_links.remove(page);
                if !site.serves(&url) {
                    s.preview.site_links.insert(
                        page.clone(),
                        super::site_links::Check::start(entry, &url, s.wake.clone()),
                    );
                }
                url_changed = entry.target_url != logical;
                entry.resolved_url = url;
                entry.record_native_location(logical, previously_could_forward);
            }
        }
    }
    // A fresh view starts with no native steps. Its first push can branch at
    // the restored URL without changing the address or the native Forward flag.
    if (previously_could_forward || gained_back)
        && !entry.native_can_forward
        && entry.history.can_forward()
    {
        entry.history.discard_forward();
        if let Some(restored) = &mut entry.native_restore {
            restored.discard_forward();
        }
    }
    if url_changed || entry.history.index() != prev_idx || entry.history.len() != prev_len {
        s.preview.note_history_changed(page);
    }
}
