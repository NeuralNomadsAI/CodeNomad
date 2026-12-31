//! Route allowlist, header/location validation, and schedule-carrier mutation checks.
use std::{borrow::Cow, collections::HashMap, path::PathBuf, sync::LazyLock};

use axum::{
    http::{Method, StatusCode as Status, header},
    response::Response,
};
use percent_encoding::percent_decode_str;
#[cfg(test)]
use regex::Regex;
use regex::RegexSet;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

use crate::{Error, error};

// The reference gate is separate from forwarding: allowlisted features whose
// workspace ownership checks aren't ported fail closed.
static ALLOWED: LazyLock<HashMap<&'static str, RegexSet>> = LazyLock::new(|| {
    let mut grouped: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
    for line in include_str!("../opencode/allowlist.txt").lines() {
        let (method, pattern) = line.split_once(' ').unwrap();
        grouped.entry(method).or_default().push(pattern);
    }
    grouped.into_iter().map(|(method, patterns)| (method, RegexSet::new(patterns).unwrap())).collect()
});

pub(super) fn is_allowed(method: &str, route: &str) -> bool {
    ALLOWED.get(method).is_some_and(|set| set.is_match(route))
}

fn decode(value: &str) -> Option<String> {
    percent_decode_str(value).decode_utf8().ok().map(|s| s.into_owned())
}

fn decode_once(value: &str) -> Option<Option<String>> {
    match percent_decode_str(value).decode_utf8().ok()? {
        Cow::Borrowed(_) => Some(None),
        Cow::Owned(next) => Some(Some(next)),
    }
}

fn is_forbidden_segment(segment: &str) -> bool {
    segment == "." || segment == ".." || segment.contains(['/', '\\', '\0'])
}

fn decode_strict_segment<'a>(segment: &'a str) -> Option<Cow<'a, str>> {
    if !segment.contains('%') {
        return (!is_forbidden_segment(segment)).then_some(Cow::Borrowed(segment));
    }
    let mut decoded = Cow::Borrowed(segment);
    for _ in 0..3 {
        let Some(next) = decode_once(&decoded)? else {
            return (!is_forbidden_segment(&decoded)).then_some(decoded);
        };
        let same = next == decoded;
        if is_forbidden_segment(&next) {
            return None;
        }
        decoded = Cow::Owned(next);
        if same || !decoded.contains('%') {
            return Some(decoded);
        }
    }
    Some(decoded)
}

pub(super) fn split_five(rest: &str) -> Option<[&str; 5]> {
    let mut parts = rest.split('/');
    let out = [parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?];
    parts.next().is_none().then_some(out)
}

pub(super) fn valid_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && (name.len() <= 256 || name.encode_utf16().count() <= 256)
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && !name.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

fn decode_mcp_server_segment(raw_segment: &str) -> Option<String> {
    if raw_segment.contains(['/', '\\']) {
        return None;
    }
    let decoded = decode(raw_segment)?;
    if !valid_mcp_server_name(&decoded) {
        return None;
    }
    if decoded.contains('%') {
        let mut check = Cow::Borrowed(decoded.as_str());
        for _ in 0..2 {
            let Some(next) = decode_once(&check)? else { break };
            if next != check
                && (next.contains(['/', '\\', '\0'])
                    || next.chars().any(char::is_control)
                    || next.split('/').any(|part| part.is_empty() || part == "." || part == ".."))
            {
                return None;
            }
            if next == check || !next.contains('%') {
                break;
            }
            check = Cow::Owned(next);
        }
    }
    Some(decoded)
}

pub(super) fn valid_mcp_route_segment(seg: &str) -> bool {
    !seg.contains('/') && decode_mcp_server_segment(seg).is_some()
}

