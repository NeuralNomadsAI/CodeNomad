//! Route allowlist, header/location validation, and schedule-carrier mutation checks.
use std::{path::PathBuf, sync::LazyLock};

use axum::{
    http::{Method, StatusCode as Status, header},
    response::Response,
};
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

use crate::opencode::upstream_error;
use crate::{App, Error, error};

// The reference gate is separate from forwarding: allowlisted features whose
// workspace ownership checks aren't ported fail closed.
pub(super) static ALLOWED: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    include_str!("../allowlist.txt")
        .lines()
        .map(|line| {
            let (method, pattern) = line.split_once(' ').unwrap();
            (method, Regex::new(pattern).unwrap())
        })
        .collect()
});

fn decode(value: &str) -> Option<String> {
    percent_decode_str(value).decode_utf8().ok().map(|s| s.into_owned())
}

fn decode_strict_segment(segment: &str) -> Option<String> {
    let mut decoded = segment.to_owned();
    for _ in 0..3 {
        decoded = decode(&decoded)?;
        if decoded == "." || decoded == ".." || decoded.contains(['/', '\\', '\0']) {
            return None;
        }
    }
    Some(decoded)
}

pub(super) fn valid_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 256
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
    let mut check = decoded.clone();
    for _ in 0..2 {
        let next = decode(&check)?;
        if next != check
            && (next.contains(['/', '\\', '\0'])
                || next.chars().any(char::is_control)
                || next.split('/').any(|part| part.is_empty() || part == "." || part == ".."))
        {
            return None;
        }
        check = next;
    }
    Some(decoded)
}

pub(super) fn valid_mcp_route_segment(seg: &str) -> bool {
    !seg.contains('/') && decode_mcp_server_segment(seg).is_some()
}

pub(super) fn safe_route_with_segments(value: &str) -> Option<(String, Vec<String>)> {
    if value.contains('\\') {
        return None;
    }
    let trimmed = if value.len() > 1 { value.strip_suffix('/').unwrap_or(value) } else { value };
    if let Some(rest) = trimmed.strip_prefix('/') {
        let raw_segs: Vec<&str> = rest.split('/').collect();
        if raw_segs.len() == 5 {
            if let (Some(s0), Some(s1), Some(s2), Some(s4)) = (
                decode_strict_segment(raw_segs[0]),
                decode_strict_segment(raw_segs[1]),
                decode_strict_segment(raw_segs[2]),
                decode_strict_segment(raw_segs[4]),
            ) {
                if s0 == "api" && s1 == "experimental" && s2 == "mcp" && matches!(s4.as_str(), "connect" | "disconnect")
                {
                    let server = decode_mcp_server_segment(raw_segs[3])?;
                    let normalized = format!("/api/experimental/mcp/{}/{s4}", server.replace('/', "%2F"));
                    let segments = vec![s0, s1, s2, server, s4];
                    return Some((normalized, segments));
                }
            }
        }
    }
    for segment in value.split('/') {
        let _ = decode_strict_segment(segment)?;
    }
    let decoded = decode(value)?;
    let normalized = if decoded.len() > 1 { decoded.strip_suffix('/').unwrap_or(&decoded) } else { &decoded };
    let segments = normalized.trim_start_matches('/').split('/').map(str::to_owned).collect();
    Some((decoded, segments))
}

pub(super) fn safe_route(value: &str) -> Option<String> {
    safe_route_with_segments(value).map(|(route, _)| route)
}

pub(super) fn valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && !seg.contains('/')
        && seg.encode_utf16().count() <= 256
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

pub(super) fn foreign() -> Error {
    error(Status::FORBIDDEN, "Location does not belong to workspace")
}

