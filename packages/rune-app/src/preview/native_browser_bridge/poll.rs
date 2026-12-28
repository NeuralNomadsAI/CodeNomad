//! Bridge polling loop, lease validation, in-flight completion, and navigation confirmation.
use std::time::Instant;

use codenomad_client::previews;
use codenomad_desktop_webview::{PageOp, WebViewError};
use rune::Tx;
use serde_json::{Value, json};

use super::super::{
    PlatformHost, PreviewHost, PreviewKey, native_browser_snapshot, needs_backend_proxy,
};
use super::{
    CAPACITY, InFlightKind, Lease, Message, NavKind, Navigation, Reply, View,
    dispatch::{dispatch, dispatch_step},
    doc_text, is_target, platform, platform_mut, route,
    traversal::{Step, Traversal},
};
use crate::{State, backend::Backend};

pub(in super::super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut bridge) = s.preview.native_browser_bridge.take() else {
        return false;
    };
    #[cfg(not(target_os = "ios"))]
    {
        let preview = &mut s.preview;
        let hosts = std::iter::once(&mut preview.platform);
        #[cfg(not(mobile))]
        let hosts = hosts.chain(preview.detached.iter_mut().map(|d| &mut d.platform));
        for host in hosts.chain(preview.parked.iter_mut().map(|(_, host)| host)) {
            super::frames::sync(host, tx);
            #[cfg(not(mobile))]
            {
                host.poll_popups(&s.wake);
                for child in &host.popups {
                    if child.document().ready {
                        super::frames::sync(child, tx);
                    }
                }
            }
        }
    }
    s.preview.parked.set_eviction_suspended(true);
    for work in bridge.pages.values_mut() {
        // The native guest can move during an outstanding page operation or navigation.
        // Routing still checks the binding, registration and document at completion.
        if let Some(mut flight) = work.flight.take() {
            if let Ok((_, view, _)) = route(s, &flight.request.params, &flight.request.holder)
                && view.same_target_class(&flight.view)
            {
                flight.view = view;
            }
            work.flight = confirm(s, flight);
            if let Some(pending) = &work.flight {
                pending.schedule(tx);
            }
        }
        if let Some(mut lease) = work.lease.take() {
            if let Ok((_, view, _)) = route(s, &lease.params, &lease.holder)
                && view.same_target_class(&lease.view)
            {
                lease.view = view;
            }
            work.lease = poll_lease(s, tx, lease);
        }
    }
    let mut changed = false;
    for _ in 0..CAPACITY {
        let Ok(message) = bridge.inbox.try_recv() else {
            break;
        };
        match message {
            Message::Request(request) => {
                if !request.live() {
                    request.answer(Err("Browser preview request expired".into()));
                    continue;
                }
                if request.params["sessionID"].as_str().is_none() {
                    request.answer(Err("Browser session is missing".into()));
                    continue;
                }
                changed |= dispatch(s, tx, &mut bridge, request);
            }
            Message::Step(step) => {
                dispatch_step(s, tx, &mut bridge, step);
            }
        }
    }
    bridge
        .pages
        .retain(|_, work| work.flight.is_some() || work.lease.is_some());
    s.preview.native_browser_bridge = Some(bridge);
    s.preview.parked.set_eviction_suspended(false);
    changed |= super::super::native_browser_views::reap(s);
    changed
}

pub(super) fn release_lease(s: &State, lease: Lease) {
    if lease.measured_input.is_some() {
        (s.wake)(); // apply any deferred destination geometry on the next sync
    }
    if let Some(inflight) = &lease.inflight {
        // A WebKit press has already reached the view. Navigation on mousedown
        // can retire its lease before the reply. The release needs a live lease.
        let result = if !lease.live() {
            Err(super::EXPIRED.into())
        } else if matches!(inflight.kind, InFlightKind::NativePress)
            && lease_valid(s, &lease, true)
            && platform(s, &lease.view, &lease.page)
                .is_some_and(|host| host.document().witness() != lease.document)
        {
            Ok(Value::Null)
        } else {
            Err("Browser preview target changed".into())
        };
        let _ = inflight.reply.try_send(result);
    }
    if is_target(s, &lease.view, &lease.page)
        && let Some(webview) = platform(s, &lease.view, &lease.page)
            .filter(|host| host.document().registration == lease.registration)
            .and_then(PlatformHost::webview)
    {
        let _ = webview.page_op(PageOp::ReleaseHandles, None, |_| {});
        if lease.file_chooser_intercepted {
            let _ = webview.page_op(
                PageOp::SetFileChooserIntercept { enabled: false },
                None,
                |_| {},
            );
        }
    }
}

