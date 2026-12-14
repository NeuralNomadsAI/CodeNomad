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
    EXPECTED_SERVER, PROOF,
    credentials::{Secret, profile, saved_origin},
    deny, enabled,
    endpoints::{endpoint_error, ssh_failure},
    guard, id_ok, proof, refused, sound_proof, ssh,
    upstream::{
        auth_status, control_request, settle_reused_connection, transport_failure, verified_destination, verify_forward,
    },
};
use crate::{Shared, auth::Principal, settings::RECENT_FOLDERS_REVISION};

const AUTHORITY_QUERY: &str = "__codenomad_authority";
const LIVE_VOICE: &str = "/api/speech/conversation/live";
const UI_CONFIG: &str = "/api/storage/config/ui";
const SERVER_CONFIG: &str = "/api/storage/config/server";
const UI_STATE: &str = "/api/storage/state/ui";

fn touches_host_multi_backend(patch: &Value) -> bool {
    patch.get("settings").is_some_and(|settings| !settings.is_object() || settings.get("multiBackend").is_some())
}

fn admit_config_patch(path: &str, patch: &Value, missions_patch: bool, memory_opt_in: bool) -> Option<bool> {
    if path == UI_CONFIG
        && (touches_host_multi_backend(patch)
            || missions_patch && patch.get("patch").is_some_and(touches_host_multi_backend))
    {
        return None;
    }
    if path == SERVER_CONFIG
        && (patch.get("listeningMode").is_some()
            || patch.get("sidecarsOverDirectHttps").is_some()
            || patch.get("serverId").is_some())
    {
        return None;
    }
    if path == UI_STATE && patch.get("remoteServers").is_some() {
        return None;
    }
    let writes_memory = path == SERVER_CONFIG && patch.get("memoryEnabled").is_some();
    (!writes_memory || memory_opt_in).then_some(writes_memory)
}

fn config_write_refused() -> Response {
    crate::error(Status::FORBIDDEN, "This setting requires host access").into_response()
}

#[cfg(test)]
#[test]
fn remote_memory_relay_reserves_host_settings_and_requires_opt_in_for_memory_writes() {
    for settings in [Value::Null, json!(false), json!([]), json!({"multiBackend": null})] {
        assert_eq!(admit_config_patch(UI_CONFIG, &json!({"settings": settings}), false, true), None);
        assert_eq!(admit_config_patch(UI_CONFIG, &json!({"patch": {"settings": settings}}), true, true), None);
    }
    let locale = json!({"settings": {"locale": "fr"}});
    assert_eq!(admit_config_patch(UI_CONFIG, &locale, false, false), Some(false));
    for value in [Value::Null, json!(true), json!(false), json!("arbitrary")] {
        let patch = json!({"memoryEnabled": value});
        assert_eq!(admit_config_patch(SERVER_CONFIG, &patch, false, false), None);
        assert_eq!(admit_config_patch(SERVER_CONFIG, &patch, false, true), Some(true));
    }
    for patch in [
        json!({"listeningMode": "all"}),
        json!({"listeningMode": Value::Null}),
        json!({"sidecarsOverDirectHttps": true}),
        json!({"sidecarsOverDirectHttps": false}),
        json!({"sidecarsOverDirectHttps": Value::Null}),
        json!({"serverId": "forged"}),
        json!({"serverId": Value::Null}),
        json!({"serverId": "forged", "logLevel": "WARN"}),
    ] {
        assert_eq!(admit_config_patch(SERVER_CONFIG, &patch, false, false), None);
        assert_eq!(admit_config_patch(SERVER_CONFIG, &patch, false, true), None);
    }
    for patch in [
        json!({"remoteServers": []}),
        json!({"remoteServers": Value::Null}),
        json!({"remoteServers": [{"id": "x"}], "recentFolders": []}),
    ] {
        assert_eq!(admit_config_patch("/api/storage/state/ui", &patch, false, false), None);
        assert_eq!(admit_config_patch("/api/storage/state/ui", &patch, false, true), None);
    }
    assert_eq!(admit_config_patch("/api/storage/state/ui", &json!({"recentFolders": []}), false, false), Some(false));
}