fn safe_route_impl(value: &str, with_segments: bool) -> Option<(String, Vec<String>)> {
    if value.contains('\\') {
        return None;
    }
    let trimmed = if value.len() > 1 { value.strip_suffix('/').unwrap_or(value) } else { value };
    if let Some(rest) = trimmed.strip_prefix('/')
        && let Some(raw_segs) = split_five(rest)
        && let (Some(s0), Some(s1), Some(s2), Some(s4)) = (
            decode_strict_segment(raw_segs[0]),
            decode_strict_segment(raw_segs[1]),
            decode_strict_segment(raw_segs[2]),
            decode_strict_segment(raw_segs[4]),
        )
        && s0 == "api"
        && s1 == "experimental"
        && s2 == "mcp"
        && matches!(s4.as_ref(), "connect" | "disconnect")
    {
        let server = decode_mcp_server_segment(raw_segs[3])?;
        let normalized = format!("/api/experimental/mcp/{}/{s4}", server.replace('/', "%2F"));
        let segments = if with_segments {
            vec![s0.into_owned(), s1.into_owned(), s2.into_owned(), server, s4.into_owned()]
        } else {
            Vec::new()
        };
        return Some((normalized, segments));
    }
    for segment in value.split('/') {
        let _ = decode_strict_segment(segment)?;
    }
    let decoded = if value.contains('%') { decode(value)? } else { value.to_owned() };
    let segments = if with_segments {
        let normalized = if decoded.len() > 1 { decoded.strip_suffix('/').unwrap_or(&decoded) } else { &decoded };
        normalized.trim_start_matches('/').split('/').map(str::to_owned).collect()
    } else {
        Vec::new()
    };
    Some((decoded, segments))
}

pub(super) fn safe_route_with_segments(value: &str) -> Option<(String, Vec<String>)> {
    safe_route_impl(value, true)
}

pub(super) fn safe_route(value: &str) -> Option<String> {
    safe_route_impl(value, false).map(|(route, _)| route)
}

pub(super) fn valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && !seg.contains('/')
        && (seg.len() <= 256 || seg.encode_utf16().count() <= 256)
        && !seg.chars().any(|c| c.is_ascii_control())
}

pub(super) fn is_credential_mutation(route: &str, method: &Method) -> bool {
    let Some(rest) = route.strip_prefix("/api/credential/") else {
        return false;
    };
    match *method {
        Method::PATCH | Method::DELETE => valid_segment(rest),
        Method::POST => rest.strip_suffix("/activate").is_some_and(valid_segment),
        _ => false,
    }
}

pub(super) fn is_integration_connect_mutation(route: &str, method: &Method) -> bool {
    let Some(rest) = route.strip_prefix("/api/integration/") else {
        return false;
    };
    let Some((integration_id, tail)) = rest.split_once("/connect/") else {
        return false;
    };
    if !valid_segment(integration_id) {
        return false;
    }
    match *method {
        Method::POST => {
            matches!(tail, "key" | "oauth" | "command" | "external")
                || tail.strip_prefix("oauth/").and_then(|s| s.strip_suffix("/complete")).is_some_and(valid_segment)
        }
        Method::DELETE => {
            tail.strip_prefix("oauth/").or_else(|| tail.strip_prefix("command/")).is_some_and(valid_segment)
        }
        _ => false,
    }
}

pub(super) fn is_account_mutation(route: &str, method: &Method) -> bool {
    is_credential_mutation(route, method) || is_integration_connect_mutation(route, method)
}

pub(super) fn is_mcp_toggle(route: &str, method: &Method) -> bool {
    *method == Method::POST
        && route
            .strip_prefix("/api/experimental/mcp/")
            .and_then(|rest| rest.strip_suffix("/connect").or_else(|| rest.strip_suffix("/disconnect")))
            .is_some_and(valid_mcp_route_segment)
}

pub(super) fn is_plugin_package_action(route: &str, method: &Method) -> bool {
    *method == Method::POST && matches!(route, "/api/plugin/check" | "/api/plugin/update")
}

pub(super) fn is_workspace_location_mutation(route: &str, method: &Method) -> bool {
    is_mcp_toggle(route, method) || is_plugin_package_action(route, method)
}

/// `/api/session/{id}`: the conversation's own row.
pub(super) fn is_session_row(route: &str) -> bool {
    route.strip_prefix("/api/session/").is_some_and(|rest| !rest.contains('/'))
}

/// Whether a request on a conversation's row changes nothing but that row: a deletion, a rename or
/// an archive. It writes nothing in the folder, so it proves that folder as a read does, without Git.
/// A `PATCH` naming anything else changes what the conversation may run and keeps the write proof.
pub(super) fn changes_only_the_row(method: &Method, body: &[u8]) -> bool {
    match *method {
        Method::DELETE => true,
        Method::PATCH => serde_json::from_slice::<serde_json::Map<String, Value>>(body).is_ok_and(|fields| {
            !fields.is_empty() && fields.keys().all(|key| matches!(key.as_str(), "title" | "archived"))
        }),
        _ => false,
    }
}

