use std::time::Duration;

use axum::{
    Json,
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    EXPECTED_SERVER, IDENTITY_CHALLENGE, PROOF,
    credentials::{Secret, connecting_origin, profile},
    deny, enabled,
    endpoints::{endpoint_error, ssh_failure},
    guard, id_ok, proof, refused, sound_proof, ssh,
    upstream::{
        auth_status, control_request, settle_reused_connection, transport_failure, verified_destination, verify_forward,
    },
};
use crate::{Shared, auth_types::Principal, sessions::long_write::LONG_WRITE};

const AUTHORITY_QUERY: &str = "__codenomad_authority";
const LIVE_VOICE: &str = "/api/speech/conversation/live";
const SERVER_CONFIG: &str = "/api/storage/config/server";
const UI_STATE: &str = "/api/storage/state/ui";

/// Saved servers and the installation identity are not written through a relay.
fn config_patch_refused(path: &str, patch: &Value) -> bool {
    path == SERVER_CONFIG && patch.get("serverId").is_some() || path == UI_STATE && patch.get("remoteServers").is_some()
}

fn config_write_refused() -> Response {
    crate::error(Status::FORBIDDEN, "This setting requires host access").into_response()
}

#[cfg(test)]
#[test]
fn relay_refuses_only_saved_server_and_identity_writes() {
    for value in [Value::Null, json!("forged")] {
        assert!(config_patch_refused(SERVER_CONFIG, &json!({"serverId": value, "logLevel": "WARN"})));
    }
    for value in [Value::Null, json!([]), json!([{"id": "x"}])] {
        assert!(config_patch_refused(UI_STATE, &json!({"remoteServers": value, "recentFolders": []})));
    }
    for patch in [json!({"memoryEnabled": true}), json!({"listeningMode": "all", "httpsPort": 10443})] {
        assert!(!config_patch_refused(SERVER_CONFIG, &patch));
    }
    assert!(!config_patch_refused(UI_STATE, &json!({"recentFolders": []})));
}

pub(super) fn allowed(method: &Method, path: &str) -> bool {
    use crate::auth_types::{paired_approval_route, paired_server_path, route_path};
    path.parse::<axum::http::Uri>().is_ok_and(|uri| route_path(&uri).is_some())
        && (paired_server_path(path, method) || paired_approval_route(path, method))
}

pub(crate) fn has_event_proof(req: &Request) -> bool {
    event_proof(req).is_some()
}

fn event_proof(req: &Request) -> Option<String> {
    if *req.method() != Method::GET
        || !req
            .uri()
            .path()
            .strip_prefix("/api/backends/")
            // EventSource, WebSocket and the browser's video element cannot set the proof header.
            .is_some_and(|tail| {
                tail.split_once('/').is_some_and(|(id, path)| {
                    id_ok(id)
                        && (matches!(
                            path,
                            "api/events" | "api/speech/conversation/live" | "api/filesystem/files/media"
                        ) || path
                            .strip_prefix("api/workspaces/")
                            .and_then(|p| p.split_once('/'))
                            .is_some_and(|(workspace, rest)| id_ok(workspace) && rest == "files/media"))
                })
            })
    {
        return None;
    }
    let mut fields = req.uri().query()?.split('&').filter_map(|field| field.strip_prefix("__codenomad_authority="));
    let raw = fields.next()?;
    (sound_proof(raw) && fields.next().is_none()).then(|| raw.to_owned())
}

#[cfg(test)]
#[test]
fn device_approval_saved_relay_allows_only_the_paired_surface() {
    let root = "/api/remote-control/device-requests";
    let decision = "/api/remote-control/device-requests/decision";
    assert!(allowed(&Method::GET, root));
    assert!(allowed(&Method::POST, decision));
    assert!(!allowed(&Method::POST, root));
    assert!(!allowed(&Method::POST, "/api/remote-control/device-requests/claim"));
    assert!(!allowed(&Method::GET, decision));
    assert!(allowed(&Method::POST, "/api/remote-control/pairings"));
}

