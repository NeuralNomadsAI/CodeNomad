//! Remote HTTPS admission middleware (`admit` / `admit_inner`).
use super::{
    BrowserDevice, DeviceAdmission, MemoryOptInRequired, ServerAdmin,
    admin::is_host_only_path,
    in_catalog, is_server_admin_route,
    policy::{
        browser_metadata, cors, direct_sidecars_allowed, host_matches_origin, is_no_store_account_path,
        memory_relay_route, preview_control, reply, route_path, server_memory_allowed, server_metadata, status,
        strip_authority_headers,
    },
};
use crate::{Shared, auth::Principal, auth::devices, auth::tls};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde_json::json;

pub async fn admit(
    state: State<(Shared, Option<crate::host::ui::RemoteBundle>)>,
    req: Request,
    next: Next,
) -> Response {
    let no_store_account = is_no_store_account_path(req.uri().path());
    let no_store_always = crate::auth_types::is_integrations_path(req.uri().path())
        || crate::auth_types::is_direct_path(req.uri().path())
        || crate::auth_types::is_push_path(req.uri().path())
        || crate::auth_types::is_telegram_path(req.uri().path())
        || crate::auth_types::is_slack_path(req.uri().path());
    let no_store_approval = devices::approval::route_path(req.uri().path());
    let mut response = admit_inner(state, req, next).await;
    if no_store_always || no_store_approval || (no_store_account && !response.status().is_success()) {
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

async fn admit_inner(
    State((app, bundle)): State<(Shared, Option<crate::host::ui::RemoteBundle>)>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(mut channel) = tls::https_only(&req).cloned() else { return reply(Status::FORBIDDEN, "TLS required") };
    let Some(path) = route_path(req.uri()) else { return reply(Status::BAD_REQUEST, "Invalid request path") };
    let h = req.headers();
    if !crate::previews::backend::matches_expected_server(&app, h) {
        return reply(Status::NOT_FOUND, "Not found");
    }
    let challenge = (path == "/api/auth/status" && *req.method() == Method::GET)
        .then(|| crate::previews::backend::challenge_answer(&app, h))
        .flatten();
    let only = |name: axum::http::HeaderName| h.get_all(name).iter().count() <= 1;
    let matched = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|_| only(header::HOST))
        .and_then(|host| channel.origins.iter().find(|o| host_matches_origin(o, host)))
        .cloned();
    let Some(matched_origin) = matched else {
        return reply(Status::MISDIRECTED_REQUEST, "Misdirected request");
    };
    channel.origin = matched_origin;
    let proxy = req
        .extensions()
        .get::<tls::ProxyAliases>()
        .filter(|aliases| aliases.origins.contains(&channel.origin))
        .cloned();
    let backend_ui_route =
        preview_control(&path, req.method()) || crate::previews::backend::remote_route(&path, req.method());
    // Of the admitted backend UI routes, only /api/backends/ and saved-server connect validate this header.
    let relay_proof_route = backend_ui_route && (path.starts_with("/api/backends/") || path.ends_with("/connect"));
    if proxy.is_some() {
        let headers = req.headers_mut();
        strip_authority_headers(headers, relay_proof_route);
        let forwarded: Vec<_> =
            headers.keys().filter(|name| name.as_str().starts_with("x-forwarded-")).cloned().collect();
        for name in forwarded {
            headers.remove(name);
        }
    }
    req.extensions_mut().insert(channel.clone());
    let h = req.headers();
    let only = |name: axum::http::HeaderName| h.get_all(name).iter().count() <= 1;
    if path.starts_with("/previews/") {
        return crate::previews::admit_remote(&app, req).await;
    }
    // The live voice upgrade, directly or for a saved server's session through this host's relay.
    let live_voice_upgrade = *req.method() == Method::GET
        && (path == "/api/speech/conversation/live"
            || path.strip_prefix("/api/backends/").and_then(|tail| tail.split_once('/')).is_some_and(|(id, rest)| {
                !id.is_empty() && !id.contains('/') && rest == "api/speech/conversation/live"
            }));
    let sidecar_path = path.strip_prefix("/sidecars/").is_some_and(|tail| !tail.is_empty() && !tail.starts_with('/'));
    let sidecar_upgrade = sidecar_path
        && !channel.ingress
        && *req.method() == Method::GET
        && h.get_all(header::UPGRADE).iter().count() == 1
        && h.get(header::UPGRADE).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && crate::shared::upgrade_requested(h);
    if !only(header::ORIGIN)
        || !only(header::REFERER)
        || !only(header::CONTENT_TYPE)
        || !only(axum::http::HeaderName::from_static("x-codenomad-server-pairing"))
        || !only(axum::http::HeaderName::from_static("x-codenomad-server-request"))
        || (h.contains_key(header::UPGRADE) && !live_voice_upgrade && !sidecar_upgrade)
    {
        return reply(Status::FORBIDDEN, "Cross-origin request rejected");
    }
    let supplied = h.get(header::ORIGIN).cloned();
    let origin_ok = supplied.as_ref().is_some_and(|v| v == channel.origin.as_str());
    let server = h.get("x-codenomad-server-request").is_some_and(|v| v == "1");
    let direct = channel.ingress || devices::direct_origin(&channel.origin);
    let server_pair = path == "/api/remote-control/server-pair";
    if server_pair {
        if !direct {
            return (
                Status::NOT_FOUND,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({"error":"Server pairing request rejected"})),
            )
                .into_response();
        }
        if req.method() != Method::POST
            || h.get("x-codenomad-server-pairing").is_none_or(|v| v != "1")
            || h.get(header::CONTENT_TYPE).is_none_or(|v| v != "application/json")
            || browser_metadata(h)
            || ["cookie", "cookie2", "authorization", "proxy-authorization"].iter().any(|name| h.contains_key(*name))
        {
            let mut denied = reply(Status::FORBIDDEN, "Server pairing request rejected");
            denied.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return cors(denied, None);
        }
        return cors(next.run(req).await, None);
    }
    let entry = direct
        && !server
        && matches!(*req.method(), Method::GET | Method::HEAD)
        && matches!(path.as_str(), "/" | "/remote-pair");
    if supplied.is_some() && !origin_ok
        || !entry
            && h.get(header::REFERER).is_some_and(|v| {
                !v.to_str()
                    .ok()
                    .and_then(|s| reqwest::Url::parse(s).ok())
                    .is_some_and(|u| u.origin().ascii_serialization() == channel.origin)
            })
    {
        return cors(reply(Status::FORBIDDEN, "Cross-origin request rejected"), None);
    }
    if sidecar_upgrade && !origin_ok && !h.contains_key(header::REFERER) {
        return cors(reply(Status::FORBIDDEN, "Cross-origin request rejected"), None);
    }
    if !channel.ingress && server && (!direct || server_metadata(h, live_voice_upgrade)) {
        return cors(reply(Status::UNAUTHORIZED, "This device is not paired"), None);
    }
    let method = req.method().clone();
    let ui = bundle
        .as_ref()
        .filter(|_| !server && direct)
        .and_then(|bundle| bundle.path(&method, &path).map(|asset| (bundle, asset)));
    let has_server_header = h.contains_key("x-codenomad-server-request");
    let memory_path = path == "/api/memory" || path.starts_with("/api/memory/");
    let memory_route = memory_relay_route(&path, &method);
    let remote_logout = !server && method == Method::POST && path == "/api/auth/logout";
    if entry && path == "/remote-pair" {
        if let Some(crate::host::ui::RemoteBundle::Rune(dir)) = &bundle
            && let Some(page) = crate::host::ui::rune_pair_page(dir, method).await
        {
            return cors(devices::pairing_page(page), supplied);
        }
        return cors(next.run(req).await, supplied);
    }
    if path == "/api/remote-control/pair" && method == Method::POST && !server {
        if !direct {
            return cors(reply(Status::NOT_FOUND, "Not found"), None);
        }
        if !channel.ingress {
            if !origin_ok {
                return cors(reply(Status::NOT_FOUND, "Not found"), None);
            }
            return cors(next.run(req).await, supplied);
        }
        let native_pairing =
            supplied.is_none() && !h.contains_key(header::REFERER) && !h.contains_key("sec-fetch-site");
        if !origin_ok && !native_pairing {
            return cors(reply(Status::FORBIDDEN, "Cross-origin request rejected"), None);
        }
        return cors(next.run(req).await, supplied);
    }
    if devices::approval::public(&path, &method) {
        if !direct || !origin_ok || has_server_header || h.contains_key("x-codenomad-server-pairing") {
            return cors(reply(Status::FORBIDDEN, "Device access request rejected"), None);
        }
        return cors(next.run(req).await, supplied);
    }
    let Ok((_, token)) = crate::auth::cookies(h, app.auth.cookie_name()) else {
        return cors(reply(Status::BAD_REQUEST, "Invalid cookie"), supplied);
    };
    let tunnel_active = app.remote_control.is_tunnel_active();
    let owner = match (token.filter(|_| direct), app.devices.as_ref()) {
        (Some(token), Some(devices)) => {
            devices::authenticate_async(
                devices,
                &token,
                (!channel.ingress).then_some(channel.origin.as_str()),
                tunnel_active,
            )
            .await
        }
        _ => None,
    };
    let server_authenticated = server && !server_metadata(h, live_voice_upgrade) && owner.is_some();
    // Direct HTTPS server-device requests authenticate before origin/catalog checks
    // (TS `gate.ts:133-138`); ingress unauthenticated mutations fail origin check with 403
    // even when `x-codenomad-server-request: 1` is sent (`gate.ts:177-183`).
    if !channel.ingress && server && owner.is_none() {
        return cors(reply(Status::UNAUTHORIZED, "This device is not paired"), supplied);
    }
    if !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) && !origin_ok && !server_authenticated {
        return cors(reply(Status::FORBIDDEN, "Cross-origin request rejected"), None);
    }
    if !channel.ingress && owner.is_none() && memory_path {
        return cors(reply(Status::UNAUTHORIZED, "This device is not paired"), supplied);
    }
    let paired_server = owner
        .as_ref()
        .zip(app.devices.as_ref())
        .is_some_and(|((id, _), devices)| devices.lock().unwrap().is_server_device(*id));
    let server_memory_relay = server_memory_allowed(server_authenticated, paired_server, channel.ingress);
    let server_memory = server_memory_relay && memory_route;
    let multi_backend = !has_server_header && owner.is_some() && crate::previews::backend::enabled(&app);
    let preview_ui = multi_backend && backend_ui_route;
    let memory_ui = multi_backend && memory_route && crate::previews::backend::explicitly_enabled(&app);
    let sidecar_ui = sidecar_path && !has_server_header && owner.is_some() && direct_sidecars_allowed(&app, &channel);
    let catalog_ok = in_catalog(&method, &path);
    let server_admin = server_authenticated && paired_server && is_server_admin_route(&method, &path);
    let device_approval = direct
        && (!has_server_header || server_authenticated)
        && !h.contains_key("x-codenomad-server-pairing")
        && devices::approval::paired(&path, &method);
    if (is_host_only_path(&path, &method) && !preview_ui && !sidecar_ui && !device_approval && !server_admin)
        || (memory_path && !memory_ui && !server_memory)
    {
        return cors(reply(Status::NOT_FOUND, "Not found"), supplied);
    }
    // Server-device requests are restricted to the reviewed server-device catalog (`TS gate.ts:138, 190`);
    // paired browsers are filtered by `is_host_only_path` above and reach mounted non-host routes directly.
    if server && !server_memory && !catalog_ok && !device_approval && !server_admin {
        return cors(reply(Status::NOT_FOUND, "Not found"), supplied);
    }
    if path == "/api/auth/status" && owner.is_none() {
        let mut response = if devices::approval::can_request(&app, &channel) {
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({"authenticated":false,"pairingRequired":true,"deviceApprovalAvailable":true})),
            )
                .into_response()
        } else {
            status(false)
        };
        crate::previews::backend::confirm_expected_server(&mut response, challenge);
        return cors(response, supplied);
    }
    if owner.is_none()
        && let Some((bundle, asset)) = ui
        && bundle.public(asset)
    {
        let response = bundle.serve(req, asset).await;
        let response = if response.headers().get(header::CACHE_CONTROL).is_some_and(|value| value == "no-store") {
            let mut r = reply(Status::UNAUTHORIZED, "This device is not paired");
            r.headers_mut().insert("x-codenomad-before-dispatch", HeaderValue::from_static("1"));
            r
        } else {
            response
        };
        return cors(response, supplied);
    }
    if owner.is_none()
        && (entry && path == "/"
            || channel.ingress
                && method == Method::GET
                && ui.is_some_and(|(bundle, asset)| {
                    matches!(bundle, crate::host::ui::RemoteBundle::Solid(_)) && !bundle.public(asset)
                }))
        && h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| {
            let accept = v.to_ascii_lowercase();
            accept.contains("text/html") || accept.contains("application/xhtml")
        })
    {
        return cors(
            (
                Status::FOUND,
                [
                    (header::LOCATION, "/remote-pair"),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::CONNECTION, "close"),
                ],
            )
                .into_response(),
            supplied,
        );
    }
    let Some((id, principal)) = owner else {
        let mut r = reply(Status::UNAUTHORIZED, "This device is not paired");
        r.headers_mut().insert("x-codenomad-before-dispatch", HeaderValue::from_static("1"));
        return cors(r, supplied);
    };
    // A paired server reaches live voice only as itself, relaying its own window's session.
    if (device_approval && server != paired_server)
        || (paired_server
            && ((!server_memory && !catalog_ok && !device_approval && !server_admin)
                || remote_logout
                || (live_voice_upgrade && !server)))
    {
        return cors(reply(Status::NOT_FOUND, "Not found"), supplied);
    }
    if live_voice_upgrade && (!origin_ok || (server && !paired_server)) {
        return cors(reply(Status::FORBIDDEN, "Cross-origin request rejected"), None);
    }
    let active_request = if let Some(proxy) = &proxy {
        // A pooled socket carries multiple clients. Downstream sees this request's device,
        // and the per-device principal only cancels work owned by this device.
        channel.principal = std::sync::Arc::new(std::sync::Mutex::new(Some(id)));
        if live_voice_upgrade {
            // Hyper drops the HTTP connection scope when it hands off the upgrade.
            channel.socket = principal.clone();
        }
        req.extensions_mut().insert(channel.clone());
        Some(proxy.requests.begin())
    } else {
        let mut socket = channel.principal.lock().unwrap_or_else(|e| e.into_inner());
        if socket.is_some_and(|previous| previous != id) {
            return reply(Status::FORBIDDEN, "Device socket authority changed");
        }
        if socket.is_none() {
            *socket = Some(id);
            let (principal, socket) = (principal.clone(), channel.socket.clone());
            tokio::spawn(async move {
                tokio::select! {_ = principal.cancelled()=>socket.cancel(),_ = socket.cancelled()=>{}}
            });
        }
        None
    };
    if path == "/api/auth/status" {
        let mut response = status(!principal.is_cancelled());
        crate::previews::backend::confirm_expected_server(&mut response, challenge);
        return cors(response, supplied);
    }
    let keep_backend_proof = preview_ui && (proxy.is_none() || relay_proof_route && !paired_server);
    strip_authority_headers(req.headers_mut(), keep_backend_proof);
    let logout_epoch = app.previews.logout_epoch(id);
    req.extensions_mut().insert(Principal(principal.clone()));
    req.extensions_mut().insert(DeviceAdmission { id, logout_epoch });
    if !server_memory_relay {
        req.extensions_mut().insert(MemoryOptInRequired);
    }
    // A paired server relays the Rune window that serves the hold.
    if paired_server && path.starts_with(crate::native_browser::PREFIX) {
        req.extensions_mut().insert(crate::auth::BrowserHoldCaller { local: false });
    }
    if server_authenticated && paired_server {
        req.extensions_mut().insert(ServerAdmin);
    }
    if !has_server_header && !paired_server {
        req.extensions_mut().insert(BrowserDevice(id));
    }
    let dispatch = async {
        match ui {
            Some((bundle, asset)) => bundle.serve(req, asset).await,
            None => next.run(req).await,
        }
    };
    let response = tokio::select! {
        biased;
        _=principal.cancelled()=>return reply(Status::UNAUTHORIZED,"This device is not paired"),
        response=dispatch=>response,
    };
    if response.status() == Status::SWITCHING_PROTOCOLS {
        return response;
    }
    if response.status() == Status::METHOD_NOT_ALLOWED
        && response.extensions().get::<crate::opencode::NativeBody>().is_none()
    {
        return cors(reply(Status::NOT_FOUND, "Not found"), supplied);
    }
    let (parts, body) = response.into_parts();
    let body = body.into_data_stream().take_until(principal.cancelled_owned()).map(move |chunk| {
        let _active = &active_request;
        chunk
    });
    cors(Response::from_parts(parts, axum::body::Body::from_stream(body)), supplied)
}