pub(super) fn is_background_shell_route(route: &str, method: &Method) -> bool {
    match *method {
        Method::GET => {
            route == "/api/shell"
                || route
                    .strip_prefix("/api/shell/")
                    .is_some_and(|rest| valid_segment(rest) || rest.strip_suffix("/output").is_some_and(valid_segment))
        }
        Method::DELETE => route.strip_prefix("/api/shell/").is_some_and(valid_segment),
        _ => false,
    }
}

pub(super) fn is_account_no_store_route(route: &str, method: &Method) -> bool {
    is_account_mutation(route, method)
        || (*method == Method::GET
            && route.strip_prefix("/api/integration/").and_then(|r| r.split_once("/connect/")).is_some_and(
                |(id, tail)| {
                    valid_segment(id)
                        && tail
                            .strip_prefix("oauth/")
                            .or_else(|| tail.strip_prefix("command/"))
                            .is_some_and(valid_segment)
                },
            ))
}

pub(super) fn guarded(route: &str, method: &Method) -> bool {
    let session_segment = route
        .strip_prefix("/api/session/")
        .or_else(|| route.strip_prefix("/api/experimental/session/"))
        .and_then(|rest| rest.split('/').next());
    if is_background_shell_route(route, method) {
        return true;
    }
    if *method == Method::GET {
        if session_segment
            .is_some_and(|seg| seg.is_empty() || seg == "global" || (seg == "active" && route != "/api/session/active"))
        {
            return false;
        }
        return !route.starts_with("/api/fs/") && !route.starts_with("/api/pty") && !route.starts_with("/api/shell");
    }
    if is_account_mutation(route, method) || is_workspace_location_mutation(route, method) {
        return true;
    }
    if session_segment.is_some_and(|seg| matches!(seg, "" | "active" | "global")) {
        return false;
    }
    (*method == Method::POST && route == "/api/session")
        || (*method == Method::POST
            && route.starts_with("/api/session/")
            && [
                "/prompt",
                "/command",
                "/shell",
                "/agent",
                "/model",
                "/fork",
                "/background",
                "/compact",
                "/revert/stage",
                "/generate",
            ]
            .iter()
            .any(|suffix| route.ends_with(suffix)))
        || (*method == Method::POST
            && route
                .strip_prefix("/api/experimental/session/")
                .and_then(|r| r.strip_suffix("/wait"))
                .is_some_and(|r| !r.contains('/')))
        || (matches!(*method, Method::PATCH | Method::DELETE)
            && route.strip_prefix("/api/session/").is_some_and(|r| !r.contains('/')))
        || (matches!(*method, Method::PATCH | Method::DELETE)
            && route.strip_prefix("/api/session/").and_then(|r| r.split_once("/inbox/")).is_some_and(|(sid, item)| {
                !sid.is_empty() && !sid.contains('/') && !item.is_empty() && !item.contains('/')
            }))
        || (*method == Method::DELETE
            && route
                .strip_prefix("/api/session/")
                .and_then(|r| r.strip_suffix("/revert"))
                .is_some_and(|r| !r.contains('/')))
        || is_instruction_entry(route, method)
}

pub(super) fn is_instruction_entry(route: &str, method: &Method) -> bool {
    matches!(*method, Method::PUT | Method::DELETE)
        && route
            .strip_prefix("/api/experimental/session/")
            .and_then(|r| r.split_once("/instructions/entries/"))
            .is_some_and(|(session, key)| {
                !session.is_empty() && !session.contains('/') && !key.is_empty() && !key.contains('/')
            })
}

pub(super) fn same_directory(scope: &std::path::Path, anchor: &std::path::Path, native: &str, supplied: &str) -> bool {
    native == supplied
        || crate::fs_util::paths::canonical_for(scope, anchor, native)
            .zip(crate::fs_util::paths::canonical_for(scope, anchor, supplied))
            .is_some_and(|(a, b)| a == b)
}

/// [`same_directory`] off the runtime thread; equal text needs no disk.
pub(super) async fn same_directory_off_thread(
    scope: &std::path::Path,
    anchor: &std::path::Path,
    native: &str,
    supplied: &str,
) -> bool {
    if native == supplied {
        return true;
    }
    let (scope, anchor) = (scope.to_owned(), anchor.to_owned());
    let (native, supplied) = (native.to_owned(), supplied.to_owned());
    tokio::task::spawn_blocking(move || same_directory(&scope, &anchor, &native, &supplied)).await.unwrap_or(false)
}

pub(super) fn foreign() -> Error {
    error(Status::FORBIDDEN, "Location does not belong to workspace")
}

