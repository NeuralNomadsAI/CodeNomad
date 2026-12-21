//! HTTP handlers and response helpers for remote device pairing, listing, revocation, and policy updates.
use super::{
    COOKIE, Device, INVITATION_FULL, PAIRING_RATE_LIMITED, approval, direct_origin, is_reserved_server_prefix,
    storage::{SyncMode, exchange_async, flush_preview_revocations, mutate_persisted_async, sync_from_disk},
    valid_code_format,
};
use crate::{Shared, auth::tls::Channel};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Path as RoutePath, Request, State},
    http::{StatusCode as Status, header},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const INVALID: &str = "This pairing link is invalid, already used or expired";
const INVALID_CODE_FORMAT: &str = "invalid code format";

#[cfg(test)]
pub async fn set_previews(State(app): State<Shared>, body: Bytes) -> Response {
    set_previews_inner(app, false, body).await
}

pub async fn set_previews_route(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    server_admin: Option<Extension<crate::auth::remote::ServerAdmin>>,
    body: Bytes,
) -> Response {
    set_previews_inner(app, channel.is_some() && server_admin.is_some(), body).await
}

async fn set_previews_inner(app: Shared, remote_admin: bool, body: Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<Value>(&body) else {
        return crate::error(Status::BAD_REQUEST, "Invalid previews setting").into_response();
    };
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return crate::error(Status::BAD_REQUEST, "Invalid previews setting").into_response();
    };
    let Some(devices) = app.devices.clone() else { return crate::unavailable() };
    let app_task = app.clone();
    let saved = tokio::spawn(async move {
        mutate_persisted_async(&devices, move |doc| {
            doc.previews = (!enabled).then_some(false);
            Ok(())
        })
        .await??;
        flush_preview_revocations(&app_task, &devices).await;
        Ok::<(), String>(())
    })
    .await
    .is_ok_and(|res| res.is_ok());
    if !saved {
        return crate::error(Status::SERVICE_UNAVAILABLE, "Preview policy could not be saved").into_response();
    }
    let mut out = app.remote_control.status(&app, true);
    if remote_admin {
        out["tunnelManageable"] = json!(false);
    }
    Json(out).into_response()
}
fn reply(status: Status, message: &str) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Direct {
    origin: String,
}
pub async fn issue(State(app): State<Shared>, body: Bytes) -> Response {
    let Some(devices) = &app.devices else { return crate::unavailable() };
    let tunnel_url = app.remote_control.tunnel_url();
    let mut d = devices.lock().unwrap();
    if d.disabled_by_admin {
        return (
            Status::FORBIDDEN,
            Json(json!({"error": crate::auth_types::REMOTE_CONTROL_DISABLED, "code": "remote_control_disabled"})),
        )
            .into_response();
    }
    let input = if body.is_empty() { Ok(None) } else { serde_json::from_slice::<Option<Direct>>(&body) };
    let (origin, base) = match input {
        Ok(None) => {
            if let Some(url) = tunnel_url {
                (None, url)
            } else if d.ingress {
                (None, d.origin.clone())
            } else {
                return reply(Status::CONFLICT, "Remote Control is not connected");
            }
        }
        Ok(Some(body)) if body.origin.is_empty() || body.origin.encode_utf16().count() > 2048 => {
            return reply(Status::BAD_REQUEST, "Invalid direct pairing body");
        }
        Ok(Some(body)) if !d.ingress && d.origins.contains(&body.origin) && direct_origin(&body.origin) => {
            let base = body.origin.clone();
            (Some(body.origin), base)
        }
        Ok(Some(_)) => return reply(Status::CONFLICT, "This origin cannot pair devices"),
        Err(_) => return reply(Status::BAD_REQUEST, "Invalid direct pairing body"),
    };
    match d.issue_with_base(origin, &base) {
        Ok(value) => Json(value).into_response(),
        Err(_) => reply(Status::SERVICE_UNAVAILABLE, "Pairing unavailable"),
    }
}
/// `GET /api/remote-control/status`: live state and, for local or server-admin management, origins and pairing IDs.
#[cfg(test)]
pub async fn status(State(app): State<Shared>, channel: Option<Extension<Channel>>) -> Json<Value> {
    status_route(State(app), channel, None).await
}

