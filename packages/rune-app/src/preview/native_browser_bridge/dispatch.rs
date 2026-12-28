//! Native preview page-step and navigation/request dispatch handlers.
use std::time::Instant;

use codenomad_client::{bounded, previews};
#[cfg(not(mobile))]
use codenomad_desktop_webview::EmbeddedWebView;
use codenomad_desktop_webview::{PageOp, WebViewError};
use rune::Tx;
use serde_json::json;

#[cfg(not(mobile))]
use super::super::PreviewKey;
use super::super::{
    PlatformHost, PreviewHost, native_browser_page::PageBegin, needs_backend_proxy,
};
use super::{
    Bridge, Document, InFlight, InFlightKind, Lease, NavKind, Navigation, PageStep, Request, View,
    Work, doc_text, is_target, platform, platform_mut,
    poll::{awaits_content, confirm, lease_valid, preview_connection_matches, release_lease},
    route,
    traversal::Traversal,
};
use crate::State;

pub(super) fn dispatch_step(s: &mut State, tx: &mut Tx, bridge: &mut Bridge, step: PageStep) {
    let mut stale = Work::default();
    let work = match &step {
        // A refused request keeps the stale slot and is answered below.
        PageStep::Begin { params, holder, .. } => route(s, params, holder)
            .ok()
            .map(|(_, _, page)| bridge.pages.entry(page).or_default()),
        PageStep::Check { lease, .. }
        | PageStep::ResolveRef { lease, .. }
        | PageStep::Op { lease, .. }
        | PageStep::Snapshot { lease, .. }
        | PageStep::Diagnostics { lease, .. }
        | PageStep::End { lease } => bridge
            .pages
            .values_mut()
            .find(|work| work.lease.as_ref().is_some_and(|l| l.id == *lease)),
    }
    .unwrap_or(&mut stale);
    match step {
        PageStep::Begin {
            params,
            holder,
            expires,
            cancelled,
            reply,
        } => {
            if Instant::now() >= expires || cancelled() {
                let _ = reply.try_send(Err("Browser preview request expired".into()));
                return;
            }
            let (backend, view, page) = match route(s, &params, &holder) {
                Ok(target) => target,
                Err(message) => {
                    let _ = reply.try_send(Err(message.into()));
                    return;
                }
            };
            let Some(doc) = platform(s, &view, &page).map(PlatformHost::document) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if work.flight.is_some()
                || work.lease.is_some()
                || !is_target(s, &view, &page)
                || !doc.ready
                || doc.loading
                || doc.off_site
                || doc.site.is_some() != needs_backend_proxy(&backend)
                || awaits_content(s, &page)
                || !preview_connection_matches(s, &page, &backend)
                || params["target"] != doc.witness()
            {
                let _ = reply.try_send(Err("Browser preview target changed or is busy".into()));
                return;
            }
            bridge.next_lease += 1;
            let id = bridge.next_lease;
            let info = PageBegin {
                url: doc.url.clone(),
                is_cdp: cfg!(target_os = "windows"),
            };
            let document = doc.witness();
            let registration = doc.registration.clone();
            if reply.try_send(Ok((id, info))).is_err() {
                return;
            }
            s.preview
                .native_browser_hold
                .note_activity(&backend, &page, tx);
            work.lease = Some(Lease {
                id,
                params,
                holder,
                view,
                page,
                registration,
                document,
                expires,
                cancelled,
                file_chooser_intercepted: false,
                measured_input: None,
                inflight: None,
            });
            tx.wake_after(expires.saturating_duration_since(Instant::now()));
        }
        PageStep::Check { lease: id, reply } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let url = platform(s, &lease.view, &lease.page)
                .map(|p| p.document().url.clone())
                .unwrap_or_default();
            let _ = reply.try_send(Ok(url));
        }
        PageStep::ResolveRef {
            lease: id,
            reference,
            reply,
        } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let resolved = platform(s, &lease.view, &lease.page)
                .and_then(|p| p.document().refs.resolve(&reference))
                .ok_or_else(|| "Unknown or stale ref in this preview".to_string());
            let _ = reply.try_send(resolved);
        }
        PageStep::Diagnostics {
            lease: id,
            after,
            reply,
        } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let result = match platform(s, &lease.view, &lease.page).and_then(PlatformHost::webview)
            {
                Some(webview) => match webview.read_diagnostics(after) {
                    Ok(raw) => serde_json::from_str(&doc_text(s, &lease.view, &lease.page, &raw))
                        .map_err(|_| "Browser diagnostics are unavailable".to_string()),
                    Err(WebViewError::UnsupportedPlatform) => {
                        Err("Browser diagnostics are unavailable in WebKit previews".into())
                    }
                    Err(_) => Err("Browser diagnostics are unavailable".into()),
                },
                None => Err("Browser preview target changed".into()),
            };
            let _ = reply.try_send(result);
        }
        PageStep::Snapshot {
            lease: id,
            command,
            reply,
        } => {
            let Some(lease) = work.lease.as_mut().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if lease.inflight.is_some() || !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let (sender, content) = bounded(1);
            let wake = s.wake.clone();
            let started = platform(s, &lease.view, &lease.page).map(|p| {
                p.snapshot(move |result| {
                    let _ = sender.try_send(result);
                    wake();
                })
            });
            match started {
                Some(Ok(())) => {
                    tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                    lease.inflight = Some(InFlight {
                        kind: InFlightKind::Snapshot(command),
                        content,
                        reply,
                        failure: "Browser preview snapshot is unavailable",
                    });
                }
                _ => {
                    let _ = reply.try_send(Err("Browser preview snapshot is unavailable".into()));
                }
            }
        }
        PageStep::Op {
            lease: id,
            op,
            upload,
            reply,
        } => {
            let is_cleanup = matches!(
                op,
                PageOp::ReleaseHandles | PageOp::SetFileChooserIntercept { enabled: false }
            );
            let Some(lease) = work.lease.as_mut().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if lease.inflight.is_some() || !lease_valid(s, lease, is_cleanup) {
                if !is_cleanup && let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let Some(host) = platform(s, &lease.view, &lease.page) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            let doc = host.document();
            if let Some(message) = doc.page_op_refusal(&op) {
                let _ = reply.try_send(Err(message.into()));
                return;
            }
            if matches!(op, PageOp::SetFileChooserIntercept { enabled: true }) {
                lease.file_chooser_intercepted = true;
            } else if matches!(op, PageOp::SetFileChooserIntercept { enabled: false }) {
                lease.file_chooser_intercepted = false;
            }
            let is_screenshot = matches!(op, PageOp::Screenshot);
            let native_press = cfg!(any(target_os = "linux", target_os = "macos"))
                && matches!(&op, PageOp::Pointer(event) if event.kind == "mousePressed");
            let expected_doc = doc.read_token.as_deref();
            let failure = if !doc.visible
                && matches!(
                    op,
                    PageOp::Pointer(_)
                        | PageOp::Wheel(_)
                        | PageOp::Keyboard(_)
                        | PageOp::InsertText { .. }
                        | PageOp::Screenshot
                ) {
                "The hidden preview could not send input or capture the page. Show the session's Web preview and inspect the page before retrying."
            } else {
                "Browser preview operation failed"
            };
            if upload.is_some() && doc.uploads.len() >= 16 {
                let _ = reply.try_send(Err("This preview has reached its temporary upload limit. Close and reopen the preview to upload more files.".into()));
                return;
            }
            let (sender, content) = bounded(1);
            let wake = s.wake.clone();
            let started = host.webview().map(|webview| {
                super::frames::prepare(host, lease, &op)?;
                webview.page_op(op, expected_doc, move |result| {
                    let _ = sender.try_send(result);
                    wake();
                })
            });
            match started {
                Some(Ok(())) => {
                    // Only a dispatched batch can back the input's files; a refused one is dropped here.
                    if let Some(directory) = upload
                        && let Some(host) = platform_mut(s, &lease.view, &lease.page)
                    {
                        host.document_mut().uploads.push(directory);
                    }
                    tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                    lease.inflight = Some(InFlight {
                        kind: if is_screenshot {
                            InFlightKind::Screenshot
                        } else if native_press {
                            InFlightKind::NativePress
                        } else {
                            InFlightKind::Op { is_cleanup }
                        },
                        content,
                        reply,
                        failure: if native_press {
                            "The press was sent, but its result could not be confirmed. Inspect the page before retrying."
                        } else {
                            failure
                        },
                    });
                }
                Some(Err(WebViewError::UnsupportedPlatform)) => {
                    let _ = reply.try_send(Err(
                        "This browser action is not supported on this platform".into(),
                    ));
                }
                _ => {
                    let _ = reply.try_send(Err(failure.into()));
                }
            }
        }
        PageStep::End { .. } => {
            if let Some(lease) = work.lease.take() {
                release_lease(s, lease);
            }
        }
    }
}