pub(super) use crate::opencode_wire::carrier_denied;
pub(crate) use crate::opencode_wire::{check_ordinary_session, is_carrier_session, schedule_input};
pub(super) fn same_target(initial: &Value, current: &Value) -> bool {
    ["id", "location", "projectID", "parentID", "fork"].iter().all(|key| current[*key] == initial[*key])
        && current["time"]["created"] == initial["time"]["created"]
}
pub(crate) use crate::opencode::verify_ordinary_session_before;

/// The native status and the cache headers a relayed body keeps.
pub(super) fn relayed(response: &reqwest::Response) -> axum::http::response::Builder {
    ["content-type", "cache-control", "etag", "last-modified", "vary"].into_iter().fold(
        Response::builder().status(response.status()),
        |builder, name| {
            let mut values = response.headers().get_all(name).iter();
            let Some(first) = values.next() else {
                return builder;
            };
            let Some(second) = values.next() else {
                return builder.header(name, first);
            };
            let mut combined = Vec::new();
            combined.extend_from_slice(first.as_bytes());
            combined.extend_from_slice(b", ");
            combined.extend_from_slice(second.as_bytes());
            for val in values {
                combined.extend_from_slice(b", ");
                combined.extend_from_slice(val.as_bytes());
            }
            match axum::http::HeaderValue::from_bytes(&combined) {
                Ok(value) => builder.header(name, value),
                Err(_) => builder.header(name, first),
            }
        },
    )
}

/// Matches TS `proxy.ts:81` (`/^application\/json\b/i`) for `2xx` deferred `message.list`
/// projection, including structured types like `application/json-patch+json`.
pub(super) fn is_json_content_type(headers: &axum::http::HeaderMap) -> bool {
    headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| {
        let rest = ct.as_bytes();
        rest.len() >= 16
            && rest[..16].eq_ignore_ascii_case(b"application/json")
            && rest.get(16).is_none_or(|&b| !(b.is_ascii_alphanumeric() || b == b'_'))
    })
}

pub(super) fn is_hop_by_hop_connection_token(headers: &axum::http::HeaderMap, name: &str) -> bool {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|val| val.split(',').any(|token| token.trim().eq_ignore_ascii_case(name)))
}

/// Non-OK native error classification (`transport.ts:59`: `contentType.includes("application/json")`).
pub(super) fn is_transport_json_content_type(headers: &axum::http::HeaderMap) -> bool {
    headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| ct.contains("application/json"))
}

pub(super) fn parse_location_context(headers: &axum::http::HeaderMap) -> Result<Option<Value>, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid location context");
    let mut values = headers.get_all("x-codenomad-location").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid());
    }
    let text = value.to_str().ok().filter(|v| v.len() <= 16_384).ok_or_else(invalid)?;
    let decoded = crate::shared::decode_component(text).ok_or_else(invalid)?;
    let parsed: Value = serde_json::from_str(&decoded).map_err(|_| invalid())?;
    let object = parsed.as_object().ok_or_else(invalid)?;
    if object.len() != 1
        || !object.get("directory").and_then(Value::as_str).is_some_and(|d| !d.trim().is_empty() && !d.contains('\0'))
    {
        return Err(invalid());
    }
    Ok(Some(parsed))
}

pub(super) async fn resolve_media_path_async(
    scope: std::path::PathBuf,
    anchor: std::path::PathBuf,
    raw: String,
    slot: Option<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>>,
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    // Keep the `Arc<OwnedSemaphorePermit>` alive inside `spawn_blocking` so cancelling a stalled
    // request never releases a slot while the detached filesystem probe worker is still running.
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        crate::worktrees::ownership::resolve_media_path(&scope, Some(&anchor), &raw)
    })
    .await
    .ok()?
}

pub(super) fn one_location(location: &Value, directory: &str) -> Result<(), Error> {
    if !location.as_object().is_some_and(|o| o.len() == 1) || location["directory"].as_str() != Some(directory) {
        return Err(foreign());
    }
    Ok(())
}

pub(super) fn directory_identity(
    scope: &std::path::Path,
    anchor: &std::path::Path,
    native_directory: Option<&str>,
    message_list: bool,
) -> Option<(PathBuf, PathBuf, String)> {
    let raw = native_directory?;
    let (resolved, anchor) = if message_list {
        crate::worktrees::ownership::resolve_media_path(scope, Some(anchor), raw)?
    } else {
        let path = crate::fs_util::paths::canonical_for(scope, anchor, raw)?;
        (path.clone(), path)
    };
    let identity = crate::fs_util::host_identity(&anchor).ok()?;
    Some((resolved, anchor, identity))
}

