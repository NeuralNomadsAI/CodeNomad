//! Remote request policy predicates, path normalization, authority header stripping, and CORS.
use crate::{Shared, auth::devices, auth::tls};
use axum::{
    Json,
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

pub(crate) fn direct_sidecars_allowed(app: &Shared, channel: &tls::Channel) -> bool {
    !channel.ingress
        && devices::direct_origin(&channel.origin)
        && app.settings.raw_config_owner("server").is_ok_and(|server| {
            server.get("sidecarsOverDirectHttps").and_then(serde_json::Value::as_bool) == Some(true)
        })
}

pub(super) fn reply(code: Status, text: &str) -> Response {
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

pub(super) fn status(paired: bool) -> Response {
    Json(if paired {
        json!({"authenticated":true,"username":"codenomad","passwordUserProvided":true})
    } else {
        json!({"authenticated":false,"pairingRequired":true})
    })
    .into_response()
}

pub(super) fn browser_metadata(h: &HeaderMap) -> bool {
    h.keys().any(|k| {
        let k = k.as_str();
        k == "origin" || k == "referer" || k.starts_with("sec-") || k.starts_with("access-control-request-")
    })
}

/// A paired server's live voice upgrade carries the WebSocket handshake and the voice origin. A
/// browser page's WebSocket can never add `x-codenomad-server-request`, so only those headers are
/// set aside; any other browser metadata still marks a browser.
pub(super) fn server_metadata(h: &HeaderMap, live_voice_upgrade: bool) -> bool {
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
pub(in crate::auth) fn cors(mut response: Response, origin: Option<HeaderValue>) -> Response {
    let raw = response.extensions().get::<crate::opencode::NativeBody>().is_some();
    let h = response.headers_mut();
    match h.get(header::VARY).and_then(|v| v.to_str().ok()) {
        None => {
            h.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
        Some(existing)
            if existing.split(',').any(|part| {
                let token = part.trim();
                token == "*" || token.eq_ignore_ascii_case("origin")
            }) => {}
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

pub(super) fn route_path(uri: &axum::http::Uri) -> Option<String> {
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

pub(super) fn strip_authority_headers(headers: &mut HeaderMap, keep_backend_proof: bool) {
    for name in crate::auth::AUTHORITY_HEADERS {
        if !keep_backend_proof || name != crate::previews::backend::PROOF {
            headers.remove(name);
        }
    }
}

pub(super) fn host_matches_origin(origin: &str, host: &str) -> bool {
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

pub(super) fn memory_relay_route(path: &str, method: &Method) -> bool {
    (path == "/api/memory" && *method == Method::POST)
        || (path == "/api/memory/settings" && matches!(*method, Method::GET | Method::HEAD | Method::PUT))
}

pub(super) fn server_memory_allowed(server_authenticated: bool, paired_server: bool, ingress: bool) -> bool {
    server_authenticated && paired_server && !ingress
}

pub(super) fn preview_control(path: &str, method: &Method) -> bool {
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