fn history_directions(host: &PlatformHost) -> (bool, bool) {
    // Read Android's unfiltered list only when the agent asks about this view.
    #[cfg(target_os = "android")]
    if let Some(steps) = host.webview().and_then(|view| view.history_neighbours()) {
        return steps;
    }
    let history = &host.document().history;
    (history.back, history.forward)
}

fn describe(host: &PlatformHost) -> serde_json::Value {
    let doc = host.document();
    let (back, forward) = history_directions(host);
    let title = host.webview().and_then(|v| v.title()).unwrap_or_default();
    let title: String = doc.text(&title).chars().take(2_048).collect();
    let url: String = doc.url.chars().take(16_384).collect();
    json!({"available":true, "target":doc.witness(), "registration":doc.registration,
        "loading":doc.loading, "url":url, "title":title, "canGoBack":back, "canGoForward":forward,
        "fileUpload":cfg!(target_os = "windows"), "remote":doc.site.is_some(), "proxied":doc.is_proxied()})
}

/// A child window the agent may list.
#[cfg(not(mobile))]
pub(super) fn listed(doc: &Document) -> bool {
    doc.ready
        && !doc.user_only
        && !doc.off_site
        && !doc.is_proxied()
        && !doc.registration.is_empty()
        && (doc.url.is_empty()
            || doc.url.eq_ignore_ascii_case("about:blank")
            || previews::is_allowed_url(&doc.url))
}