pub(super) fn carrier_denied() -> Error {
    error(Status::FORBIDDEN, "Mission schedule carriers and metadata require owned schedule controls")
}
pub(crate) fn marker(record: &Value) -> bool {
    record["metadata"].get("codenomad.schedule-carrier").is_some()
}
pub(super) fn same_target(initial: &Value, current: &Value) -> bool {
    ["id", "location", "projectID", "parentID", "fork"].iter().all(|key| current[*key] == initial[*key])
        && current["time"]["created"] == initial["time"]["created"]
}
pub(crate) fn schedule_input(data: &serde_json::Map<String, Value>) -> bool {
    data.get("metadata").and_then(Value::as_object).is_some_and(|metadata| {
        ["schedule", "automation", "codenomad.schedule-carrier"].iter().any(|key| metadata.contains_key(*key))
    })
}
pub async fn verify_mutation(app: &App, id: &str, directory: &str, record: &Value) -> Result<(), Error> {
    let endpoint = app.native.endpoint().ok_or_else(|| upstream_error())?;
    verify_mutation_at(app, &endpoint, id, directory, record).await
}

pub(crate) async fn verify_mutation_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    id: &str,
    directory: &str,
    record: &Value,
) -> Result<(), Error> {
    verify_ordinary_session_at(app, endpoint, id, directory, None, record).await
}

pub(crate) fn is_carrier_session(id: &str, record: &Value) -> bool {
    id.starts_with("ses_cn_schedule_")
        || marker(record)
        || record["model"]["providerID"] == "codenomad-missions-local"
        || record["title"] == "Mission schedule carrier"
}

pub(crate) async fn verify_ordinary_session_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
) -> Result<(), Error> {
    verify_ordinary_session_before(
        app,
        endpoint,
        id,
        directory,
        workspace_id,
        record,
        &crate::opencode::proof_read::ProofReadBudget::new(),
    )
    .await
}

pub(crate) async fn verify_ordinary_session_before(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
    budget: &crate::opencode::proof_read::ProofReadBudget,
) -> Result<(), Error> {
    if is_carrier_session(id, record) {
        return Err(carrier_denied());
    }
    let fresh = crate::opencode::session_record_before(app, endpoint, id, budget).await?;
    check_ordinary_session(id, directory, workspace_id, &fresh)
}

pub(crate) fn check_ordinary_session(
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    fresh: &Value,
) -> Result<(), Error> {
    let fresh_ws_id = fresh["location"].get("workspaceID");
    let ws_id_matches = match workspace_id {
        None => fresh_ws_id.is_none(),
        Some(expected) => fresh_ws_id.and_then(Value::as_str) == Some(expected),
    };
    if fresh["id"] != id
        || fresh["location"]["directory"] != directory
        || !ws_id_matches
        || is_carrier_session(id, fresh)
    {
        return Err(carrier_denied());
    }
    Ok(())
}

/// The native status and the cache headers a relayed body keeps.
pub(super) fn relayed(response: &reqwest::Response) -> axum::http::response::Builder {
    ["content-type", "cache-control", "etag", "last-modified"].into_iter().fold(
        Response::builder().status(response.status()),
        |builder, name| match response.headers().get(name) {
            Some(value) => builder.header(name, value),
            None => builder,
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
        assert!(
            ALLOWED.iter().any(|(m, pat)| *m == "POST" && pat.is_match(&route)),
            "expected allowlist to accept {route} (from {valid})"
        );
        assert!(is_mcp_toggle(&route, &Method::POST), "expected is_mcp_toggle for {route}");
        assert!(guarded(&route, &Method::POST), "expected guarded for {route}");
    }

    // Raw unencoded slashes must never pass allowlist or is_mcp_toggle.
    let raw = "/api/experimental/mcp/org/server/connect";
    if let Some(route) = safe_route(raw) {
        assert!(!ALLOWED.iter().any(|(m, pat)| *m == "POST" && pat.is_match(&route)));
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
    assert!(ALLOWED.iter().any(|(m, pat)| *m == "GET" && pat.is_match("/api/integration/mcp_deadbeef12345678")));
    assert!(guarded("/api/integration/mcp_deadbeef12345678", &Method::GET));
}

#[test]
fn allowlist_has_no_duplicate_entries_and_allows_vcs_status() {
    let mut seen = std::collections::HashSet::new();
    for line in include_str!("../allowlist.txt").lines() {
        assert!(seen.insert(line), "duplicate allowlist entry: {line}");
    }
    for route in ["/api/vcs", "/api/vcs/status"] {
        assert!(
            ALLOWED.iter().any(|(m, pat)| *m == "GET" && pat.is_match(route)),
            "expected allowlist to accept GET {route}"
        );
    }
}