pub(super) fn allowed(method: &Method, path: &str) -> bool {
    if path.contains('\\')
        || !(crate::auth::remote::in_catalog(method, path) || crate::auth::devices::approval::paired(path, method))
    {
        return false;
    }
    if !path.contains('%') {
        return true;
    }
    // The target's instance-storage route accepts one encoded owned directory as its key.
    let Some(segment) = path.strip_prefix("/api/storage/instances/") else { return false };
    !segment.contains('/') && crate::shared::decode_component(segment).is_some()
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
            // A browser's EventSource and WebSocket cannot carry the proof header.
            .is_some_and(|tail| {
                tail.split_once('/').is_some_and(|(id, path)| {
                    id_ok(id) && matches!(path, "api/events" | "api/speech/conversation/live")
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
fn saved_relay_requires_a_full_amend_head() {
    let path = "/api/workspaces/ws-1/worktrees/root/git-commit-amend";
    assert!(allowed(&Method::POST, &format!("{path}/{}", "a".repeat(40))));
    assert!(!allowed(&Method::POST, &format!("{path}/HEAD")));
    assert!(!allowed(&Method::POST, path));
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
    assert!(!allowed(&Method::POST, "/api/remote-control/pairings"));
}

#[cfg(test)]
#[test]
fn panel_scripts_saved_relay_allows_exact_surface() {
    for (method, path) in [
        (Method::GET, "/api/panel-scripts"),
        (Method::POST, "/api/panel-scripts"),
        (Method::POST, "/api/panel-scripts/inspect"),
        (Method::GET, "/api/panel-scripts/catalog"),
        (Method::POST, "/api/panel-scripts/catalog/install"),
        (Method::GET, "/api/panel-scripts/integrations"),
        (Method::POST, "/api/panel-scripts/integrations/install"),
        (Method::PATCH, "/api/panel-scripts/neuralnomads.design"),
        (Method::DELETE, "/api/panel-scripts/neuralnomads.design"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/sources"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/call"),
        (Method::PUT, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/worktree"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/viewport-frame"),
    ] {
        assert!(allowed(&method, path), "{method} {path} should be allowed");
    }
    for (method, path) in [
        (Method::DELETE, "/api/panel-scripts"),
        (Method::GET, "/api/panel-scripts/inspect"),
        (Method::POST, "/api/panel-scripts/catalog"),
        (Method::GET, "/api/panel-scripts/catalog/install"),
        (Method::POST, "/api/panel-scripts/integrations"),
        (Method::GET, "/api/panel-scripts/integrations/install"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design"),
        (Method::PUT, "/api/panel-scripts/neuralnomads.design"),
        (Method::PATCH, "/api/panel-scripts/catalog"),
        (Method::PATCH, "/api/panel-scripts/a..b"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/sources"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/call"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::DELETE, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/unknown"),
    ] {
        assert!(!allowed(&method, path), "{method} {path} should be rejected");
    }
}

fn after_id<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let (id, rest) = path.strip_prefix(prefix)?.split_once('/')?;
    (!id.is_empty()).then_some(rest)
}

fn session_instance_tail(path: &str) -> Option<&str> {
    let rest = after_id(path, "/workspaces/")?.strip_prefix("instance/api/session/")?;
    let (session, tail) = rest.split_once('/')?;
    (!matches!(session, "" | "active" | "global")).then_some(tail)
}

pub(super) fn relay_request(
    client: &reqwest::Client,
    method: &Method,
    target: reqwest::Url,
    server: &str,
    headers: &HeaderMap,
    projected: bool,
) -> reqwest::RequestBuilder {
    use crate::sessions::history::{OUTLINE_TOOLS_HEADER, wants_outline_tools};

    const CALENDAR_MISSION: &str = "x-codenomad-calendar-mission";
    const PERMISSION_DIFF: &str = "x-codenomad-permission-diff";
    const PERMISSION_REVIEW: &str = "x-codenomad-permission-review";
    let route = after_id(target.path(), "/api/workspaces/");
    let instance_tail = session_instance_tail(target.path());
    let outline = method == Method::POST && route == Some("session-history/outline") && wants_outline_tools(headers);
    let calendar = method == Method::GET && route == Some("missions/calendars");
    let recent_patch = method == Method::PATCH && target.path() == UI_STATE;
    let permission_summary = method == Method::GET && instance_tail == Some("permission");
    let permission_reply = method == Method::POST
        && instance_tail.is_some_and(|tail| {
            tail.strip_prefix("permission/")
                .and_then(|rest| rest.strip_suffix("/reply"))
                .is_some_and(|id| !id.is_empty() && !id.contains('/'))
        });
    let mut request = client.request(method.clone(), target).header(EXPECTED_SERVER, server);
    if recent_patch {
        for value in headers.get_all(RECENT_FOLDERS_REVISION) {
            request = request.header(RECENT_FOLDERS_REVISION, value);
        }
    }
    if outline {
        request = request.header(OUTLINE_TOOLS_HEADER, "1");
    }
    if calendar && let Some(value) = headers.get(CALENDAR_MISSION) {
        request = request.header(CALENDAR_MISSION, value);
    }
    if permission_summary {
        let mut diffs = headers.get_all(PERMISSION_DIFF).into_iter();
        if diffs.next().is_some_and(|value| value == "summary-v1") && diffs.next().is_none() {
            request = request.header(PERMISSION_DIFF, "summary-v1");
        }
    }
    if permission_reply {
        for name in [PERMISSION_REVIEW, PERMISSION_DIFF] {
            if let Some(value) = headers.get(name) {
                request = request.header(name, value);
            }
        }
    }
    for name in [
        "accept",
        "accept-language",
        "content-type",
        "range",
        "if-match",
        "if-none-match",
        "if-modified-since",
        "last-event-id",
        "x-codenomad-client-id",
        "x-codenomad-location",
        "x-codenomad-media",
        "x-codenomad-history-placement",
        "x-codenomad-session-placement",
        "x-codenomad-session-directory",
        "x-codenomad-user-files",
        "x-codenomad-window-filter",
        "x-codenomad-pending-reconciliation",
        "x-codenomad-human-answer",
        "x-codenomad-preview-channel",
        "x-opencode-directory",
        "x-opencode-workspace",
    ] {
        if projected && matches!(name, "range" | "if-none-match" | "if-modified-since") {
            continue;
        }
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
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
    // The live voice WebSocket is the one upgrade a saved server's session relays.
    let voice = req.headers().contains_key(header::UPGRADE);
    if !id_ok(raw_id)
        || !allowed(req.method(), &path)
        || (voice && (req.method() != Method::GET || path != LIVE_VOICE || !super::super::proxy::upgrade(&req)))
    {
        return refused();
    }
    let remote = crate::auth::tls::https_only(&req).is_some();
    let workspace_route = path
        .strip_prefix("/workspaces/")
        .and_then(|tail| tail.split_once("/instance"))
        .map(|(_, route)| route.trim_end_matches('/'));
    let instructions_mutation = remote
        && workspace_route
            .is_some_and(|route| crate::opencode::proxy::memory_instruction_mutation(route, req.method()));
    let project_instructions = remote
        && workspace_route.is_some_and(|route| crate::opencode::proxy::instruction_collection(route, req.method()));
    let project_config = remote && path == SERVER_CONFIG;
    if instructions_mutation && !super::explicitly_enabled(&app) {
        return refused();
    }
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
    if crate::auth::devices::approval::paired(&path, req.method())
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
    let mut memory_config_write = false;
    if remote && method == Method::PATCH && matches!(path.as_str(), UI_CONFIG | SERVER_CONFIG | UI_STATE) {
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
        let missions_patch = target.query_pairs().any(|(key, value)| key == "conditional" && value == "missions-v1");
        let Some(writes_memory) = admit_config_patch(&path, &patch, missions_patch, super::explicitly_enabled(&app))
        else {
            return config_write_refused();
        };
        memory_config_write = writes_memory;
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
        if (instructions_mutation || memory_config_write) && !super::explicitly_enabled(&app) {
            return Ok(None);
        }
        let mut request =
            relay_request(&client, &method, target, &g.server, &parts.headers, project_instructions || project_config);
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
        request.send().await.map(Some).map_err(transport_failure)
    };
    let response = tokio::select! {
        biased;
        _ = principal.cancelled() => return deny(),
        _ = g.signal.cancelled() => return refused(),
        result = tokio::time::timeout(Duration::from_secs(30), call) => match result {
            Ok(Ok(Some(res))) if g.current(&app) => res,
            Ok(Ok(Some(res))) if project_config && method == Method::PATCH && res.status().is_success() => {
                return (res.status(), [(header::CACHE_CONTROL, "no-store")]).into_response();
            }
            Ok(Ok(None)) if memory_config_write => return config_write_refused(),
            Ok(Ok(None)) => return refused(),
            Ok(Err(ssh::Error::PinMismatch)) => return ssh_failure(ssh::Error::PinMismatch),
            _ => return endpoint_error(Status::BAD_GATEWAY, "unreachable"),
        },
    };
    let status = response.status();
    let mut headers = HeaderMap::new();
    if method == Method::GET && path == UI_STATE {
        for value in response.headers().get_all(RECENT_FOLDERS_REVISION) {
            headers.append(RECENT_FOLDERS_REVISION, value.clone());
        }
    }
    if method == Method::GET
        && after_id(&path, "/api/workspaces/").and_then(|route| after_id(route, "worktrees/")) == Some("git-status")
    {
        for name in ["x-codenomad-git-status-truncated", "x-codenomad-git-status-limit"] {
            if let Some(value) = response.headers().get(name) {
                headers.insert(name, value.clone());
            }
        }
    }
    for name in [
        "content-type",
        "content-encoding",
        "content-disposition",
        "content-range",
        "accept-ranges",
        "etag",
        "last-modified",
        "retry-after",
        "x-codenomad-before-dispatch",
        "x-codenomad-pre-dispatch",
        "x-codenomad-history-placement",
        "x-codenomad-session-placement",
        "x-codenomad-session-directory",
        "x-frame-format",
        "x-frame-width",
        "x-frame-height",
        "x-frame-seq",
    ] {
        if let Some(value) = response.headers().get(name) {
            headers.insert(name, value.clone());
        }
    }
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox".parse().unwrap());
    headers.insert("x-content-type-options", "nosniff".parse().unwrap());
    if (project_instructions || project_config)
        && status.is_success()
        && method != Method::HEAD
        && !super::explicitly_enabled(&app)
    {
        let committed_patch = project_config && method == Method::PATCH;
        // Keep the destination's status if cancellation or a broken upstream body prevents projection.
        let unsupported = || {
            if committed_patch {
                (status, [(header::CACHE_CONTROL, "no-store")]).into_response()
            } else {
                endpoint_error(Status::BAD_GATEWAY, "unreachable")
            }
        };
        let value = tokio::select! {
            biased;
            _ = principal.cancelled() => return if committed_patch { unsupported() } else { deny() },
            _ = g.signal.cancelled() => return if committed_patch { unsupported() } else { refused() },
            result = tokio::time::timeout(Duration::from_secs(30), response.json::<Value>()) => {
                match result { Ok(Ok(value)) if g.current(&app) => value, _ => return unsupported() }
            }
        };
        let value = if project_instructions {
            let Some(listing) = crate::opencode::proxy::without_memory_instruction(value) else {
                return unsupported();
            };
            listing
        } else {
            let Value::Object(mut server) = value else { return unsupported() };
            server.remove("memoryEnabled");
            Value::Object(server)
        };
        for name in [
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
    let Some(dest) = saved_origin(&app, &id) else { return refused() };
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
#[test]
fn permission_review_and_diff_headers_are_scoped_to_session_permission_routes() {
    const DIFF: &str = "x-codenomad-permission-diff";
    const REVIEW: &str = "x-codenomad-permission-review";
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let origin = reqwest::Url::parse("https://saved.example.test").unwrap();
    let forward = |method: Method, path: &str, pairs: &[(&str, &str)]| {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers
                .append(axum::http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        let target = origin.join(path).unwrap();
        let req = relay_request(&client, &method, target, "fixture", &headers, false).build().unwrap();
        let get = |name: &str| req.headers().get(name).map(|v| v.to_str().unwrap().to_owned());
        (get(REVIEW), get(DIFF), get("x-codenomad-permission-other"))
    };

    let list = "/workspaces/ws-1/instance/api/session/ses_1/permission";
    let reply = "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply";
    assert_eq!(
        forward(Method::GET, list, &[(DIFF, "summary-v1"), (REVIEW, "v1"), ("x-codenomad-permission-other", "1")]),
        (None, Some("summary-v1".into()), None)
    );
    assert_eq!(
        forward(Method::POST, reply, &[(REVIEW, "v1"), (DIFF, "deadbeef"), ("x-codenomad-permission-other", "1")]),
        (Some("v1".into()), Some("deadbeef".into()), None)
    );
    assert_eq!(forward(Method::POST, reply, &[(REVIEW, "v1")]), (Some("v1".into()), None, None));

    // Counter-proofs: HEAD, duplicate/unsupported GET values, detail GET, global/active and other routes drop both.
    assert_eq!(forward(Method::GET, list, &[(DIFF, "summary-v1"), (DIFF, "summary-v1")]), (None, None, None));
    assert_eq!(forward(Method::GET, list, &[(DIFF, "other")]), (None, None, None));
    for (method, path) in [
        (Method::HEAD, list),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/global/permission"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/active/permission"),
        (Method::GET, reply),
        (Method::POST, list),
        (Method::POST, "/workspaces/ws-1/instance/api/session/global/permission/per_1/reply"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/active/permission/per_1/reply"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply/extra"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/message"),
        (Method::GET, "/api/workspaces/ws-1/worktrees/root/git-status"),
    ] {
        assert_eq!(
            forward(method.clone(), path, &[(REVIEW, "v1"), (DIFF, "summary-v1")]),
            (None, None, None),
            "{method} {path}"
        );
    }
}