pub(super) fn dispatch(s: &mut State, tx: &mut Tx, bridge: &mut Bridge, request: Request) -> bool {
    let (backend, view, page) = match route(s, &request.params, &request.holder) {
        Ok(target) => target,
        Err(message) => {
            request.answer(Err(message.into()));
            return false;
        }
    };
    let work = bridge.pages.entry(page.clone()).or_default();
    let empty = Document::default();
    let host = platform(s, &view, &page);
    let doc = host.map_or(&empty, PlatformHost::document);
    let current = is_target(s, &view, &page)
        && !awaits_content(s, &page)
        && doc.site.is_some() == needs_backend_proxy(&backend)
        && preview_connection_matches(s, &page, &backend);
    if request.method == "browser.probe" {
        let has_preview = super::super::native_browser_views::retains_target(s, &page);
        #[cfg(not(mobile))]
        let focused = view == View::Floating || s.notifications.main_window_focused();
        #[cfg(mobile)]
        let focused = s.notifications.main_window_focused();
        let active = doc.visible && focused;
        let available = current && doc.ready && !doc.off_site && !doc.registration.is_empty();
        let result = if let Some(host) = host.filter(|_| available) {
            let mut value = describe(host);
            value["owns"] = json!(true);
            value["hasPreview"] = json!(true);
            value["activePreview"] = json!(active);
            // Without it, the server reports `popupCapable: false`: a phone has no child window.
            #[cfg(not(mobile))]
            if !doc.is_proxied()
                && !matches!(view, View::Popup { .. })
                && host.webview().is_some_and(EmbeddedWebView::supports_popups)
            {
                value["popupCapable"] = json!(true);
                value["popups"] = host
                    .popups
                    .iter()
                    .filter(|p| listed(p.document()))
                    .map(describe)
                    .collect::<Vec<_>>()
                    .into();
            }
            value
        } else {
            json!({"owns":true,"hasPreview":has_preview,"activePreview":active,"available":false})
        };
        request.answer(Ok(result));
        return false;
    }
    let command = &request.params["command"];
    #[cfg(not(mobile))]
    if matches!(
        command["action"].as_str(),
        Some("popup" | "focus-popup" | "close-popup")
    ) {
        let closing = command["action"] == "close-popup";
        let busy = if closing {
            work.flight.as_ref().is_some_and(|f| f.view != view)
                || work.lease.as_ref().is_some_and(|l| l.view != view)
        } else {
            work.flight.is_some() || work.lease.is_some()
        };
        if !current
            || doc.is_proxied()
            || !doc.ready
            || doc.off_site
            || request.params["target"] != doc.witness()
            || busy
        {
            request.answer(Err("Browser preview target changed or is busy".into()));
            return false;
        }
        return popup_action(s, tx, work, request, &backend, view, page);
    }
    let nav_kind = match command["action"].as_str() {
        Some("open") => NavKind::Open,
        Some("navigate") => NavKind::Navigate,
        Some("back") => NavKind::Back,
        Some("forward") => NavKind::Forward,
        Some("reload") => NavKind::Reload,
        _ => {
            request.answer(Err(
                "This browser action is not implemented by the Rune preview host".into(),
            ));
            return false;
        }
    };
    let opening = nav_kind == NavKind::Open;
    // No address: the preview button's opening, which leaves an existing document alone.
    let reveal = opening && command["url"].is_null();
    if work.flight.is_some()
        || work.lease.is_some()
        || awaits_content(s, &page)
        || (current && doc.loading && !reveal)
        || (!opening
            && (!current
                || !doc.ready
                || doc.off_site
                || request.params["target"] != doc.witness()))
    {
        request.answer(Err("Browser preview target changed or is busy".into()));
        return false;
    }
    // Ready precedes the initial load. A completed error page can have no start event.
    let first_load = doc.navigation == 0 && doc.history.changes == 0;
    let old = (doc.registration.clone(), doc.navigation, doc.revision);
    if matches!(nav_kind, NavKind::Back | NavKind::Forward | NavKind::Reload) {
        let (back, forward) = host.map(history_directions).unwrap_or_default();
        if nav_kind == NavKind::Back && !back {
            request.answer(Err("No previous page in browser history".into()));
            return false;
        }
        if nav_kind == NavKind::Forward && !forward {
            request.answer(Err("No next page in browser history".into()));
            return false;
        }
        s.preview
            .native_browser_hold
            .note_activity(&backend, &page, tx);
        let Some(host) = platform_mut(s, &view, &page) else {
            request.answer(Err("Browser preview target changed".into()));
            return false;
        };
        if nav_kind == NavKind::Reload {
            host.reload();
        }
        let flight = Navigation {
            traversal: (nav_kind != NavKind::Reload).then(Traversal::new),
            request,
            kind: nav_kind,
            view,
            registration: old.0,
            first_navigation: old.1 + 1,
            initial_revision: old.2,
            expected_url: None,
            page,
        };
        work.flight = confirm(s, flight);
        if let Some(pending) = &work.flight {
            pending.schedule(tx);
        }
        return true;
    }

    let url = command["url"]
        .as_str()
        .filter(|url| previews::is_allowed_url(url))
        .and_then(|url| previews::normalize_url(url).ok());
    if url.is_none() && !reveal {
        request.answer(Err("Browser preview requires an HTTP(S) URL".into()));
        return false;
    }
    if opening
        && !reveal
        && let Some(webview) = platform(s, &view, &page).and_then(PlatformHost::webview)
    {
        // Drop old-page diagnostics on explicit open dispatch, including fragment-only opens (#1742).
        webview.restart_diagnostics();
    }
    if current && !doc.off_site && url.as_deref() == Some(doc.url.as_str()) {
        if doc.success {
            s.preview
                .native_browser_hold
                .note_activity(&backend, &page, tx);
            let Some(host) = platform_mut(s, &view, &page) else {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            };
            let doc = host.document_mut();
            doc.revision += 1;
            doc.read_token = None;
            doc.refs = Default::default();
            let bounded_url: String = doc.url.chars().take(16_384).collect();
            request.answer(Ok(
                json!({"url": bounded_url, "registration": doc.registration, "target": doc.witness()}),
            ));
        } else {
            request.answer(Err("Browser preview navigation did not complete".into()));
        }
        return false;
    }
    match &view {
        View::Main => {
            // As the button, show on another computer the page open on the server's.
            s.preview.host_page = reveal;
            super::super::open_docked_preview(s, &page, url.as_deref(), Some(backend.clone()), tx);
            s.preview.host_page = false;
            super::super::native_browser_views::prepare(s, &page);
        }
        #[cfg(not(mobile))]
        View::Floating => match &url {
            Some(url) => super::super::detached::navigate(s, url, tx),
            None => tx.instant(),
        },
        #[cfg(not(mobile))]
        View::Popup { .. } => {
            if !url
                .as_deref()
                .zip(platform_mut(s, &view, &page))
                .is_some_and(|(url, p)| p.navigate(url).is_ok())
            {
                request.answer(Err("Browser popup navigation failed".into()));
                return false;
            }
        }
    }
    // The view of a proxied page is created once its content address is issued: `confirm`
    // adopts its registration then.
    let registration = platform(s, &view, &page)
        .filter(|_| is_target(s, &view, &page))
        .map(|platform| platform.document().registration.clone())
        .unwrap_or_default();
    if registration.is_empty() && !awaits_content(s, &page) {
        request.answer(Err("Browser preview is unavailable".into()));
        return true;
    }
    s.preview
        .native_browser_hold
        .note_activity(&backend, &page, tx);
    let first_navigation = if registration.is_empty() || registration != old.0 || first_load {
        1
    } else if reveal && !awaits_content(s, &page) {
        old.1
    } else {
        old.1 + 1
    };
    // Revealing the existing document sends no navigation event to wake `confirm`.
    tx.wake_after(if reveal && current {
        std::time::Duration::ZERO
    } else {
        request.expires.saturating_duration_since(Instant::now())
    });
    work.flight = Some(Navigation {
        traversal: None,
        request,
        kind: nav_kind,
        view,
        registration,
        first_navigation,
        initial_revision: old.2,
        expected_url: url,
        page,
    });
    true
}