pub(super) fn lease_valid(s: &State, lease: &Lease, allow_changed: bool) -> bool {
    let owned = route(s, &lease.params, &lease.holder).is_ok_and(|(backend, view, page)| {
        view == lease.view
            && is_target(s, &view, &page)
            && preview_connection_matches(s, &page, &backend)
    });
    if !lease.live() || !owned {
        return false;
    }
    platform(s, &lease.view, &lease.page)
        .map(PlatformHost::document)
        .is_some_and(|doc| {
            if allow_changed {
                doc.registration == lease.registration
            } else {
                doc.ready
                    && !doc.loading
                    && !doc.off_site
                    && !awaits_content(s, &lease.page)
                    && doc.witness() == lease.document
            }
        })
}

pub(super) fn poll_lease(s: &mut State, tx: &mut Tx, mut lease: Lease) -> Option<Lease> {
    let allow_changed = lease
        .inflight
        .as_ref()
        .is_some_and(|f| matches!(f.kind, InFlightKind::Op { is_cleanup: true }));
    if !lease_valid(s, &lease, allow_changed) {
        release_lease(s, lease);
        return None;
    }
    if let Some(inflight) = lease.inflight.take() {
        match inflight.content.try_recv() {
            Ok(Ok(raw)) => {
                let result = finish_inflight(s, &lease.view, &lease.page, inflight.kind, &raw);
                let _ = inflight.reply.try_send(result);
            }
            Ok(Err(WebViewError::UnsupportedPlatform)) => {
                let _ = inflight.reply.try_send(Err(
                    "This browser action is not supported on this platform".into(),
                ));
            }
            Ok(Err(_)) | Err(codenomad_client::TryRecvError::Closed) => {
                let _ = inflight.reply.try_send(Err(inflight.failure.into()));
            }
            Err(codenomad_client::TryRecvError::Empty) => {
                tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                lease.inflight = Some(inflight);
            }
        }
    } else {
        tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
    }
    Some(lease)
}

pub(super) fn finish_inflight(
    s: &mut State,
    view: &View,
    page: &PreviewKey,
    kind: InFlightKind,
    raw: &str,
) -> Reply {
    match kind {
        InFlightKind::Snapshot(command) => match platform_mut(s, view, page) {
            Some(platform) => {
                native_browser_snapshot::receive(raw, &command, platform.document_mut())
            }
            None => Err("Browser preview target changed".into()),
        },
        InFlightKind::Screenshot => {
            let parsed: Value = serde_json::from_str(raw)
                .map_err(|_| "Browser screenshot is unavailable".to_string())?;
            let data = parsed["data"]
                .as_str()
                .filter(|data| !data.is_empty() && data.len() <= 16 * 1024 * 1024)
                .ok_or_else(|| "Browser screenshot is unavailable or too large".to_string())?;
            let url = platform(s, view, page)
                .map(|p| p.document().url.clone())
                .unwrap_or_default();
            Ok(json!({ "image": { "mime": "image/png", "data": data }, "url": url }))
        }
        InFlightKind::NativePress | InFlightKind::Op { .. } => {
            let parsed: Value = serde_json::from_str(&doc_text(s, view, page, raw))
                .map_err(|_| "Invalid browser page response".to_string())?;
            if cfg!(target_os = "windows") {
                return Ok(parsed);
            }
            // WebKit reader returns `{"document": "<token>", "result": {...}}`.
            let token = parsed["document"]
                .as_str()
                .filter(|t| !t.is_empty() && t.len() <= 128)
                .ok_or_else(|| "Browser preview target changed".to_string())?;
            let Some(platform) = platform_mut(s, view, page) else {
                return Err("Browser preview target changed".into());
            };
            let doc = platform.document_mut();
            match doc.read_token.as_deref() {
                Some(prev) if prev != token => {
                    doc.revision += 1;
                    doc.read_token = Some(token.to_owned());
                    doc.refs = Default::default();
                    // Replacing the document root can retire the token without a navigation.
                    // The press arrived, but its release must not reach the replacement.
                    if matches!(kind, InFlightKind::NativePress) {
                        return Ok(Value::Null);
                    }
                    return Err("Browser page document changed; inspect again".into());
                }
                None => doc.read_token = Some(token.to_owned()),
                _ => {}
            }
            let result = parsed["result"].clone();
            // Android and iOS: the reader dispatched nothing, so no press was delivered.
            if result["refused"] == true {
                return Err("Browser page document changed; inspect again".into());
            }
            if result["error"]["code"] == "unsupported" {
                return Err("This browser action is not supported in WebKit previews".into());
            }
            Ok(result)
        }
    }
}

