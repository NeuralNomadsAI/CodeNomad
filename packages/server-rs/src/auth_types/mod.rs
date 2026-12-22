//! Leaf authentication types, cookie/redirect helpers, and route predicates shared
//! across server domains without pulling in remote ingress or TLS listener orchestration.
pub(crate) mod catalog;

use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Json,
    http::{HeaderMap, Method, Request, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

pub(crate) use catalog::in_catalog;

use crate::{Error, error};

/// Apply no-store even to refused integration requests with encoded segments or a `;` suffix.
pub(crate) fn is_integrations_path(path: &str) -> bool {
    let path = path.split_once(';').map_or(path, |(head, _)| head);
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(api), Some(workspaces), Some(ws), Some(integrations)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let matches =
        |part: &str, name: &str| percent_encoding::percent_decode_str(part).decode_utf8().is_ok_and(|s| s == name);
    !ws.is_empty() && matches(api, "api") && matches(workspaces, "workspaces") && matches(integrations, "integrations")
}

/// Apply no-store even to refused direct-channel requests with encoded segments or a `;` suffix.
pub(crate) fn is_direct_path(path: &str) -> bool {
    let path = path.split_once(';').map_or(path, |(head, _)| head);
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(api), Some(direct)) = (parts.next(), parts.next()) else {
        return false;
    };
    let matches =
        |part: &str, name: &str| percent_encoding::percent_decode_str(part).decode_utf8().is_ok_and(|s| s == name);
    matches(api, "api") && matches(direct, "direct")
}

/// Apply no-store even to refused Web Push requests with encoded segments or a `;` suffix.
pub(crate) fn is_push_path(path: &str) -> bool {
    let path = path.split_once(';').map_or(path, |(head, _)| head);
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(api), Some(push)) = (parts.next(), parts.next()) else {
        return false;
    };
    let matches =
        |part: &str, name: &str| percent_encoding::percent_decode_str(part).decode_utf8().is_ok_and(|s| s == name);
    matches(api, "api") && matches(push, "push")
}

/// Apply no-store even to refused Telegram bridge requests with encoded segments or a `;` suffix.
pub(crate) fn is_telegram_path(path: &str) -> bool {
    is_api_segment_path(path, "telegram")
}

/// Apply no-store even to refused Discord bridge requests with encoded segments or a `;` suffix.
pub(crate) fn is_discord_path(path: &str) -> bool {
    is_api_segment_path(path, "discord")
}

/// Apply no-store even to refused Slack bridge requests with encoded segments or a `;` suffix.
pub(crate) fn is_slack_path(path: &str) -> bool {
    is_api_segment_path(path, "slack")
}

/// Apply no-store to every host-only messaging bridge administration path.
pub(crate) fn is_bridge_path(path: &str) -> bool {
    is_telegram_path(path) || is_discord_path(path) || is_slack_path(path)
}

fn is_api_segment_path(path: &str, segment: &str) -> bool {
    let path = path.split_once(';').map_or(path, |(head, _)| head);
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(api), Some(target)) = (parts.next(), parts.next()) else {
        return false;
    };
    let matches =
        |part: &str, name: &str| percent_encoding::percent_decode_str(part).decode_utf8().is_ok_and(|s| s == name);
    matches(api, "api") && matches(target, segment)
}

