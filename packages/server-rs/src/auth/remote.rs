//! Admission on the HTTPS listener: a paired device's cookie bound to its connection, the reviewed
//! route catalog and CORS.
use crate::{Shared, auth::Principal, auth::devices, auth::tls};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use regex::Regex;
use serde_json::json;
use std::sync::LazyLock;

// Intersection of the reviewed TS server-device catalog (`SERVER_DEVICE_ROUTES`)
// and Rust's implemented endpoints, with the browser hold routes a relayed Rune window
// serves. Enforced for server-device requests; paired
// browsers are filtered by `is_host_only_path` to match `gate.ts`.
static CATALOG: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
    ("GET",r"^/api/(?:meta|events|auth/status|filesystem(?:/files/content)?|storage/(?:state/ui|config/(?:ui|server))|panel-extensions|workspaces)$"),
    ("POST",r"^/api/filesystem/folders$"),
    ("POST",r"^/api/panel-extensions(?:/inspect)?$"),
    ("PATCH DELETE",r"^/api/panel-extensions/[^/]+$"),
    ("GET",r"^/api/panel-scripts(?:/(?:catalog|integrations))?$"),
    ("POST",r"^/api/panel-scripts(?:/(?:inspect|catalog/install|integrations/install))?$"),
    ("PATCH DELETE",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}$"),
    ("GET",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/sources$"),
    ("POST",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/(?:call|worktree|viewport-frame)$"),
    ("PUT",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/data$"),
    ("GET",r"^/api/workspaces/[^/]+(?:/(?:background-shells|git-branches|repository-source|worktrees|pending-requests|sessions/[^/]+/(?:permission-receipts|automations|goal)))?$"),
    ("POST",r"^/api/workspaces/[^/]+/sessions/[^/]+/automations/[^/]+/(?:pause|resume|run)$"),
    ("DELETE",r"^/api/workspaces/[^/]+/sessions/[^/]+/automations/[^/]+$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/sessions/[^/]+/permission-mode$"),
    ("GET",r"^/api/workspaces/[^/]+/(?:files(?:/preview|/search|/content)?|worktrees/[^/]+/(?:git-status|git-diff|git-history(?:/[a-f0-9]+)?))$"),
    ("PUT",r"^/api/workspaces/[^/]+/files/content$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:git-init|worktrees/[^/]+/git-(?:(?:stage|unstage)(?:/literal)?|discard(?:/confirmed)?|commit|commit-amend/(?:[a-f0-9]{40}|[a-f0-9]{64})))$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:worktrees|sessions/[^/]+/worktree)$"),
    ("DELETE",r"^/api/workspaces/[^/]+/worktrees/[^/]+$"),
    // `instance/api` delegates route and ownership enforcement to `opencode::proxy::relay`.
    ("GET POST PUT PATCH DELETE",r"^/workspaces/[^/]+/instance/api/.+$"),
    ("GET",r"^/api/(?:missions(?:/v3)?/playbooks|workspaces/[^/]+/missions(?:/v3(?:/msn_[a-z0-9_-]+)?|/msn_[a-z0-9_-]+/content))$"),
    ("PATCH DELETE",r"^/api/workspaces/[^/]+/missions(?:/v3)?/msn_[a-z0-9_-]+$"),
    ("GET",r"^/api/workspaces/[^/]+/missions/[^/]+/admission$"),
    ("GET",r"^/api/workspaces/[^/]+/missions/creation/[A-Za-z0-9_-]+$"),
    ("GET",r"^/api/workspaces/[^/]+/missions/calendars$"),
    ("POST",r"^/api/workspaces/[^/]+/missions/calendars/[A-Za-z0-9_-]{3,100}/(?:pause|resume)$"),
    ("POST",r"^/api/workspaces/[^/]+/missions(?:/v3(?:/msn_[a-z0-9_-]+/control)?|/panel-page|/msn_[a-z0-9_-]+/(?:control|recover))?$"),
    ("GET PUT DELETE",r"^/api/storage/instances/[^/]+$"),
    ("PATCH",r"^/api/storage/(?:state/ui|config/[^/]+)$"),
    ("GET",r"^/api/(?:remote-control/status|config-files)$"),
    ("GET POST",r"^/api/opencode/(?:update|login-start)$"),
    ("POST",r"^/api/opencode/service$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/provider-accounts/[^/]+$"),
    ("GET PUT",r"^/api/config-files/[^/]+/content$"),
    ("POST",r"^/api/storage/binaries/validate$"),
    ("POST",r"^/api/(?:client-connections/pong|workspaces(?:/clone|/creation/cancel|/[^/]+/creation/release)?)$"),
    ("GET POST",r"^/api/workspaces/temporary$"),
    ("POST",r"^/api/workspaces/temporary/abandon$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:keep|discard)$"),
    ("POST",r"^/api/workspaces/[^/]+/session-history/(?:outline|outlinePreview|window|query|ranked|prune)$"),
    ("POST",r"^/api/workspaces/[^/]+/session-pruning/(?:preview|prune)$"),
    ("GET",r"^/api/workspaces/[^/]+/session-attachment/[^/]+/[^/]+/[0-9]+/[a-f0-9]{64}$"),
    ("GET",r"^/api/workspaces/[^/]+/session-media/[^/]+/[^/]+/[^/]+/[^/]+/[^/]+$"),
    ("DELETE",r"^/api/workspaces/[^/]+$"),
    ("GET",r"^/api/panel-extensions/[^/]+/panel$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/(?:websearch-settings|image-settings|subagent-depth)$"),
    ("GET PATCH",r"^/api/workspaces/[^/]+/plugin-controls$"),
    ("POST DELETE",r"^/api/workspaces/[^/]+/plugin-sources$"),
    ("GET",r"^/api/workspaces/[^/]+/integrations$"),
    ("GET",r"^/api/workspaces/[^/]+/integrations/[^/]+/(?:hosts|binding)$"),
    ("POST",r"^/api/workspaces/[^/]+/integrations/[^/]+/(?:install|attach|detach|install-host)$"),
    ("GET POST",r"^/api/sidecars$"),
    ("GET",r"^/api/speech/capabilities$"),
    // The live voice WebSocket of a saved server's session, relayed by its paired host.
    ("GET",r"^/api/speech/conversation/live$"),
    ("POST",r"^/api/speech/(?:transcribe|synthesize/stream)$"),
    ("POST",r"^/api/previews$"),
    ("DELETE",r"^/api/previews/[^/]+$"),
    ("GET",r"^/api/usage/[^/]+$"),
    ("PUT DELETE",r"^/api/sidecars/[^/]+$"),
    ("PUT DELETE",r"^/api/native-browser/holds/[0-9a-fA-F-]{36}$"),
    ("GET POST",r"^/api/native-browser/holds/[0-9a-fA-F-]{36}/channel$"),
    ("GET",r"^/api/workspaces/[^/]+/service-usage(?:/(?:owner|cache))?$"),
].into_iter().map(|(method,path)|(method,Regex::new(path).unwrap())).collect()
});