/// CodeNomad's and OpenCode's own headers pass both ways, new ones included. The rest names each
/// hop's identity, proof or pairing.
fn feature_header(name: &str) -> bool {
    ["x-codenomad-", "x-opencode-", "x-frame-"].iter().any(|prefix| name.starts_with(prefix))
        && !matches!(
            name,
            PROOF
                | EXPECTED_SERVER
                | IDENTITY_CHALLENGE
                | "x-codenomad-remote-control"
                | "x-codenomad-server-request"
                | "x-codenomad-server-pairing"
                | "x-codenomad-device-request"
                | "x-codenomad-local-pair"
                | "x-frame-options"
        )
}

pub(super) fn relay_request(
    client: &reqwest::Client,
    method: &Method,
    target: reqwest::Url,
    server: &str,
    headers: &HeaderMap,
) -> reqwest::RequestBuilder {
    let mut request = client.request(method.clone(), target).header(EXPECTED_SERVER, server);
    for name in [
        "accept",
        "accept-language",
        "content-type",
        "range",
        "if-match",
        "if-none-match",
        "if-modified-since",
        "last-event-id",
    ] {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    for (name, value) in headers.iter().filter(|(name, _)| feature_header(name.as_str()) || *name == "prefer") {
        request = request.header(name, value);
    }
    request
}

pub(super) async fn business(
    State(app): State<Shared>,
    Path((id, _)): Path<(String, String)>,
    req: Request,
) -> Response {
    let tail = req.uri().path().strip_prefix("/api/backends/").and_then(|part| part.split_once('/'));
    let Some((raw_id, path)) = tail.filter(|(raw_id, _)| *raw_id == id) else { return refused() };
    let path = format!("/{path}");
    let remote = crate::auth_types::https_only(&req).is_some();
    let voice = req.headers().contains_key(header::UPGRADE);
    if !id_ok(raw_id)
        || !allowed(req.method(), &path)
        || (voice && (req.method() != Method::GET || path != LIVE_VOICE || !super::super::proxy::upgrade(&req)))
    {
        return refused();
    }
    let workspace_route = path
        .strip_prefix("/workspaces/")
        .and_then(|tail| tail.split_once("/instance"))
        .map(|(_, route)| route.trim_end_matches('/'));
    let Some(principal) = req.extensions().get::<Principal>().map(|p| p.0.clone()) else { return deny() };
    // A native caller carries the exact proof header; EventSource uses the same-origin query.
    let event = event_proof(&req);
    let header_proof = proof(req.headers());
    if !guard(&app, &req) {
        return deny();
    }
    if req.headers().contains_key(PROOF) && event.is_some() {
        return refused();
    }
    let request_proof = if req.headers().contains_key(PROOF) { header_proof } else { event.as_deref() };
    let Some(g) = request_proof.and_then(|proof| app.previews.owners.exact(&app, &id, proof)) else { return refused() };
    let Some((_, credential)) = profile(&app, &id) else { return refused() };
    if crate::auth_types::paired_approval_route(&path, req.method())
        && !matches!(credential.secret, Secret::Device { .. })
    {
        return refused();
    }
    let query = req.uri().query().map(|query| {
        if event.is_none() {
            return query.to_owned();
        }
        query.split('&').filter(|field| !field.starts_with("__codenomad_authority=")).collect::<Vec<_>>().join("&")
    });
    let Ok(mut target) = g.origin.join(&path) else { return refused() };
    if target.path() != path || target.origin() != g.origin.origin() {
        return refused();
    }
    target.set_query(query.as_deref().filter(|q| !q.is_empty()));
    if target.query_pairs().any(|(key, _)| key == AUTHORITY_QUERY) {
        return refused();
    }
    if voice {
        // The handshake and the paired credential go upstream; bytes then flow both ways until
        // either side, the caller's authority or the server's generation ends.
        let mut req = req;
        let on_upgrade = hyper::upgrade::on(&mut req);
        let mut outbound = HeaderMap::new();
        for name in ["sec-websocket-key", "sec-websocket-version"] {
            if let Some(value) = req.headers().get(name) {
                outbound.insert(name, value.clone());
            }
        }
        let send = async {
            let client = g.credential_client(&app, false).await?;
            if !g.current(&app) || principal.is_cancelled() {
                return Err(ssh::Error::Network);
            }
            let mut request = client
                .request(Method::GET, target)
                .header(EXPECTED_SERVER, &g.server)
                .headers(outbound)
                .header(header::UPGRADE, "websocket")
                .header(header::CONNECTION, "Upgrade")
                // Live voice serves only its own exact origin.
                .header(header::ORIGIN, g.origin.origin().ascii_serialization());
            if let Some(cookie) = g.cookie.lock().unwrap().clone() {
                request = request.header(header::COOKIE, cookie);
            }
            if matches!(credential.secret, Secret::Device { .. }) {
                request = request.header("x-codenomad-server-request", "1");
            }
            request.send().await.map_err(transport_failure)
        };
        let response = tokio::select! {
            biased;
            _ = principal.cancelled() => return deny(),
            _ = g.signal.cancelled() => return refused(),
            result = tokio::time::timeout(Duration::from_secs(15), send) => match result {
                Ok(Ok(res)) if g.current(&app) => res,
                Ok(Err(ssh::Error::PinMismatch)) => return ssh_failure(ssh::Error::PinMismatch),
                _ => return endpoint_error(Status::BAD_GATEWAY, "unreachable"),
            },
        };
        if response.status() != Status::SWITCHING_PROTOCOLS {
            return super::super::proxy::make(response.status(), HeaderMap::new(), Body::empty());
        }
        let mut headers = HeaderMap::new();
        for name in ["upgrade", "connection", "sec-websocket-accept"] {
            for value in response.headers().get_all(name) {
                headers.append(name, value.clone());
            }
        }
        let until = g.signal.child_token();
        let ended = until.clone();
        tokio::spawn(async move {
            tokio::select! { _ = principal.cancelled() => ended.cancel(), _ = ended.cancelled() => {} }
        });
        // The tunnel's end also releases the watcher above.
        let done = std::sync::Arc::new(super::super::CancelOnDrop(until.clone()));
        return super::super::proxy::tunnel(response, headers, on_upgrade, until, Some(done)).await;
    }
    let (parts, mut body) = req.into_parts();
    let method = parts.method;
    // The destination decodes route parameters (`%73erver`).
    let decoded = percent_encoding::percent_decode_str(&path).decode_utf8_lossy();
    if remote && method == Method::PATCH && matches!(decoded.as_ref(), SERVER_CONFIG | UI_STATE) {
        let bytes = tokio::select! {
            biased;
            _ = principal.cancelled() => return deny(),
            _ = g.signal.cancelled() => return refused(),
            result = tokio::time::timeout(Duration::from_secs(30), axum::body::to_bytes(body, 2 * 1024 * 1024)) => {
                match result {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(_)) => return crate::error(Status::PAYLOAD_TOO_LARGE, "Config patch is too large").into_response(),
                    Err(_) => return crate::error(Status::REQUEST_TIMEOUT, "Config patch timed out").into_response(),
                }
            }
        };
        let patch = match crate::shared::fastify::body(&parts.headers, &bytes) {
            Ok(Some(crate::shared::fastify::Body::Json(patch))) => patch,
            Ok(None) => Value::Null,
            Ok(Some(_)) => {
                return crate::error(Status::BAD_REQUEST, "Config patch must be a JSON object").into_response();
            }
            Err(error) => return error.into_response(),
        };
        if config_patch_refused(&decoded, &patch) {
            return config_write_refused();
        }
        body = Body::from(bytes);
    }
    let mut panel_viewport_call = false;
    if method == Method::POST && path.starts_with("/api/panel-scripts/") && path.ends_with("/call") {
        let bytes = tokio::select! {
            biased;
            _ = principal.cancelled() => return deny(),
            _ = g.signal.cancelled() => return refused(),
            result = tokio::time::timeout(Duration::from_secs(30), axum::body::to_bytes(body, 2 * 1024 * 1024)) => {
                match result {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(_)) => return crate::error(Status::PAYLOAD_TOO_LARGE, "Panel call is too large").into_response(),
                    Err(_) => return crate::error(Status::REQUEST_TIMEOUT, "Panel call timed out").into_response(),
                }
            }
        };
        let raw = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        panel_viewport_call = match serde_json::from_slice::<Value>(raw) {
            Ok(parsed) => parsed["method"].as_str().is_none_or(|m| m.starts_with("viewport.")),
            Err(_) => true,
        };
        body = Body::from(bytes);
    }
    let call = async {
        let client = g.credential_client(&app, false).await?;
        if !g.current(&app) || principal.is_cancelled() {
            return Err(ssh::Error::Network);
        }
        let mut request = relay_request(&client, &method, target, &g.server, &parts.headers);
        if let Some(cookie) = g.cookie.lock().unwrap().clone() {
            request = request.header(header::COOKIE, cookie);
        }
        if matches!(credential.secret, Secret::Device { .. }) {
            request = request.header("x-codenomad-server-request", "1");
        } else if !matches!(method, Method::GET | Method::HEAD) {
            request = request.header(header::ORIGIN, g.origin.origin().ascii_serialization());
        }
        if !matches!(method, Method::GET | Method::HEAD) {
            request = request.body(reqwest::Body::wrap_stream(body.into_data_stream()));
        }
        request.send().await.map_err(transport_failure)
    };
    let response = tokio::select! {
        biased;
        _ = principal.cancelled() => return deny(),
        _ = g.signal.cancelled() => return refused(),
        // The caller sets the deadline of its own request and leaves when it ends.
        result = tokio::time::timeout(LONG_WRITE, call) => match result {
            Ok(Ok(res)) if g.current(&app) => res,
            Ok(Err(ssh::Error::PinMismatch)) => return ssh_failure(ssh::Error::PinMismatch),
            _ => return endpoint_error(Status::BAD_GATEWAY, "unreachable"),
        },
    };
    let status = response.status();
    let mut headers = HeaderMap::new();
    for name in [
        "content-type",
        "content-encoding",
        "content-disposition",
        "content-range",
        "accept-ranges",
        "etag",
        "last-modified",
        "retry-after",
    ] {
        if let Some(value) = response.headers().get(name) {
            headers.insert(name, value.clone());
        }
    }
    for (name, value) in response.headers().iter().filter(|(name, _)| feature_header(name.as_str())) {
        headers.append(name.clone(), value.clone());
    }
    // Keep the length of the requested slice for media decoders seeking through a saved server.
    if status == Status::PARTIAL_CONTENT
        && headers.contains_key(header::CONTENT_RANGE)
        && let Some(length) = response.headers().get(header::CONTENT_LENGTH)
    {
        headers.insert(header::CONTENT_LENGTH, length.clone());
    }
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox".parse().unwrap());
    headers.insert("x-content-type-options", "nosniff".parse().unwrap());
    if panel_viewport_call && status.is_success() {
        if headers.contains_key(header::CONTENT_ENCODING) {
            return endpoint_error(Status::BAD_GATEWAY, "unreachable");
        }
        let value = tokio::select! {
            biased;
            _ = principal.cancelled() => return deny(),
            _ = g.signal.cancelled() => return refused(),
            result = tokio::time::timeout(
                Duration::from_secs(30),
                crate::extensions::scripts_integration::read_json_bounded(response, 16 * 1024 * 1024),
            ) => match result {
                Ok(Ok(mut value)) if g.current(&app) => {
                    crate::extensions::scripts::strip_host_loopback_endpoints(&mut value);
                    value
                }
                _ => return endpoint_error(Status::BAD_GATEWAY, "unreachable"),
            },
        };
        for name in [
            header::CONTENT_LENGTH,
            header::CONTENT_ENCODING,
            header::CONTENT_DISPOSITION,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::ETAG,
            header::LAST_MODIFIED,
        ] {
            headers.remove(name);
        }
        headers.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
        return super::super::proxy::make(status, headers, Json(value).into_response().into_body());
    }
    if matches!(method, Method::GET | Method::HEAD)
        && matches!(status, Status::OK | Status::NOT_MODIFIED)
        && super::relay_cache::is_opencode_catalog_route(workspace_route)
    {
        super::relay_cache::apply_catalog_cache_headers(response.headers(), &mut headers);
    }
    if status == Status::NOT_MODIFIED || method == Method::HEAD {
        return super::super::proxy::make(status, headers, Body::empty());
    }
    let body = response.bytes_stream().take_until(async move {
        tokio::select! { _ = principal.cancelled() => {}, _ = g.signal.cancelled() => {} }
    });
    super::super::proxy::make(status, headers, Body::from_stream(body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Browse {
    path: Option<String>,
}

pub(super) async fn browse(State(app): State<Shared>, Path(id): Path<String>, req: Request) -> Response {
    if !guard(&app, &req) {
        return deny();
    }
    let principal = req.extensions().get::<Principal>().unwrap().0.clone();
    if !id_ok(&id) || !enabled(&app) {
        return refused();
    }
    let Some(dest) = connecting_origin(&app, &id) else { return refused() };
    let lane = app.previews.owners.lane(&id);
    let Some(admitted) = lane.admit(Some(&dest)) else { return refused() };
    let action = async {
        let body = axum::body::to_bytes(req.into_body(), 24 * 1024).await.ok()?;
        let body: Browse = serde_json::from_slice(&body).ok()?;
        let _serialized = lane.serial.lock().await;
        let (observed, credential) = profile(&app, &id)?;
        if observed != dest || admitted.is_cancelled() || !enabled(&app) {
            return None;
        }
        if credential.unbound_ssh(&dest) {
            return Some(ssh_failure(ssh::Error::Credentials));
        }
        let forward = match app.previews.owners.forward(&id, &dest) {
            Ok(forward) => forward,
            Err(error) => return Some(ssh_failure(error)),
        };
        let mut trial = app.previews.owners.trial(&id, &forward);
        let known = app
            .previews
            .owners
            .generations
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .filter(|generation| generation.current(&app));
        let expected = known.as_ref().map(|generation| generation.server.as_str()).or(credential.server_id.as_deref());
        let client = match verified_destination(&app, &dest, forward.as_deref(), expected, &credential, true).await {
            Ok(client) => client,
            Err(error) => return Some(ssh_failure(error)),
        };
        let current = || {
            !admitted.is_cancelled()
                && !app.previews.owners.closed.is_cancelled()
                && enabled(&app)
                && profile(&app, &id).is_some_and(|(new, saved)| new == dest && saved.digest() == credential.digest())
                && forward.as_ref().is_none_or(|forward| !forward.failed())
        };
        if !current() {
            return None;
        }
        if let Err(error) = verify_forward(&app, &id, &dest, &credential, &forward).await {
            return Some(ssh_failure(error));
        }
        if !current() {
            return None;
        }
        let origin = &dest.origin;
        let cookie = credential.cookie();
        match auth_status(&client, &dest, &credential).await {
            Ok(true) => {}
            Ok(false) => return Some(ssh_failure(ssh::Error::Credentials)),
            Err(error) => return Some(ssh_failure(error)),
        }
        let mut path = origin.join("/api/filesystem").ok()?;
        let named = body.path.is_some();
        if let Some(dir) = body.path {
            path.query_pairs_mut().append_pair("path", &dir);
        }
        let path = path.query().map_or_else(|| "/api/filesystem".to_owned(), |q| format!("/api/filesystem?{q}"));
        if !current() {
            return None;
        }
        let listing = control_request(&client, origin, &credential, &cookie, Method::GET, &path, None).await?;
        if named && listing.status() == Status::BAD_REQUEST {
            return Some(endpoint_error(Status::BAD_GATEWAY, "path_unavailable"));
        }
        if listing.status() != Status::OK || !current() {
            return None;
        }
        let listing = crate::opencode::read_json(listing, 1024 * 1024).await.ok()?;
        settle_reused_connection().await;
        let ui =
            control_request(&client, origin, &credential, &cookie, Method::GET, "/api/storage/state/ui", None).await?;
        if ui.status() != Status::OK {
            return None;
        }
        let ui = crate::opencode::read_json(ui, 1024 * 1024).await.ok()?;
        let recents =
            ui["recentFolders"].as_array().map(|values| values.iter().take(2000).cloned().collect::<Vec<_>>());
        current().then(|| {
            trial.keep();
            Json(json!({"listing":listing,"recents":recents.unwrap_or_default()})).into_response()
        })
    };
    tokio::select! {
        biased;
        _ = principal.cancelled() => deny(),
        _ = admitted.cancelled() => refused(),
        r = tokio::time::timeout(Duration::from_secs(45),action) => r.ok().flatten().unwrap_or_else(refused),
    }
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod relay_tests;
