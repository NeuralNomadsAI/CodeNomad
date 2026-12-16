//! Leaf authentication request-extension types, cookie parsing, and HTTP 401 helpers shared
//! across server domains without pulling in remote ingress or TLS listener orchestration.
use std::sync::Arc;

use axum::{
    Json,
    http::{HeaderMap, Request, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{Error, error};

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