pub async fn status_route(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    server_admin: Option<Extension<crate::auth::remote::ServerAdmin>>,
) -> Json<Value> {
    let manageable = channel.is_none() || server_admin.is_some();
    if manageable {
        sync_from_disk(&app, SyncMode::LocalRead).await;
    }
    let mut out = app.remote_control.status(&app, manageable);
    if channel.is_some() && server_admin.is_some() {
        out["tunnelManageable"] = json!(false);
    }
    Json(out)
}
pub async fn list(State(app): State<Shared>) -> Response {
    let Some(d) = &app.devices else { return crate::unavailable() };
    sync_from_disk(&app, SyncMode::LocalRead).await;
    let d = d.lock().unwrap();
    let mut devices: Vec<Value> = d.doc.devices.iter().filter(|d| d.live()).map(Device::public).collect();
    devices.extend(d.pending_revocations.values().cloned());
    Json(json!({"devices": devices})).into_response()
}
pub async fn revoke(State(app): State<Shared>, RoutePath(raw_id): RoutePath<String>) -> Response {
    let Ok(id) = Uuid::parse_str(&raw_id) else {
        return reply(Status::BAD_REQUEST, "Invalid device id");
    };
    let Some(devices) = app.devices.clone() else { return crate::unavailable() };
    {
        let mut d = devices.lock().unwrap();
        let mut doc = d.doc.clone();
        let removed = doc.devices.iter().find(|x| x.id == id).cloned();
        doc.devices.retain(|x| x.id != id);
        d.drop_principal(id);
        if let Some(device) = removed {
            let mut pending = device.public();
            pending["revocationPending"] = json!(true);
            d.pending_revocations.insert(id, pending);
        } else if !d.pending_revocations.contains_key(&id) {
            return reply(Status::NOT_FOUND, "Remote device not found");
        }
        // Refuse the old token immediately even if durable revocation fails.
        d.doc = doc;
    }
    // Cut off any live remote preview streams and Web Push subscriptions owned by this device immediately before disk I/O.
    app.previews.revoke_device(id);
    app.push.revoke_device(id);
    let app_task = app.clone();
    let persisted = tokio::spawn(async move {
        let ok = mutate_persisted_async(&devices, move |disk| {
            disk.devices.retain(|x| x.id != id);
            Ok(())
        })
        .await
        .is_ok_and(|result| result.is_ok());
        if ok {
            approval::changed(&app_task);
        } else {
            {
                let mut d = devices.lock().unwrap();
                d.revocation_locked = true;
                // Drain all active principals rather than leaving cancelled tokens in the map.
                d.drop_all_principals();
            }
            app_task.previews.revoke_devices();
            app_task.push.revoke_all_devices();
        }
        ok
    })
    .await
    .unwrap_or(false);
    if !persisted {
        return reply(Status::SERVICE_UNAVAILABLE, "Revocation persistence unavailable");
    }
    crate::settings::forget_device_tabs(&app, id);
    Status::NO_CONTENT.into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameDevice {
    name: String,
}

pub async fn rename(State(app): State<Shared>, RoutePath(raw_id): RoutePath<String>, body: Bytes) -> Response {
    let Ok(id) = Uuid::parse_str(&raw_id) else {
        return reply(Status::BAD_REQUEST, "Invalid device id");
    };
    if body.len() > 1024 {
        return reply(Status::PAYLOAD_TOO_LARGE, "Request body is too large");
    }
    let Ok(parsed) = serde_json::from_slice::<RenameDevice>(&body) else {
        return reply(Status::BAD_REQUEST, "Invalid device rename body");
    };
    let Some(name) = sanitize_device_name(Some(&parsed.name)) else {
        return reply(Status::BAD_REQUEST, "Invalid device name");
    };
    let Some(devices) = app.devices.clone() else { return crate::unavailable() };
    if devices.lock().unwrap().pending_revocations.contains_key(&id) {
        return reply(Status::NOT_FOUND, "Remote device not found");
    }
    match mutate_persisted_async(&devices, move |disk| {
        let Some(device) = disk.devices.iter_mut().find(|x| x.id == id && x.live()) else {
            return Err("not_found");
        };
        let was_server = device.server || is_reserved_server_prefix(&device.name);
        if !was_server && is_reserved_server_prefix(&name) {
            return Err("Device name cannot start with 'CodeNomad ·'");
        }
        if was_server {
            device.server = true;
        }
        let changed = device.name != name;
        device.name = name;
        Ok((device.public(), changed))
    })
    .await
    {
        Ok(Ok((device, changed))) => {
            approval::changed(&app);
            if changed {
                crate::settings::notify_device_tabs_changed(&app, id);
            }
            Json(json!({ "device": device })).into_response()
        }
        Ok(Err("not_found")) => reply(Status::NOT_FOUND, "Remote device not found"),
        Ok(Err(reason)) => reply(Status::BAD_REQUEST, reason),
        Err(_) => reply(Status::SERVICE_UNAVAILABLE, "Device rename could not be saved"),
    }
}

pub async fn exchange(State(app): State<Shared>, Extension(channel): Extension<Channel>, req: Request) -> Response {
    let server = req.uri().path().ends_with("/server-pair");
    let agent = req.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await else {
        return reply(Status::PAYLOAD_TOO_LARGE, "Request body is too large");
    };
    let parsed_json = serde_json::from_slice::<Value>(&bytes);
    let invalid_json = parsed_json.is_err();
    let value = parsed_json.unwrap_or(Value::Null);
    let code = value["code"].as_str().filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256);
    let valid_code = code.is_some_and(valid_code_format);
    let hostname =
        value["hostName"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.encode_utf16().count() <= 255);
    let valid_server =
        !invalid_json && valid_code && hostname.is_some() && value.as_object().is_some_and(|o| o.len() == 2);
    let tunnel_active = app.remote_control.is_tunnel_active();
    let devices = app.devices.as_ref().unwrap();
    let code = code.filter(|_| !invalid_json && (!server || valid_server));
    let reason = if let Some(code) = code {
        if server && let Some(response) = approval::exchange_saved_grant(&app, &channel, code).await {
            return response;
        }
        let name = if server {
            format!("CodeNomad · {}", hostname.unwrap())
        } else {
            sanitize_device_name(value["deviceName"].as_str())
                .filter(|candidate| !is_reserved_server_prefix(candidate))
                .unwrap_or_else(|| device_name(&agent))
        };
        match exchange_async(
            &app,
            devices,
            code,
            name,
            (!channel.ingress).then_some(&channel.origin),
            tunnel_active,
            server,
        )
        .await
        {
            Ok(Ok((device, token))) => {
                let no_store = (header::CACHE_CONTROL, "no-store".to_owned());
                if server {
                    return ([no_store], Json(json!({"device": device, "credential": token}))).into_response();
                }
                let cookie = device_cookie(&token);
                return ([no_store, (header::SET_COOKIE, cookie)], Json(json!({"device": device}))).into_response();
            }
            Ok(Err(INVITATION_FULL)) => {
                return (
                    Status::CONFLICT,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({"error":INVITATION_FULL, "code":"invitation_full"})),
                )
                    .into_response();
            }
            Ok(Err(reason)) => reason,
            Err(_) => {
                return (
                    [(header::CACHE_CONTROL, "no-store")],
                    reply(Status::SERVICE_UNAVAILABLE, "Pairing unavailable"),
                )
                    .into_response();
            }
        }
    } else {
        INVALID_CODE_FORMAT
    };
    let rate_limit = devices.lock().unwrap().failure().or((reason == PAIRING_RATE_LIMITED).then_some(1));
    let mut failure = if let Some(seconds) = rate_limit {
        (
            Status::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, seconds.to_string())],
            Json(json!({"error":PAIRING_RATE_LIMITED})),
        )
            .into_response()
    } else {
        let (status, message) = if server && !valid_server {
            (Status::BAD_REQUEST, "Invalid server pairing body")
        } else if invalid_json {
            (Status::BAD_REQUEST, "Invalid pairing body")
        } else {
            (Status::UNAUTHORIZED, INVALID)
        };
        if !invalid_json && (!valid_code || status == Status::UNAUTHORIZED) {
            log_pairing_refusal(&channel, if valid_code { reason } else { INVALID_CODE_FORMAT });
        }
        reply(status, message)
    };
    if server {
        failure.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    failure
}
pub(super) fn log_pairing_refusal(channel: &Channel, reason: &'static str) {
    let channel = if channel.ingress { "tunnel" } else { &channel.origin };
    crate::host::log_file::info("remote-control", &format!("Pairing refused: channel={channel} reason={reason}"));
}
pub(super) fn device_cookie(token: &str) -> String {
    format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000")
}
pub(super) fn sanitize_device_name(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.encode_utf16().count() > 80 {
        return None;
    }
    Some(collapsed)
}
pub(super) fn device_name(agent: &str) -> String {
    let os = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("Macintosh", "macOS"),
        ("Linux", "Linux"),
    ]
    .into_iter()
    .find(|(s, _)| agent.contains(s))
    .map_or("Device", |(_, n)| n);
    if agent.starts_with("CodeNomad (") {
        return format!("{os} · CodeNomad");
    }
    let browser = [("Edg/", "Edge"), ("Firefox/", "Firefox"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]
        .into_iter()
        .find(|(s, _)| agent.contains(s))
        .map_or("Browser", |(_, n)| n);
    format!("{os} · {browser}")
}
pub async fn page() -> Response {
    pairing_page(Html(include_str!(concat!(env!("OUT_DIR"), "/remote-pair.html"))).into_response())
}
pub(in super::super) fn pairing_page(mut response: Response) -> Response {
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        response.headers_mut().insert(name, axum::http::HeaderValue::from_static(value));
    }
    response
}
