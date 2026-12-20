//! Bridge polling loop, lease validation, in-flight completion, and navigation confirmation.
use std::time::Instant;

use codenomad_client::previews;
use codenomad_desktop_webview::{PageOp, WebViewError};
use rune::Tx;
use serde_json::{Value, json};

use super::super::{PlatformHost, PreviewHost, native_browser_snapshot};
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
    s.preview.platform.poll_popups();
    if let Some(detached) = &mut s.preview.detached {
        detached.platform.poll_popups();
    }
    for (_, host) in s.preview.parked.iter_mut() {
        host.poll_popups();
    }
    s.preview.parked.set_eviction_suspended(true);
    for work in bridge.sessions.values_mut() {
        // The native guest can move during an outstanding page operation or navigation.
        // Routing still checks the binding, registration and document at completion.
        if let Some(mut flight) = work.flight.take() {
            if let Ok((_, view, _)) =
                route(s, &flight.request.params, flight.request.binding.as_ref())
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
            if let Ok((_, view, _)) = route(s, &lease.params, Some(&lease.binding))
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
                let Some(session) = request.params["sessionID"].as_str() else {
                    request.answer(Err("Browser session is missing".into()));
                    continue;
                };
                let work = bridge.sessions.entry(session.to_owned()).or_default();
                changed |= dispatch(s, tx, work, request);
            }
            Message::Step(step) => {
                dispatch_step(s, tx, &mut bridge, step);
            }
        }
    }
    bridge
        .sessions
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
    if let Some(inflight) = lease.inflight {
        let _ = inflight
            .reply
            .try_send(Err("Browser preview target changed".into()));
    }
    if is_target(s, &lease.view, &lease.session)
        && let Some(webview) = platform(s, &lease.view, &lease.session)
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
    let owned = route(s, &lease.params, Some(&lease.binding)).is_ok_and(|(backend, view, _)| {
        view == lease.view
            && is_target(s, &view, &backend.session)
            && preview_connection_matches(s, &backend)
    });
    if !lease.live() || !owned {
        return false;
    }
    platform(s, &lease.view, &lease.session)
        .map(PlatformHost::document)
        .is_some_and(|doc| {
            if allow_changed {
                doc.registration == lease.registration
            } else {
                doc.ready
                    && !doc.loading
                    && !doc.off_site
                    && !awaits_content(s, &lease.session)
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
                let result = finish_inflight(s, &lease.view, &lease.session, inflight.kind, &raw);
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
    session: &str,
    kind: InFlightKind,
    raw: &str,
) -> Reply {
    match kind {
        InFlightKind::Snapshot(command) => match platform_mut(s, view, session) {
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
            let url = platform(s, view, session)
                .map(|p| p.document().url.clone())
                .unwrap_or_default();
            Ok(json!({ "image": { "mime": "image/png", "data": data }, "url": url }))
        }
        InFlightKind::Op { .. } => {
            let parsed: Value = serde_json::from_str(&doc_text(s, view, session, raw))
                .map_err(|_| "Invalid browser page response".to_string())?;
            if cfg!(target_os = "windows") {
                return Ok(parsed);
            }
            // WebKit reader returns `{"document": "<token>", "result": {...}}`.
            let token = parsed["document"]
                .as_str()
                .filter(|t| !t.is_empty() && t.len() <= 128)
                .ok_or_else(|| "Browser preview target changed".to_string())?;
            let Some(platform) = platform_mut(s, view, session) else {
                return Err("Browser preview target changed".into());
            };
            let doc = platform.document_mut();
            match doc.read_token.as_deref() {
                Some(prev) if prev != token => {
                    doc.revision += 1;
                    doc.read_token = Some(token.to_owned());
                    doc.refs = Default::default();
                    return Err("Browser page document changed; inspect again".into());
                }
                None => doc.read_token = Some(token.to_owned()),
                _ => {}
            }
            let result = parsed["result"].clone();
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
pub(super) fn awaits_content(s: &State, session: &str) -> bool {
    s.preview
        .sessions
        .get(session)
        .is_some_and(|entry| entry.loading)
}

pub(super) fn preview_connection_matches(s: &State, backend: &Backend) -> bool {
    let Some(entry) = s.preview.sessions.get(&backend.session) else {
        return false;
    };
    if backend.client.relayed() {
        entry.site().is_some()
            && entry.proxy_backend.as_ref().is_some_and(|proxy| {
                proxy.base == backend.base && proxy.client.same_connection(&backend.client)
            })
    } else {
        !entry.restricted
    }
}

pub(super) fn confirm(s: &State, mut flight: Navigation) -> Option<Navigation> {
    let current = route(s, &flight.request.params, flight.request.binding.as_ref()).ok();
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
    let awaiting = awaits_content(s, &flight.session);
    if awaiting && flight.traversal.is_none() {
        return Some(flight);
    }
    let Some(platform) = platform(s, &flight.view, &flight.session) else {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
        return None;
    };
    let doc = platform.document();
    if flight.registration.is_empty()
        && matches!(flight.kind, NavKind::Open | NavKind::Navigate)
        && is_target(s, &flight.view, &flight.session)
    {
        flight.registration.clone_from(&doc.registration);
    }
    let connected = current.as_ref().is_some_and(|(backend, _, _)| {
        doc.site.is_some() == backend.client.relayed() && preview_connection_matches(s, backend)
    });
    if doc.registration != flight.registration
        || !is_target(s, &flight.view, &flight.session)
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
        if doc.navigation == flight.first_navigation && (!doc.success || doc.off_site) {
            flight
                .request
                .answer(Err("Browser preview navigation did not complete".into()));
            return None;
        }
        match flight.step(platform, &s.wake) {
            Step::Wait => return Some(flight),
            Step::Issue if flight.issue(platform) => return Some(flight),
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
            && previews::is_allowed_url(&doc.url);
        let result = if ok {
            Ok(json!({"url": doc.url, "registration": doc.registration, "target": doc.witness()}))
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