#[cfg(test)]
mod tests {
    use super::same_target;
    use serde_json::json;

    #[test]
    fn same_target_rejects_location_metadata_change_and_accepts_reordered_fork_keys() {
        let initial = json!({
            "id": "ses_1",
            "location": { "directory": "/repo", "workspaceID": "ws_1" },
            "projectID": "proj_1",
            "parentID": null,
            "fork": { "sessionID": "ses_parent", "messageID": "msg_1" },
            "time": { "created": 100, "updated": 100 }
        });
        let reordered_fork = json!({
            "id": "ses_1",
            "location": { "directory": "/repo", "workspaceID": "ws_1" },
            "projectID": "proj_1",
            "parentID": null,
            "fork": { "messageID": "msg_1", "sessionID": "ses_parent" },
            "time": { "created": 100, "updated": 200 }
        });
        assert!(same_target(&initial, &reordered_fork));

        let location_changed = json!({
            "id": "ses_1",
            "location": { "directory": "/repo", "workspaceID": "ws_2" },
            "projectID": "proj_1",
            "parentID": null,
            "fork": { "sessionID": "ses_parent", "messageID": "msg_1" },
            "time": { "created": 100, "updated": 100 }
        });
        assert!(!same_target(&initial, &location_changed));

        // Absent optional fields and explicit null fields represent the same target state.
        let absent_parent = json!({
            "id": "ses_1",
            "location": { "directory": "/repo", "workspaceID": "ws_1" },
            "projectID": "proj_1",
            "fork": { "sessionID": "ses_parent", "messageID": "msg_1" },
            "time": { "created": 100 }
        });
        assert!(same_target(&initial, &absent_parent));
    }
}

#[test]
fn ordinary_input_refuses_reserved_metadata_even_with_null_values() {
    for key in ["schedule", "automation", "codenomad.schedule-carrier"] {
        let input = json!({"metadata":{(key):null}});
        assert!(schedule_input(input.as_object().unwrap()));
    }
    assert!(!schedule_input(json!({"metadata":{"other":"automation"}}).as_object().unwrap()));
}

#[test]
fn deferred_message_list_headers_and_location_context_validation() {
    let mut headers = axum::http::HeaderMap::new();
    for (ct, expected) in [
        ("application/json", true),
        ("Application/JSON; charset=utf-8", true),
        ("application/json ; charset=utf-8", true),
        ("application/json foo", true),
        ("application/json-patch+json", true),
        ("application/jsonp", false),
        ("application/json_v2", false),
        ("text/plain", false),
    ] {
        headers.insert(header::CONTENT_TYPE, ct.parse().unwrap());
        assert_eq!(is_json_content_type(&headers), expected, "{ct}");
    }
    assert!(parse_location_context(&axum::http::HeaderMap::new()).unwrap().is_none());
    for bad in [
        "%7B%7D",
        "%7B%22directory%22%3A%22%20%22%7D",
        "%7B%22directory%22%3A%22%2Fa%22%2C%22workspaceID%22%3A%22w%22%7D",
        "%7B%22directory%22%3A%22%2Fa%22%2C%22extra%22%3A1%7D",
        "not-json",
    ] {
        let mut h = axum::http::HeaderMap::new();
        h.insert("x-codenomad-location", bad.parse().unwrap());
        assert_eq!(parse_location_context(&h).unwrap_err().0, Status::BAD_REQUEST, "{bad}");
    }
    let mut ok = axum::http::HeaderMap::new();
    ok.insert("x-codenomad-location", "%7B%22directory%22%3A%22%2Frepo%22%7D".parse().unwrap());
    assert_eq!(parse_location_context(&ok).unwrap(), Some(json!({"directory": "/repo"})));
}

