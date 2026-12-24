//! Authenticated Web Push HTTP routes (`/api/push/*`) and non-blocking alert dispatch.
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::{
    crypto::{VapidKeyPair, encrypt_aes128gcm, validate_subscription_keys},
    store::{PushAlertKind, PushCaller, PushPreferences, PushStoreError, RouteTarget, valid_route_token},
    transport::{PushSendOutcome, send_web_push, topic_header, validate_endpoint_url},
};
use crate::{
    Error, Shared,
    auth::{Principal, remote::DeviceAdmission, tls},
    shared::fastify,
};

const MAX_BODY_BYTES: usize = 16 * 1024;

pub fn routes() -> Router<Shared> {
    let unavailable = || async { crate::unavailable() };
    Router::new()
        .route("/api/push/status", get(get_status).fallback(unavailable))
        .route("/api/push/subscription", put(put_subscription).delete(delete_subscription).fallback(unavailable))
        .route("/api/push/routes/{token}", get(get_route).fallback(unavailable))
        .layer(middleware::from_fn(apply_no_store))
}

async fn apply_no_store(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn map_store_error(err: PushStoreError) -> Error {
    match err {
        PushStoreError::Invalid(msg) => crate::error(Status::BAD_REQUEST, msg),
        PushStoreError::Io(detail) => {
            eprintln!("web push storage failed: {detail}");
            crate::error(Status::SERVICE_UNAVAILABLE, "Web Push storage unavailable")
        }
    }
}

fn resolve_local_secure_origin(app: &Shared, headers: &HeaderMap, allow_host_fallback: bool) -> Option<String> {
    if headers.get_all(header::ORIGIN).iter().count() > 1 {
        return None;
    }
    if let Some(raw) = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .or_else(|| headers.get(header::REFERER).and_then(|v| v.to_str().ok()))
    {
        let parsed = Url::parse(raw).ok()?;
        let host = parsed.host_str()?;
        let secure = parsed.scheme() == "https"
            || (parsed.scheme() == "http" && matches!(host, "localhost" | "127.0.0.1" | "[::1]"));
        return secure.then(|| parsed.origin().ascii_serialization());
    }
    if !allow_host_fallback || headers.get_all(header::HOST).iter().count() != 1 {
        return None;
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok())?;
    let expected = [format!("localhost:{}", app.port), format!("127.0.0.1:{}", app.port)];
    expected.iter().any(|h| h.eq_ignore_ascii_case(host)).then(|| format!("http://{}", host.to_ascii_lowercase()))
}

fn resolve_caller(
    app: &Shared,
    principal: &Principal,
    admission: Option<&DeviceAdmission>,
    channel: Option<&tls::Channel>,
    headers: &HeaderMap,
    allow_host_fallback: bool,
) -> Result<PushCaller, Error> {
    principal.live()?;
    if headers.contains_key("x-codenomad-server-request") {
        return Err(crate::error(Status::NOT_FOUND, "Not found"));
    }
    if let Some(device) = admission {
        if app.previews.logout_epoch(device.id) != device.logout_epoch {
            return Err(crate::error(Status::UNAUTHORIZED, "This device session has ended"));
        }
        // Server-to-server paired devices never register end-user Web Push subscriptions.
        if let Some(devices) = &app.devices {
            let guard = devices.lock().unwrap();
            if guard.is_server_device(device.id) {
                return Err(crate::error(Status::NOT_FOUND, "Not found"));
            }
            if guard.paired_name(device.id).is_none() {
                return Err(crate::error(Status::UNAUTHORIZED, "This device is not paired"));
            }
        }
        let origin = channel
            .map(|c| c.origin.clone())
            .ok_or_else(|| crate::error(Status::FORBIDDEN, "Web Push requires HTTPS or Remote Control"))?;
        return Ok(PushCaller::for_device(device.id, origin));
    }
    if !app.auth.human(principal) {
        return Err(crate::error(Status::FORBIDDEN, "Web Push requires authentication"));
    }
    let origin = resolve_local_secure_origin(app, headers, allow_host_fallback)
        .ok_or_else(|| crate::error(Status::FORBIDDEN, "Web Push requires a secure origin"))?;
    let username = app.auth.default_username();
    Ok(PushCaller::for_local(username, origin))
}

async fn get_status(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    admission: Option<Extension<DeviceAdmission>>,
    channel: Option<Extension<tls::Channel>>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let caller = resolve_caller(
        &app,
        &principal,
        admission.as_ref().map(|e| &e.0),
        channel.as_ref().map(|e| &e.0),
        &headers,
        true,
    )?;
    let status = app.push.status(&caller).map_err(map_store_error)?;
    Ok(Json(json!(status)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscriptionKeysBody {
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscriptionInfoBody {
    endpoint: String,
    #[serde(default)]
    #[allow(dead_code)]
    expiration_time: Option<f64>,
    keys: SubscriptionKeysBody,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutSubscriptionBody {
    subscription: SubscriptionInfoBody,
    #[serde(default)]
    preferences: PushPreferences,
}

async fn put_subscription(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    admission: Option<Extension<DeviceAdmission>>,
    channel: Option<Extension<tls::Channel>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    let caller = resolve_caller(
        &app,
        &principal,
        admission.as_ref().map(|e| &e.0),
        channel.as_ref().map(|e| &e.0),
        &headers,
        false,
    )?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err(fastify::error(
            Status::PAYLOAD_TOO_LARGE,
            "FST_ERR_CTP_BODY_TOO_LARGE",
            "Request body is too large",
        ));
    }
    let raw = match fastify::body(&headers, &bytes)? {
        Some(fastify::Body::Json(v)) => v,
        _ => return Err(crate::error(Status::BAD_REQUEST, "JSON request body is required")),
    };
    let body: PutSubscriptionBody =
        serde_json::from_value(raw).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid push subscription"))?;
    let upsert = || {
        app.push
            .upsert_subscription(
                &caller,
                &body.subscription.endpoint,
                &body.subscription.keys.p256dh,
                &body.subscription.keys.auth,
                body.preferences.clone(),
                now_ms(),
            )
            .map_err(map_store_error)
    };
    let status = if let Some(Extension(device)) = admission {
        app.previews
            .with_logout_epoch(device.id, device.logout_epoch, upsert)
            .ok_or_else(|| crate::error(Status::UNAUTHORIZED, "This device session has ended"))??
    } else {
        upsert()?
    };
    Ok(Json(json!(status)))
}

async fn delete_subscription(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    admission: Option<Extension<DeviceAdmission>>,
    channel: Option<Extension<tls::Channel>>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let caller = resolve_caller(
        &app,
        &principal,
        admission.as_ref().map(|e| &e.0),
        channel.as_ref().map(|e| &e.0),
        &headers,
        false,
    )?;
    app.push.unsubscribe(&caller).map_err(map_store_error)?;
    Ok(Status::NO_CONTENT.into_response())
}

async fn get_route(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    admission: Option<Extension<DeviceAdmission>>,
    channel: Option<Extension<tls::Channel>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let caller = resolve_caller(
        &app,
        &principal,
        admission.as_ref().map(|e| &e.0),
        channel.as_ref().map(|e| &e.0),
        &headers,
        true,
    )?;
    if !valid_route_token(&token) {
        return Err(crate::error(Status::NOT_FOUND, "Not found"));
    }
    let resolve = || app.push.resolve_route(&caller, &token, now_ms()).map_err(map_store_error);
    let resolved = if let Some(Extension(device)) = admission {
        app.previews
            .with_logout_epoch(device.id, device.logout_epoch, resolve)
            .ok_or_else(|| crate::error(Status::UNAUTHORIZED, "This device session has ended"))??
    } else {
        resolve()?
    };
    let Some(target) = resolved else {
        return Err(crate::error(Status::NOT_FOUND, "Not found"));
    };
    Ok(Json(json!(target)))
}

/// Dispatches minimal, privacy-preserving Web Push alerts for a newly published Direct message.
/// Non-blocking: never slows down or fails `direct-publish`. Re-checks revocation and whether
/// the message is still unread/unreplied in the Direct store right before every outbound HTTP send.
pub fn notify_direct_message(app: &Shared, thread_id: &str, session_id: &str, message_id: &str) {
    if !app.direct.has_unhandled_message(thread_id, message_id) {
        return;
    }
    let event_key = format!("direct:{thread_id}:{message_id}");
    let topic = topic_header(&format!("direct:{thread_id}"));
    let target = RouteTarget {
        kind: PushAlertKind::DirectMessage,
        thread_id: Some(thread_id.to_owned()),
        workspace_id: None,
        session_id: Some(session_id.to_owned()),
        directory: None,
    };
    let tid = thread_id.to_owned();
    let mid = message_id.to_owned();
    dispatch_alert(app, PushAlertKind::DirectMessage, &event_key, &topic, &target, move |app| {
        app.direct.has_unhandled_message(&tid, &mid)
    });
}

/// Generic non-blocking alert dispatcher (used by Direct threads and future attention triggers).
pub(crate) fn dispatch_alert<F>(
    app: &Shared,
    kind: PushAlertKind,
    event_key: &str,
    topic: &str,
    target: &RouteTarget,
    still_needed: F,
) where
    F: Fn(&Shared) -> bool + Send + Sync + 'static,
{
    let ts = now_ms();
    let dispatches = match app.push.prepare_dispatches(kind, event_key, target, ts) {
        Ok(list) if !list.is_empty() => list,
        _ => return,
    };
    let check = std::sync::Arc::new(still_needed);
    let topic = topic.to_owned();
    for item in dispatches {
        let app = app.clone();
        let check = check.clone();
        let topic = topic.clone();
        tokio::spawn(async move {
            let Ok(_permit) = app.push.dispatch_slots.clone().acquire_owned().await else { return };
            dispatch_one(&app, kind, &topic, item, check.as_ref()).await;
        });
    }
}

async fn dispatch_one(
    app: &Shared,
    kind: PushAlertKind,
    topic: &str,
    item: super::store::DispatchTarget,
    still_needed: &(dyn Fn(&Shared) -> bool + Send + Sync),
) {
    // 1. Suppress if another device already replied or read the event.
    if !still_needed(app) {
        return;
    }
    // 2. Re-check subscription liveness and paired-device revocation right before network IO.
    if !app.push.subscription_still_live(&item.subscription.owner_key, &item.subscription.endpoint_hash) {
        return;
    }
    if let Some(device_id) = item.subscription.device_id
        && let Some(devices) = &app.devices
        && devices.lock().unwrap().paired_name(device_id).is_none()
    {
        app.push.revoke_device(device_id);
        return;
    }

    let Ok(endpoint) = validate_endpoint_url(&item.subscription.endpoint) else { return };
    let Ok((p256dh, auth)) = validate_subscription_keys(&item.subscription.p256dh, &item.subscription.auth) else {
        return;
    };
    let Ok(vapid) = VapidKeyPair::from_pkcs8_b64u(&item.vapid_pkcs8) else { return };
    let now_secs = now_ms() / 1000;
    let Ok(auth_header) = vapid.authorization_header(&endpoint.audience, now_secs) else { return };

    // Privacy invariant: alert payload contains NO message text, NO command output, NO IDs.
    let alert = json!({
        "v": 1,
        "kind": kind,
        "tag": topic,
        "routeToken": item.route_token,
        "ts": now_ms(),
    })
    .to_string();
    let Ok(encrypted) = encrypt_aes128gcm(alert.as_bytes(), &p256dh, &auth) else { return };

    let outcome = {
        #[cfg(test)]
        {
            if let Some(sender) = app.push.test_sender.lock().unwrap().clone() {
                sender(&endpoint, &auth_header, encrypted, Some(topic))
            } else {
                send_web_push(&endpoint, &auth_header, encrypted, Some(topic)).await
            }
        }
        #[cfg(not(test))]
        {
            send_web_push(&endpoint, &auth_header, encrypted, Some(topic)).await
        }
    };
    match outcome {
        PushSendOutcome::Delivered => {}
        PushSendOutcome::Gone => {
            app.push.remove_subscription_by_endpoint(&item.subscription.endpoint_hash);
        }
        PushSendOutcome::Transient(reason) => {
            eprintln!("web push delivery transient failure: {reason}");
        }
    }
}