pub(crate) fn in_catalog(method: &Method, path: &str) -> bool {
    let effective = if *method == Method::HEAD { "GET" } else { method.as_str() };
    CATALOG.iter().any(|(methods, pat)| methods.split(' ').any(|m| m == effective) && pat.is_match(path))
}

/// Marker inserted on requests authenticated as a paired CodeNomad server (`server: true`).
#[derive(Clone, Copy)]
pub(crate) struct ServerAdmin;

/// Host administration routes admitted for a paired CodeNomad server (`server: true`) while
/// remaining host-only for paired browsers.
pub(crate) fn is_server_admin_route(method: &Method, path: &str) -> bool {
    let effective = if *method == Method::HEAD { "GET" } else { method.as_str() };
    match (effective, path) {
        ("GET", "/api/opencode/logs")
        | ("GET", "/api/remote-control/devices")
        | ("POST", "/api/remote-control/pairings")
        | ("PUT", "/api/remote-control/previews")
        | ("GET" | "POST", "/api/server/update")
        | ("POST", "/api/server/restart") => true,
        ("DELETE" | "PATCH", p) => p
            .strip_prefix("/api/remote-control/devices/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && uuid::Uuid::parse_str(id).is_ok()),
        _ => false,
    }
}

/// Host-only remote gate matching `packages/server/src/remote-control/gate.ts`'s `isHostOnlyPath`.
fn is_host_only_path(path: &str, method: &Method) -> bool {
    // Paired browsers can clear their device cookie.
    if path == "/api/auth/logout" && *method == Method::POST {
        return false;
    }
    // `REMOTE_MANAGEMENT_READS`: the status is the one management read open to devices.
    if matches!(*method, Method::GET | Method::HEAD) && path == "/api/remote-control/status" {
        return false;
    }
    if matches!(
        path,
        "/login"
            | "/api/auth/login"
            | "/api/auth/token"
            | "/api/auth/password"
            | "/api/auth/logout"
            | "/api/opencode/logs"
            | "/api/server/update"
            | "/api/server/restart"
    ) || (path.starts_with("/api/auth/") && path != "/api/auth/status")
    {
        return true;
    }
    const LOCAL_ONLY_PREFIXES: &[&str] = &[
        "/auth/",
        "/api/backends/",
        "/api/remote-control/",
        "/api/remote-proxy/",
        "/api/remote-servers/",
        "/api/opencode-plugin/",
        "/sidecars/",
        "/previews/",
        "/api/push/",
    ];
    LOCAL_ONLY_PREFIXES.iter().any(|prefix| path.starts_with(prefix) || path == prefix.trim_end_matches('/'))
}

pub(crate) use crate::auth_types::{BrowserDevice, MemoryOptInRequired};

pub(crate) fn direct_sidecars_allowed(app: &Shared, channel: &tls::Channel) -> bool {
    !channel.ingress
        && devices::direct_origin(&channel.origin)
        && app.settings.raw_config_owner("server").is_ok_and(|server| {
            server.get("sidecarsOverDirectHttps").and_then(serde_json::Value::as_bool) == Some(true)
        })
}

/// Per-device preview logout epoch captured at remote middleware admission time so a concurrent
/// `POST /api/auth/logout` between admission and preview creation still fences publication.
#[derive(Clone, Copy)]
pub(crate) struct DeviceAdmission {
    pub id: uuid::Uuid,
    pub logout_epoch: u64,
}

fn reply(code: Status, text: &str) -> Response {
    (code, [(header::CONNECTION, "close")], Json(json!({"error":text}))).into_response()
}
pub(crate) fn is_no_store_account_path(path: &str) -> bool {
    let matches_raw = |p: &str| {
        (p.starts_with("/api/workspaces/") && p.contains("/provider-accounts/"))
            || (p.starts_with("/workspaces/")
                && (p.contains("/instance/api/credential")
                    || (p.contains("/instance/api/integration/") && p.contains("/connect/"))))
    };
    if matches_raw(path) {
        return true;
    }
    percent_encoding::percent_decode_str(path).decode_utf8().ok().is_some_and(|decoded| matches_raw(&decoded))
}
fn status(paired: bool) -> Response {
    Json(if paired {
        json!({"authenticated":true,"username":"codenomad","passwordUserProvided":true})
    } else {
        json!({"authenticated":false,"pairingRequired":true})
    })
    .into_response()
}
fn browser_metadata(h: &HeaderMap) -> bool {
    h.keys().any(|k| {
        let k = k.as_str();
        k == "origin" || k == "referer" || k.starts_with("sec-") || k.starts_with("access-control-request-")
    })
}
/// A paired server's live voice upgrade carries the WebSocket handshake and the voice origin. A
/// browser page's WebSocket can never add `x-codenomad-server-request`, so only those headers are
/// set aside; any other browser metadata still marks a browser.
fn server_metadata(h: &HeaderMap, live_voice_upgrade: bool) -> bool {
    if !live_voice_upgrade {
        return browser_metadata(h);
    }
    h.keys().any(|k| {
        let k = k.as_str();
        k == "referer"
            || (k.starts_with("sec-") && !k.starts_with("sec-websocket-"))
            || k.starts_with("access-control-request-")
    })
}
/// `Vary`, the credentialed CORS grant and the reference's JSON charset (native bodies kept as relayed).
pub(super) fn cors(mut response: Response, origin: Option<HeaderValue>) -> Response {
    let raw = response.extensions().get::<crate::opencode::NativeBody>().is_some();
    let h = response.headers_mut();
    match h.get(header::VARY).and_then(|v| v.to_str().ok()) {
        None => {
            h.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
        Some(existing) if existing.split(',').any(|part| part.trim().eq_ignore_ascii_case("origin")) => {}
        Some(existing) => {
            if let Ok(merged) = HeaderValue::from_str(&format!("{existing}, Origin")) {
                h.insert(header::VARY, merged);
            }
        }
    }
    if let Some(origin) = origin {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        h.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, HeaderValue::from_static("true"));
    }
    if !raw && h.get(header::CONTENT_TYPE).is_some_and(|v| v == "application/json") {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    }
    response
}
fn route_path(uri: &axum::http::Uri) -> Option<String> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains(['\\', ';', '#'])
        || path.as_bytes().iter().enumerate().any(|(i, b)| {
            *b == b'%' && !path.as_bytes().get(i + 1..i + 3).is_some_and(|x| x.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    let mut output = String::new();
    let media_route = path.starts_with("/api/workspaces/") && path[1..].split('/').nth(3) == Some("session-media");
    for (index, segment) in path[1..].split('/').enumerate() {
        let decoded = percent_encoding::percent_decode_str(segment).decode_utf8().ok()?;
        // The instance storage route accepts encoded physical paths as its
        // final key, and rechecks them against an open workspace.
        let storage = index == 3 && path.starts_with("/api/storage/instances/");
        let media_id = media_route && matches!(index, 4 | 5);
        // The capability tail belongs to the upstream path, not to the app router.
        let preview_tail = index >= 2 && path.starts_with("/previews/");
        if decoded == "."
            || decoded == ".."
            || decoded.contains('\0')
            || (!media_id && !preview_tail && decoded.contains([';', '#', '?']))
            || (!storage && !media_id && decoded.contains('/'))
            || (!storage && !media_id && decoded.contains('\\'))
            || (!storage && !media_id && !preview_tail && decoded.contains('%'))
        {
            return None;
        }
        output.push('/');
        // Axum matches static segments literally; never classify an encoded
        // alias as a static security route it won't actually dispatch.
        output.push_str(segment);
    }
    Some(output)
}

pub async fn admit(
    state: State<(Shared, Option<crate::host::ui::RemoteBundle>)>,
    req: Request,
    next: Next,
) -> Response {
    let no_store_account = is_no_store_account_path(req.uri().path());
    let no_store_integrations = crate::integrations::is_integrations_path(req.uri().path());
    let no_store_approval = devices::approval::route_path(req.uri().path());
    let mut response = admit_inner(state, req, next).await;
    if no_store_integrations || no_store_approval || (no_store_account && !response.status().is_success()) {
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
        req.extensions_mut().insert(super::BrowserHoldCaller { local: false });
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

fn strip_authority_headers(headers: &mut HeaderMap, keep_backend_proof: bool) {
    for name in super::AUTHORITY_HEADERS {
        if !keep_backend_proof || name != crate::previews::backend::PROOF {
            headers.remove(name);
        }
    }
}

fn host_matches_origin(origin: &str, host: &str) -> bool {
    let Some(expected) = origin.strip_prefix("https://") else {
        return false;
    };
    if expected.eq_ignore_ascii_case(host) {
        return true;
    }
    let has_port =
        if expected.starts_with('[') { expected.rsplit_once("]:").is_some() } else { expected.contains(':') };
    !has_port && host.strip_suffix(":443").is_some_and(|bare| expected.eq_ignore_ascii_case(bare))
}

fn memory_relay_route(path: &str, method: &Method) -> bool {
    (path == "/api/memory" && *method == Method::POST)
        || (path == "/api/memory/settings" && matches!(*method, Method::GET | Method::HEAD | Method::PUT))
}

fn server_memory_allowed(server_authenticated: bool, paired_server: bool, ingress: bool) -> bool {
    server_authenticated && paired_server && !ingress
}

fn preview_control(path: &str, method: &Method) -> bool {
    let Some((id, route)) = path.strip_prefix("/api/backends/").and_then(|p| p.split_once('/')) else {
        return false;
    };
    crate::previews::backend::id_ok(id)
        && match *method {
            Method::GET => route == "api/meta",
            Method::POST => route == "preview-capabilities",
            Method::DELETE => route
                .strip_prefix("preview-capabilities/")
                .is_some_and(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()),
            _ => false,
        }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod remote_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, files, opencode, settings};
    use axum::{Extension, middleware::from_fn_with_state, routing::any};
    use std::{path::PathBuf, sync::Arc, time::Duration};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, handshake::derive_accept_key};
    use tokio_util::sync::CancellationToken;

    fn admitted(method: &str, path: &str) -> bool {
        let effective = if method == "HEAD" { "GET" } else { method };
        CATALOG.iter().any(|(methods, pat)| methods.split(' ').any(|m| m == effective) && pat.is_match(path))
    }

    #[test]
    fn remote_catalog_admits_opencode_service_and_update_but_not_logs() {
        assert!(admitted("GET", "/api/opencode/update"));
        assert!(admitted("POST", "/api/opencode/update"));
        assert!(admitted("POST", "/api/opencode/service"));
        assert!(!admitted("GET", "/api/opencode/service"));
        assert!(!admitted("GET", "/api/opencode/logs"));
        assert!(!admitted("POST", "/api/opencode/logs"));
    }

    #[test]
    fn remote_catalog_admits_mission_admission_get_and_head_only() {
        let m = "/api/workspaces/ws-1/missions";
        assert!(admitted("GET", "/api/missions/playbooks") && admitted("GET", "/api/missions/v3/playbooks"));
        assert!(admitted("HEAD", &format!("{m}/msn_abc123/admission")));
        for p in ["/msn_abc123/admission", "/legacy-1/admission", "/msn_abc123/content", "/v3", "/v3/msn_abc123"] {
            assert!(admitted("GET", &format!("{m}{p}")));
        }
        assert!(["", "/msn_abc123", "/msn_abc123/tasks"].iter().all(|p| !admitted("GET", &format!("{m}{p}"))));
        assert!(!admitted("POST", &format!("{m}/msn_abc123/admission")));
        assert!(!admitted("GET", &format!("{m}/msn_abc123/admission/extra")));
        assert!(admitted("POST", &format!("{m}/v3")) && admitted("PATCH", &format!("{m}/v3/msn_abc123")));
        assert!(admitted("DELETE", &format!("{m}/v3/msn_abc123")));
        assert!(admitted("POST", &format!("{m}/v3/msn_abc123/control")));
    }

    #[test]
    fn remote_catalog_limits_mission_calendar_controls_to_pause_and_resume_posts() {
        let calendars = "/api/workspaces/ws-1/missions/calendars";
        for id in ["cal_Ab-12", "msn_abc123", "a-b", &"x".repeat(100)] {
            for action in ["pause", "resume"] {
                let path = format!("{calendars}/{id}/{action}");
                assert!(in_catalog(&Method::POST, &path), "POST {path}");
                for method in [Method::GET, Method::HEAD, Method::PUT, Method::PATCH, Method::DELETE] {
                    assert!(!in_catalog(&method, &path), "{method} {path}");
                }
            }
        }
        for tail in ["", "/cal_1", "/cal_1/run", "/cal_1/pause/", "/cal_1/resume/extra", "/ab/pause", "/a.b/resume"] {
            assert!(!in_catalog(&Method::POST, &format!("{calendars}{tail}")), "POST {calendars}{tail}");
        }
        assert!(!in_catalog(&Method::POST, &format!("{calendars}/{}/pause", "x".repeat(101))));
        for method in [Method::PUT, Method::DELETE] {
            assert!(!in_catalog(&method, &format!("{calendars}/cal_1")));
        }
    }

    #[test]
    fn remote_catalog_admits_only_post_with_a_full_amend_head() {
        let route = "/api/workspaces/ws-1/worktrees/root/git-commit-amend";
        for size in [40, 64] {
            let path = format!("{route}/{}", "a".repeat(size));
            assert!(admitted("POST", &path));
            assert!(!admitted("GET", &path));
        }
        assert!(!admitted("POST", route));
        assert!(!admitted("POST", &format!("{route}/HEAD")));
        assert!(!admitted("POST", &format!("{route}/{}/extra", "a".repeat(40))));
    }

    #[test]
    fn remote_catalog_admits_raw_file_content_routes() {
        assert!(admitted("GET", "/api/filesystem/files/content"));
        assert!(admitted("GET", "/api/workspaces/ws-1/files/content"));
        assert!(admitted("PUT", "/api/workspaces/ws-1/files/content"));
        assert!(!admitted("POST", "/api/filesystem/files/content"));
        assert!(!admitted("DELETE", "/api/workspaces/ws-1/files/content"));
    }

    #[tokio::test]
    async fn multi_origin_pairing_binds_cookie_to_selected_origin_and_refuses_foreign_host_or_origin() {
        let dir = crate::shared::test_dir("multi-origin-remote");
        let first = "https://192.168.1.20:9898";
        let second = "https://10.0.0.5:9898";
        let origins = vec![first.to_owned(), second.to_owned(), "https://127.0.0.1:9898".to_owned()];
        let devices = devices::open_for_test(&dir, first.to_owned(), origins.clone());
        let auth = auth::Auth::new(auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let page = axum::Router::new().route(
            "/",
            any(|mut request: Request| async move {
                let Some(key) = request.headers().get(header::SEC_WEBSOCKET_KEY) else {
                    return "docs sidecar".into_response();
                };
                let accept = derive_accept_key(key.as_bytes());
                let upgrade = hyper::upgrade::on(&mut request);
                tokio::spawn(async move {
                    if let Ok(stream) = upgrade.await {
                        let mut stream = hyper_util::rt::TokioIo::new(stream);
                        let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
                    }
                });
                (
                    Status::SWITCHING_PROTOCOLS,
                    [
                        (header::CONNECTION, "upgrade"),
                        (header::UPGRADE, "websocket"),
                        (header::SEC_WEBSOCKET_ACCEPT, accept.as_str()),
                    ],
                )
                    .into_response()
            }),
        );
        let target_server = tokio::spawn(async move { axum::serve(target, page).await.unwrap() });
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        std::fs::write(
            &settings.location.config,
            format!("server:\n  sidecars:\n    - {{ id: docs, name: Docs, kind: port, port: {target_port}, insecure: true }}\n"),
        )
        .unwrap();
        let native = opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            serde_json::Value::Null,
            native,
            PathBuf::new(),
            Some(devices),
            files::watch::Watches::new(tx),
        ));

        // 1. Local status lists both non-loopback directOrigins and excludes loopback.
        let status = devices::status(State(app.clone()), None).await.0;
        assert_eq!(status["directOrigins"], json!([first, second]));

        // 2. Local pairing link issued for the second origin targets that exact origin.
        let issued =
            devices::issue(State(app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{second}"}}"#))).await;
        assert_eq!(issued.status(), Status::OK);
        let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
        let link: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let url = link["url"].as_str().unwrap();
        let code = url.strip_prefix(&format!("{second}/remote-pair#")).expect(url);

        // 3. Spin up the real `admit` + `auth::remote_routes` stack over a loopback socket.
        let channel = tls::Channel {
            origin: first.to_owned(),
            origins: Arc::from(origins),
            ingress: false,
            socket: CancellationToken::new(),
            principal: Arc::new(std::sync::Mutex::new(None)),
        };
        let router = auth::remote_routes()
            .merge(crate::meta::routes())
            .merge(crate::sidecars::proxy::routes(Arc::new(crate::host::ui::Source::Absent)))
            .layer(from_fn_with_state((app.clone(), None), admit))
            .layer(Extension(channel))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        // Unknown Host -> 421 Misdirected Request.
        let rogue = client
            .get(format!("{base}/api/auth/status"))
            .header(header::HOST, "evil.invalid:9898")
            .send()
            .await
            .unwrap();
        assert_eq!(rogue.status(), Status::MISDIRECTED_REQUEST);

        // Foreign Origin on the second Host -> 403 Cross-origin request rejected.
        let cross = client
            .post(format!("{base}/api/remote-control/pair"))
            .header(header::HOST, "10.0.0.5:9898")
            .header(header::ORIGIN, first)
            .json(&json!({"code": code}))
            .send()
            .await
            .unwrap();
        assert_eq!(cross.status(), Status::FORBIDDEN);

        // Exchanging the code issued for `second` on `first` fails (401).
        let wrong_iface = client
            .post(format!("{base}/api/remote-control/pair"))
            .header(header::HOST, "192.168.1.20:9898")
            .header(header::ORIGIN, first)
            .json(&json!({"code": code}))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_iface.status(), Status::UNAUTHORIZED);

        // Exchanging on `second` succeeds and binds the device cookie to `second`.
        let paired = client
            .post(format!("{base}/api/remote-control/pair"))
            .header(header::HOST, "10.0.0.5:9898")
            .header(header::ORIGIN, second)
            .json(&json!({"code": code}))
            .send()
            .await
            .unwrap();
        assert_eq!(paired.status(), Status::OK);
        let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
        let pair_body: serde_json::Value = paired.json().await.unwrap();
        let device = pair_body["device"]["id"].as_str().unwrap().to_owned();

        // Cookie authenticates on `second`...
        let ok_status: serde_json::Value = client
            .get(format!("{base}/api/auth/status"))
            .header(header::HOST, "10.0.0.5:9898")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ok_status["authenticated"], true);

        // ...but is rejected on `first`!
        let rejected_status: serde_json::Value = client
            .get(format!("{base}/api/auth/status"))
            .header(header::HOST, "192.168.1.20:9898")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(rejected_status["authenticated"], false);

        let get = |path| client.get(format!("{base}{path}")).header(header::HOST, "10.0.0.5:9898");
        let sidecar = || get("/sidecars/docs/").header(header::COOKIE, &cookie);
        let allows_sidecars = || async {
            get("/api/meta")
                .header(header::COOKIE, &cookie)
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap()["sidecarsAllowed"]
                .as_bool()
                .unwrap()
        };
        assert!(!allows_sidecars().await);
        assert_eq!(sidecar().send().await.unwrap().status(), Status::NOT_FOUND);
        let path = &app.settings.location.config;
        let off = std::fs::read_to_string(path).unwrap();
        std::fs::write(path, format!("{off}  sidecarsOverDirectHttps: true\n")).unwrap();
        assert!(allows_sidecars().await);
        assert_eq!(sidecar().send().await.unwrap().text().await.unwrap(), "docs sidecar");
        assert_eq!(get("/sidecars/docs/").send().await.unwrap().status(), Status::NOT_FOUND);
        assert_eq!(sidecar().header(header::ORIGIN, first).send().await.unwrap().status(), Status::FORBIDDEN);
        assert_eq!(
            sidecar().header("x-codenomad-server-request", "1").send().await.unwrap().status(),
            Status::NOT_FOUND
        );
        let websocket = |origin: Option<&'static str>| {
            let mut request = format!("ws://{addr}/sidecars/docs/").into_client_request().unwrap();
            request.headers_mut().insert(header::HOST, HeaderValue::from_static("10.0.0.5:9898"));
            request.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
            if let Some(origin) = origin {
                request.headers_mut().insert(header::ORIGIN, HeaderValue::from_static(origin));
            }
            tokio_tungstenite::connect_async(request)
        };
        assert!(websocket(None).await.is_err());
        assert!(matches!(
            websocket(Some(first)).await,
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == Status::FORBIDDEN
        ));
        let (mut socket, reply) = websocket(Some(second)).await.unwrap();
        assert_eq!(reply.status(), Status::SWITCHING_PROTOCOLS);
        std::fs::write(path, off).unwrap();
        assert!(!allows_sidecars().await);
        assert_eq!(sidecar().send().await.unwrap().status(), Status::NOT_FOUND);
        assert!(matches!(
            websocket(Some(second)).await,
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == Status::NOT_FOUND
        ));

        assert_eq!(devices::revoke(State(app.clone()), axum::extract::Path(device)).await.status(), Status::NO_CONTENT);
        assert!(tokio::time::timeout(Duration::from_secs(2), socket.next()).await.is_ok());
        server.abort();
        target_server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_header_matching_normalizes_case_and_default_https_port() {
        assert!(host_matches_origin("https://example.com", "example.com"));
        assert!(host_matches_origin("https://example.com", "EXAMPLE.COM"));
        assert!(host_matches_origin("https://example.com", "example.com:443"));
        assert!(host_matches_origin("https://example.com", "EXAMPLE.COM:443"));
        assert!(host_matches_origin("https://[::1]", "[::1]:443"));
        assert!(host_matches_origin("https://[2001:db8::1]", "[2001:DB8::1]:443"));
        assert!(host_matches_origin("https://example.com:8443", "EXAMPLE.COM:8443"));
        assert!(!host_matches_origin("https://example.com:8443", "example.com:8443:443"));
        assert!(!host_matches_origin("https://example.com:8443", "example.com"));
        assert!(!host_matches_origin("https://example.com", "example.com:8443"));
        assert!(!host_matches_origin("https://example.com", "other.example:443"));
    }

    #[test]
    fn server_admin_routes_stay_host_only_for_browsers_and_exclude_tunnel_controls() {
        let valid_device = "/api/remote-control/devices/00000000-0000-0000-0000-000000000001";
        for (method, path) in [
            (Method::GET, "/api/opencode/logs"),
            (Method::GET, "/api/remote-control/devices"),
            (Method::DELETE, valid_device),
            (Method::PATCH, valid_device),
            (Method::POST, "/api/remote-control/pairings"),
            (Method::PUT, "/api/remote-control/previews"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
            (Method::POST, "/api/server/restart"),
        ] {
            assert!(is_server_admin_route(&method, path), "{method} {path} should be server-admin");
            assert!(is_host_only_path(path, &method), "{method} {path} must remain host-only for browsers");
            assert!(!in_catalog(&method, path), "{method} {path} must not be in general catalog");
        }
        for (method, path) in [
            (Method::POST, "/api/remote-control/start"),
            (Method::POST, "/api/remote-control/stop"),
            (Method::PUT, "/api/remote-control/direct"),
            (Method::DELETE, "/api/remote-control/devices/not-a-uuid"),
            (Method::GET, "/api/servers"),
            (Method::GET, "/api/server/restart"),
        ] {
            assert!(!is_server_admin_route(&method, path), "{method} {path} must not be server-admin");
        }
    }

    #[tokio::test]
    async fn server_admin_middleware_admits_paired_server_and_blocks_paired_browser() {
        use axum::{Extension, extract::State, middleware::from_fn_with_state};
        use std::{path::PathBuf, sync::Arc};
        use tokio_util::sync::CancellationToken;

        let dir = crate::shared::test_dir("server-admin-e2e");
        let origin = "https://10.0.0.9:9898";
        let origins = vec![origin.to_owned()];
        let devices = devices::open_for_test(&dir, origin.to_owned(), origins.clone());
        let auth_svc = auth::Auth::new(auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        let app = Arc::new(crate::App::new(
            auth_svc,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            serde_json::Value::Null,
            native,
            PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
        ));

        let issue_code = |app: Arc<crate::App>| async move {
            let issued =
                devices::issue(State(app), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#))).await;
            assert_eq!(issued.status(), Status::OK);
            let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
            let link: serde_json::Value = serde_json::from_slice(&body).unwrap();
            link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned()
        };

        let make_router = |app: Arc<crate::App>| {
            let channel = tls::Channel {
                origin: origin.to_owned(),
                origins: Arc::from(vec![origin.to_owned()]),
                ingress: false,
                socket: CancellationToken::new(),
                principal: Arc::new(std::sync::Mutex::new(None)),
            };
            auth::routes()
                .merge(auth::remote_routes())
                .merge(crate::host::upgrade::routes(CancellationToken::new()))
                .layer(from_fn_with_state((app.clone(), None), admit))
                .layer(Extension(channel))
                .with_state(app)
        };

        let srv_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let srv_addr = srv_listener.local_addr().unwrap();
        let srv_task = tokio::spawn(axum::serve(srv_listener, make_router(app.clone())).into_future());

        let brw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let brw_addr = brw_listener.local_addr().unwrap();
        let brw_task = tokio::spawn(axum::serve(brw_listener, make_router(app.clone())).into_future());

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let srv_base = format!("http://{srv_addr}");
        let brw_base = format!("http://{brw_addr}");

        // 1. Pair a server device via /api/remote-control/server-pair.
        let srv_code = issue_code(app.clone()).await;
        let srv_pair = client
            .post(format!("{srv_base}/api/remote-control/server-pair"))
            .header(header::HOST, "10.0.0.9:9898")
            .header("x-codenomad-server-pairing", "1")
            .json(&json!({"code": srv_code, "hostName": "desktop-pc"}))
            .send()
            .await
            .unwrap();
        assert_eq!(srv_pair.status(), Status::OK);
        let srv_body: serde_json::Value = srv_pair.json().await.unwrap();
        let srv_cookie = format!("{}={}", auth::devices::COOKIE, srv_body["credential"].as_str().unwrap());

        // 2. Pair a browser device via /api/remote-control/pair.
        let brw_code = issue_code(app.clone()).await;
        let brw_pair = client
            .post(format!("{brw_base}/api/remote-control/pair"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::ORIGIN, origin)
            .json(&json!({"code": brw_code}))
            .send()
            .await
            .unwrap();
        assert_eq!(brw_pair.status(), Status::OK);
        let brw_cookie = brw_pair.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

        // 3. Paired server gets ServerAdmin access (manageable=true, tunnelManageable=false, devices, update).
        let srv_status: serde_json::Value = client
            .get(format!("{srv_base}/api/remote-control/status"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(srv_status["manageable"], true);
        assert_eq!(srv_status["tunnelManageable"], false);

        let srv_devices = client
            .get(format!("{srv_base}/api/remote-control/devices"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_devices.status(), Status::OK);
        let srv_devices_json: serde_json::Value = srv_devices.json().await.unwrap();
        assert_eq!(srv_devices_json["devices"].as_array().unwrap().len(), 2);

        let srv_update = client
            .get(format!("{srv_base}/api/server/update"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_update.status(), Status::OK);

        // Tunnel start remains strictly blocked even for ServerAdmin.
        let srv_start = client
            .post(format!("{srv_base}/api/remote-control/start"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &srv_cookie)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(srv_start.status(), Status::NOT_FOUND);

        // 4. Paired browser is strictly blocked from ServerAdmin even if it spoofs the server header.
        let brw_status: serde_json::Value = client
            .get(format!("{brw_base}/api/remote-control/status"))
            .header(header::HOST, "10.0.0.9:9898")
            .header(header::COOKIE, &brw_cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(brw_status["manageable"], false);

        for (method, path) in [
            (Method::GET, "/api/remote-control/devices"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
            (Method::POST, "/api/server/restart"),
            (Method::GET, "/api/opencode/logs"),
        ] {
            let denied = client
                .request(method.clone(), format!("{brw_base}{path}"))
                .header(header::HOST, "10.0.0.9:9898")
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, &brw_cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(denied.status(), Status::NOT_FOUND, "browser must be denied {method} {path}");

            let spoofed = client
                .request(method.clone(), format!("{brw_base}{path}"))
                .header(header::HOST, "10.0.0.9:9898")
                .header(header::COOKIE, &brw_cookie)
                .header("x-codenomad-server-request", "1")
                .send()
                .await
                .unwrap();
            assert_eq!(spoofed.status(), Status::NOT_FOUND, "spoofed browser must be denied {method} {path}");
        }

        srv_task.abort();
        brw_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