pub(crate) fn valid_push_route_token(token: &str) -> bool {
    (16..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Startup choices (`AuthManagerInit`).
pub struct Settings {
    pub username: String,
    /// `--password`: hashed for this run, `auth.json` ignored.
    pub password: Option<String>,
    /// `auth.json` beside `config.yaml`; `None` keeps the runtime password only.
    pub file: Option<PathBuf>,
    pub cookie: String,
    pub token: bool,
    pub managed_local: bool,
    pub skip: bool,
    pub idle: Duration,
    pub absolute: Duration,
}

/// `--auth-cookie-name`, made a cookie token like `sanitizeCookieName`.
pub fn cookie_name(value: Option<&str>) -> String {
    let value = value.map(str::trim).unwrap_or("");
    if value.is_empty() {
        return DEFAULT_COOKIE.into();
    }
    value.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

/// Fastify's `reply.redirect`: 302.
pub fn found(to: &'static str) -> Response {
    (Status::FOUND, [(header::LOCATION, to)]).into_response()
}

pub(crate) const INVITATION_DEFAULT_DAYS: u8 = 7;

pub(crate) fn valid_invitation_days(days: u8) -> bool {
    (1..=30).contains(&days)
}

pub(crate) fn valid_invitation_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.encode_utf16().count() <= 80 && !name.chars().any(char::is_control)
}

pub(crate) const APPROVAL_ROOT: &str = "/api/remote-control/device-requests";
pub(crate) const APPROVAL_DECISION: &str = "/api/remote-control/device-requests/decision";

pub(crate) fn paired_approval_route(path: &str, method: &Method) -> bool {
    (path == APPROVAL_ROOT && matches!(*method, Method::GET | Method::HEAD))
        || (path == APPROVAL_DECISION && *method == Method::POST)
}

/// Strips server-administration capability metadata before sending `/api/meta` to non-`ServerAdmin`
/// remote callers (paired browsers, mobile clients, or remote browsers relayed through a paired host).
pub(crate) fn strip_server_admin_meta(meta: &mut serde_json::Value) {
    if let Some(obj) = meta.as_object_mut() {
        obj.remove("serverSelfUpdate");
    }
    if let Some(caps) = meta.get_mut("capabilities").and_then(serde_json::Value::as_array_mut) {
        caps.retain(|c| c != "server-self-update" && c != "server-restart");
    }
}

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

/// Per-device preview logout epoch captured at remote middleware admission time so a concurrent
/// `POST /api/auth/logout` between admission and preview creation still fences publication.
#[derive(Clone, Copy)]
pub(crate) struct DeviceAdmission {
    pub id: uuid::Uuid,
    pub logout_epoch: u64,
}

/// Proxy and routing headers no client may supply: refused locally, stripped from paired devices.
pub const AUTHORITY_HEADERS: [&str; 7] = [
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "x-codenomad-remote-control",
    "x-codenomad-backend-authority",
];
pub const DEFAULT_COOKIE: &str = "codenomad_session";
pub const DEFAULT_USERNAME: &str = "codenomad";
pub const DEVICE_COOKIE: &str = "__Host-codenomad_device";
pub const REMOTE_CONTROL_DISABLED: &str = "Remote Control is disabled by the administrator";

#[derive(Clone)]
pub struct Principal(pub CancellationToken);

/// Who may take a browser hold: a local view after the local listener's provenance checks, or
/// a paired server, whose relayed Rune window serves the hold itself.
#[derive(Clone, Copy)]
pub(crate) struct BrowserHoldCaller {
    pub(crate) local: bool,
}

#[derive(Clone)]
pub(crate) struct BrowserDevice(pub uuid::Uuid);

#[derive(Clone, Copy)]
pub(crate) struct MemoryOptInRequired;

#[derive(Clone)]
pub struct Channel {
    pub origin: String,
    pub origins: Arc<[String]>,
    pub ingress: bool,
    pub socket: CancellationToken,
    pub principal: Arc<std::sync::Mutex<Option<uuid::Uuid>>>,
}

impl Principal {
    /// Refuses once the session that admitted the request has ended.
    pub fn live(&self) -> Result<(), Error> {
        if self.0.is_cancelled() { Err(unauthorized()) } else { Ok(()) }
    }
}

pub fn unauthorized() -> Error {
    error(Status::UNAUTHORIZED, "Unauthorized")
}

pub fn unauthorized_before_dispatch() -> Response {
    (Status::UNAUTHORIZED, [("x-codenomad-before-dispatch", "1")], Json(json!({"error":"Unauthorized"})))
        .into_response()
}

pub fn https_only<B>(req: &Request<B>) -> Option<&Channel> {
    req.extensions().get::<Channel>()
}

fn invalid_cookie() -> Error {
    error(Status::BAD_REQUEST, "Invalid cookie")
}

pub fn cookies(headers: &HeaderMap, session: &str) -> Result<(Option<String>, Option<String>), Error> {
    let (mut key, mut device) = (None, None);
    for value in headers.get_all(header::COOKIE) {
        for field in value.to_str().map_err(|_| invalid_cookie())?.split(';') {
            let Some((name, value)) = field.split_once('=') else { continue };
            let name = name.trim();
            let slot = if name == DEVICE_COOKIE {
                &mut device
            } else if name == session {
                &mut key
            } else {
                continue;
            };
            let value = value.trim();
            if value.as_bytes().iter().enumerate().any(|(i, b)| {
                *b == b'%' && !value.as_bytes().get(i + 1..i + 3).is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
            }) {
                return Err(invalid_cookie());
            }
            let value = percent_encoding::percent_decode_str(value).decode_utf8().map_err(|_| invalid_cookie())?;
            if slot.replace(value.into_owned()).is_some() {
                return Err(invalid_cookie());
            }
        }
    }
    Ok((key, device))
}