#[test]
fn mcp_slash_names_allow_encoded_slash_and_block_traversal_or_raw_slash() {
    for valid in [
        "/api/experimental/mcp/org%2Fserver/connect",
        "/api/experimental/mcp/org%2Fserver/disconnect",
        "/api/experimental/mcp/%40scope%2Fpkg%2Fv2/connect",
    ] {
        let route = safe_route(valid).unwrap_or_else(|| panic!("expected safe_route to accept {valid}"));
        assert!(is_allowed("POST", &route), "expected allowlist to accept {route} (from {valid})");
        assert!(is_mcp_toggle(&route, &Method::POST), "expected is_mcp_toggle for {route}");
        assert!(guarded(&route, &Method::POST), "expected guarded for {route}");
    }

    // Raw unencoded slashes must never pass allowlist or is_mcp_toggle.
    let raw = "/api/experimental/mcp/org/server/connect";
    if let Some(route) = safe_route(raw) {
        assert!(!is_allowed("POST", &route));
        assert!(!is_mcp_toggle(&route, &Method::POST));
    }

    // Traversal, double-encoding, backslashes, NUL, empty slash parts, and encoded slashes on other routes fail closed.
    for rejected in [
        "/api/experimental/mcp/..%2Fadmin/connect",
        "/api/experimental/mcp/org%2F..%2Fadmin/connect",
        "/api/experimental/mcp/org%2F.%2Fserver/connect",
        "/api/experimental/mcp/org%2F%2e%2e%2Fadmin/connect",
        "/api/experimental/mcp/org%252Fserver/connect",
        "/api/experimental/mcp/org%25252Fserver/connect",
        "/api/experimental/mcp/org%5Cserver/connect",
        "/api/experimental/mcp/org%00server/connect",
        "/api/experimental/mcp/org%0Aserver/connect",
        "/api/experimental/mcp/%2Fserver/connect",
        "/api/experimental/mcp/server%2F/connect",
        "/api/experimental/mcp/org%2F%2Fserver/connect",
        "/api/session/ses%2F1/prompt",
        "/api/credential/cred%2F1",
        "/api/integration/int%2F1/connect/oauth",
    ] {
        assert!(safe_route(rejected).is_none(), "expected safe_route to reject {rejected}");
    }

    // Single-integration lookup for MCP OAuth discovery is allowlisted and guarded.
    assert!(is_allowed("GET", "/api/integration/mcp_deadbeef12345678"));
    assert!(guarded("/api/integration/mcp_deadbeef12345678", &Method::GET));
}

#[test]
fn allowlist_has_no_duplicate_entries_and_allows_vcs_status() {
    let mut seen = std::collections::HashSet::new();
    for line in include_str!("../opencode/allowlist.txt").lines() {
        assert!(seen.insert(line), "duplicate allowlist entry: {line}");
    }
    for route in ["/api/vcs", "/api/vcs/status"] {
        assert!(is_allowed("GET", route), "expected allowlist to accept GET {route}");
    }
}

#[test]
fn allowlist_and_strict_decode_preserve_exact_parity() {
    let legacy: Vec<(&str, Regex)> = include_str!("../opencode/allowlist.txt")
        .lines()
        .map(|line| {
            let (method, pattern) = line.split_once(' ').unwrap();
            (method, Regex::new(pattern).unwrap())
        })
        .collect();
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "TRACE"] {
        for route in [
            "/api/agent",
            "/api/vcs/status",
            "/api/fs/read/a/b",
            "/api/session/ses_1/message",
            "/api/session/ses_1/prompt",
            "/api/experimental/mcp/org%2Fserver/connect",
            "/api/experimental/mcp/org/server/connect",
            "/api/unknown",
            "/api/session/ses_1/form/frm_1",
            "/api/credential/c1/activate",
        ] {
            let expected = legacy.iter().any(|(m, pat)| *m == method && pat.is_match(route));
            assert_eq!(is_allowed(method, route), expected, "{method} {route}");
        }
    }
    assert!(decode_strict_segment("%252e%252e").is_none());
    assert!(decode_strict_segment("%25252e%25252e").is_none());
    assert_eq!(decode_strict_segment("%2525252e%2525252e").as_deref(), Some("%2e%2e"));
    assert!(decode_strict_segment("%25FF").is_none());
    assert_eq!(decode_strict_segment("foo%ZZ").as_deref(), Some("foo%ZZ"));
    assert!(safe_route("/api/session/%252e%252e/message").is_none());
    assert!(safe_route("/api/session/%25252e%25252e/message").is_none());
    assert_eq!(
        safe_route("/api/session/%2525252e%2525252e/message").as_deref(),
        Some("/api/session/%25252e%25252e/message")
    );
    assert!(safe_route("/api/session/%25FF/message").is_none());
    assert_eq!(safe_route("/api/session/foo%ZZ/message").as_deref(), Some("/api/session/foo%ZZ/message"));
    assert_eq!(
        safe_route_with_segments("/api/session/ses_1/message"),
        Some((
            "/api/session/ses_1/message".to_owned(),
            vec!["api".to_owned(), "session".to_owned(), "ses_1".to_owned(), "message".to_owned()],
        ))
    );
}