#[cfg(not(mobile))]
fn popup_action(
    s: &mut State,
    tx: &mut Tx,
    work: &mut Work,
    mut request: Request,
    backend: &crate::backend::Backend,
    view: View,
    page: PreviewKey,
) -> bool {
    let command = &request.params["command"];
    s.preview
        .native_browser_hold
        .note_activity(backend, &page, tx);
    if let View::Popup {
        floating,
        registration,
    } = view
    {
        let owner = if floating { View::Floating } else { View::Main };
        if command["action"] == "close-popup" {
            if let Some(flight) = work.flight.take() {
                flight
                    .request
                    .answer(Err("Browser preview target changed".into()));
            }
            if let Some(lease) = work.lease.take() {
                release_lease(s, lease);
            }
            let Some(root) = platform_mut(s, &owner, &page) else {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            };
            if !root.close_popup(&registration) {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            }
        } else if command["action"] == "focus-popup" {
            let Some(root) = platform_mut(s, &owner, &page) else {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            };
            let Some(child) = root.popup_mut(&registration) else {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            };
            if !child.webview().is_some_and(EmbeddedWebView::focus_popup) {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            }
            child.document_mut().visible = true;
        } else {
            request.answer(Err("Expected the session preview".into()));
            return false;
        }
        request.answer(Ok(json!({})));
        return true;
    }
    let floating = view == View::Floating;
    let wake = s.wake.clone();
    let Some(root) = platform_mut(s, &view, &page) else {
        request.answer(Err("Browser preview target changed".into()));
        return false;
    };
    if command["action"] != "popup" || root.popups.len() >= PlatformHost::MAX_POPUPS {
        request.answer(Err(
            "A child browser window is unavailable. Close an existing child window first.".into(),
        ));
        return false;
    }
    let Some(url) = command["url"]
        .as_str()
        .filter(|url| previews::is_allowed_url(url))
        .and_then(|url| previews::normalize_url(url).ok())
    else {
        request.answer(Err("Browser child window requires an HTTP(S) URL".into()));
        return false;
    };
    let focus = command["focus"].as_bool().unwrap_or(true);
    let document = root.document().child();
    let Some(registration) = root
        .webview()
        .and_then(|v| v.open_popup(&url, focus).ok())
        .and_then(|v| root.push_popup(v, document))
    else {
        request.answer(Err("Cannot open a child browser window".into()));
        return false;
    };
    let Some(child) = root.popup_mut(&registration) else {
        request.answer(Err("Cannot open a child browser window".into()));
        return false;
    };
    child.poll_child(&wake);
    let witness = child.document().witness();
    request.params["target"] = json!(witness);
    let flight = Navigation {
        request,
        kind: NavKind::Navigate,
        view: View::Popup {
            floating,
            registration: registration.clone(),
        },
        page,
        registration,
        first_navigation: 1,
        initial_revision: 0,
        traversal: None,
        expected_url: Some(url),
    };
    work.flight = confirm(s, flight);
    if let Some(pending) = &work.flight {
        pending.schedule(tx);
    }
    true
}
