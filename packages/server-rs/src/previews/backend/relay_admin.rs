//! Server-admin relay gating and remote-browser response projection for saved backends.
use std::time::Duration;

use axum::{
    Json,
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{Generation, deny, endpoints::endpoint_error, refused, relay::allowed};
use crate::Shared;
use tokio_util::sync::CancellationToken;

pub(super) fn allowed_for(method: &Method, path: &str, remote: bool) -> bool {
    allowed(method, path)
        || (!remote
            && !path.contains('\\')
            && !path.contains('%')
            && crate::auth::remote::is_server_admin_route(method, path))
}

pub(super) fn project_remote_control_status(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("manageable".into(), json!(false));
    for key in ["tunnelManageable", "serverId", "directOrigins", "directPairingId", "tunnelPairingId"] {
        obj.remove(key);
    }
}

pub(super) fn strip_server_admin_meta(meta: &mut Value) {
    if let Some(obj) = meta.as_object_mut() {
        obj.remove("serverSelfUpdate");
    }
    if let Some(caps) = meta.get_mut("capabilities").and_then(Value::as_array_mut) {
        caps.retain(|c| c != "server-self-update" && c != "server-restart");
    }
}

pub(super) async fn project_remote_admin_response(
    app: &Shared,
    g: &Generation,
    principal: &CancellationToken,
    status: Status,
    mut headers: HeaderMap,
    response: reqwest::Response,
    is_status_route: bool,
) -> Response {
    if headers.contains_key(header::CONTENT_ENCODING) {
        return endpoint_error(Status::BAD_GATEWAY, "unreachable");
    }
    let value = tokio::select! {
        biased;
        _ = principal.cancelled() => return deny(),
        _ = g.signal.cancelled() => return refused(),
        result = tokio::time::timeout(
            Duration::from_secs(30),
            crate::extensions::scripts_integration::read_json_bounded(response, 256 * 1024),
        ) => match result {
            Ok(Ok(mut value)) if g.current(app) => {
                if is_status_route {
                    project_remote_control_status(&mut value);
                } else {
                    strip_server_admin_meta(&mut value);
                }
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
    super::super::proxy::make(status, headers, Json(value).into_response().into_body())
}

#[cfg(test)]
#[test]
fn server_admin_relay_is_local_host_only_and_never_chained_remotely() {
    let device_id = "00000000-0000-0000-0000-000000000001";
    let device_path = format!("/api/remote-control/devices/{device_id}");
    for (method, path) in [
        (Method::GET, "/api/opencode/logs"),
        (Method::GET, "/api/remote-control/devices"),
        (Method::DELETE, device_path.as_str()),
        (Method::PATCH, device_path.as_str()),
        (Method::POST, "/api/remote-control/pairings"),
        (Method::PUT, "/api/remote-control/previews"),
        (Method::GET, "/api/server/update"),
        (Method::POST, "/api/server/update"),
        (Method::POST, "/api/server/restart"),
    ] {
        assert!(allowed_for(&method, path, false), "local host should relay {method} {path}");
        assert!(!allowed_for(&method, path, true), "remote browser must never chain {method} {path}");
    }
    for (method, path) in [
        (Method::POST, "/api/remote-control/start"),
        (Method::POST, "/api/remote-control/stop"),
        (Method::PUT, "/api/remote-control/direct"),
        (Method::GET, "/api/servers"),
    ] {
        assert!(!allowed_for(&method, path, false), "tunnel/host-local route {method} {path} must not relay");
        assert!(!allowed_for(&method, path, true), "tunnel/host-local route {method} {path} must not relay remotely");
    }

    let mut status = json!({
        "enabled": true,
        "manageable": true,
        "tunnelManageable": false,
        "serverId": "srv-1",
        "directOrigins": ["https://192.168.1.33:9898"],
        "directPairingId": "pair-1",
        "tunnelPairingId": "pair-2",
        "state": "connected"
    });
    project_remote_control_status(&mut status);
    assert_eq!(status["manageable"], false);
    assert_eq!(status["state"], "connected");
    for key in ["tunnelManageable", "serverId", "directOrigins", "directPairingId", "tunnelPairingId"] {
        assert!(status.get(key).is_none(), "{key} must be stripped from remote-relayed status");
    }

    let mut meta = json!({
        "serverSelfUpdate": { "supported": true },
        "capabilities": ["workspaces", "server-self-update", "server-restart", "remote-control"]
    });
    strip_server_admin_meta(&mut meta);
    assert!(meta.get("serverSelfUpdate").is_none());
    assert_eq!(meta["capabilities"], json!(["workspaces", "remote-control"]));
}