pub(super) fn allows_workspace(params: &Value, workspace: &str) -> bool {
    params.get("workspaceIDs").is_none_or(|ids| {
        ids.as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == workspace))
    })
}

/// A proxied page is hidden until its content address is issued.
pub(super) fn awaits_content(s: &State, page: &PreviewKey) -> bool {
    s.preview
        .sessions
        .get(page)
        .is_some_and(|entry| entry.loading)
}

pub(super) fn preview_connection_matches(s: &State, page: &PreviewKey, backend: &Backend) -> bool {
    let Some(entry) = s.preview.sessions.get(page) else {
        return false;
    };
    if needs_backend_proxy(backend) {
        entry.site().is_some()
            && entry.proxy_backend.as_ref().is_some_and(|proxy| {
                proxy.base == backend.base && proxy.client.same_connection(&backend.client)
            })
    } else {
        !entry.restricted
    }
}

pub(super) fn confirm(s: &State, mut flight: Navigation) -> Option<Navigation> {
    let current = route(s, &flight.request.params, &flight.request.holder).ok();
    if !flight.request.live()
        || !current
            .as_ref()
            .is_some_and(|(_, view, _)| *view == flight.view)
    {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
        return None;
    }
    if s.preview.site_links.contains_key(&flight.page) {
        return Some(flight);
    }
    let awaiting = awaits_content(s, &flight.page);
    if awaiting && flight.traversal.is_none() {
        return Some(flight);
    }
    let Some(platform) = platform(s, &flight.view, &flight.page) else {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
        return None;
    };
    let doc = platform.document();
    if doc.checking_link() {
        return Some(flight);
    }
    if flight.registration.is_empty()
        && matches!(flight.kind, NavKind::Open | NavKind::Navigate)
        && is_target(s, &flight.view, &flight.page)
    {
        flight.registration.clone_from(&doc.registration);
    }
    let connected = current.as_ref().is_some_and(|(backend, _, page)| {
        doc.site.is_some() == needs_backend_proxy(backend)
            && preview_connection_matches(s, page, backend)
    });
    if doc.registration != flight.registration
        || !is_target(s, &flight.view, &flight.page)
        || (flight.traversal.is_some() && (awaiting || !connected || doc.registration.is_empty()))
        || (flight.traversal.as_ref().is_some_and(Traversal::preparing)
            && (!doc.ready
                || doc.off_site
                || doc.loading
                || doc.revision != flight.initial_revision))
    {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
    } else if platform.unavailable_key().is_some() {
        flight
            .request
            .answer(Err("Browser preview is unavailable".into()));
    } else if doc.navigation > flight.first_navigation {
        flight
            .request
            .answer(Err("Browser preview navigation changed".into()));
    } else if !doc.loading && doc.ready {
        // An open without address succeeds like the preview button, and says what did not load.
        let reveal = flight.kind == NavKind::Open && flight.expected_url.is_none();
        let failed = reveal && !doc.success;
        if doc.navigation == flight.first_navigation && (!doc.success && !reveal || doc.off_site) {
            flight
                .request
                .answer(Err("Browser preview navigation did not complete".into()));
            return None;
        }
        match flight.step(platform, &s.wake) {
            Step::Wait => return Some(flight),
            Step::Issue if flight.issue(platform) => return Some(flight),
            Step::Failed => {
                flight
                    .request
                    .answer(Err("Browser preview navigation did not complete".into()));
                return None;
            }
            Step::Issue | Step::Invalid => {
                flight
                    .request
                    .answer(Err("Browser preview target changed".into()));
                return None;
            }
            Step::Arrived => {}
        }
        let ok = flight.request.live()
            && !doc.off_site
            && connected
            && (failed || previews::is_allowed_url(&doc.url));
        let result = if ok {
            let mut result =
                json!({"url": doc.url, "registration": doc.registration, "target": doc.witness()});
            if failed && let Some(entry) = s.preview.sessions.get(&flight.page) {
                let url: String = entry.target_url.chars().take(2_000).collect();
                result["loadError"] = json!(format!("{url} did not load"));
            }
            Ok(result)
        } else {
            Err("Browser preview navigation did not complete".into())
        };
        flight.request.answer(result);
    } else {
        if doc.loading
            && let Some(check) = &mut flight.traversal
        {
            check.wait_for_load(flight.request.expires);
        }
        return Some(flight);
    }
    None
}
