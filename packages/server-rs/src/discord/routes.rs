//! Host-only HTTP administration routes (`/api/discord/*`) with `Cache-Control: no-store`.
//! Mounted strictly on the local loopback listener (and blocked by `is_host_only_path` on remote).
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    api::{self, ApiError, SendMessageParams},
    model::{now_ms, sanitize_label, validate_bot_token, validate_channel_id},
    store::{ConfigUpdate, StoreError},
    worker::emit_status_updated,
};
use crate::{Error, Shared, auth::Principal, direct::model::valid_thread_id, shared::fastify};

const MAX_BODY_BYTES: usize = 16 * 1024;

pub fn routes() -> Router<Shared> {
    let unavailable = || async { crate::unavailable() };
    Router::new()
        .route("/api/discord/status", get(get_status).fallback(unavailable))
        .route("/api/discord/config", put(put_config).delete(delete_config).fallback(unavailable))
        .route("/api/discord/pairing", post(post_pairing).delete(delete_pairing).fallback(unavailable))
        .route("/api/discord/channels/{channelId}", delete(delete_channel).fallback(unavailable))
        .route("/api/discord/bindings/{threadId}", put(put_binding).delete(delete_binding).fallback(unavailable))
        .route("/api/discord/test", post(post_test).fallback(unavailable))
        .layer(middleware::from_fn(apply_no_store))
}

async fn apply_no_store(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn require_local_caller(principal: &Principal, headers: &HeaderMap) -> Result<(), Error> {
    principal.live()?;
    if headers.contains_key("x-codenomad-server-request") {
        return Err(crate::error(Status::NOT_FOUND, "Not found"));
    }
    Ok(())
}

fn map_store_error(err: StoreError) -> Error {
    match err {
        StoreError::Invalid(msg) => crate::error(Status::BAD_REQUEST, msg),
        StoreError::NotFound(msg) => crate::error(Status::NOT_FOUND, msg),
        StoreError::Secret(msg) => {
            eprintln!("discord bridge credential store failed: {msg}");
            crate::error(Status::SERVICE_UNAVAILABLE, &msg)
        }
        StoreError::Io(detail) => {
            eprintln!("discord bridge storage failed: {detail}");
            crate::error(Status::SERVICE_UNAVAILABLE, "Discord bridge storage unavailable")
        }
    }
}

fn map_api_error(err: ApiError) -> Error {
    match err {
        ApiError::Unauthorized(msg) | ApiError::Rejected(msg) => crate::error(Status::BAD_REQUEST, &msg),
        ApiError::Transient(msg) => crate::error(Status::BAD_GATEWAY, &msg),
        ApiError::Cancelled => crate::error(Status::SERVICE_UNAVAILABLE, "Request cancelled"),
    }
}

fn parse_json_body<T: for<'de> Deserialize<'de>>(headers: &HeaderMap, bytes: &Bytes) -> Result<T, Error> {
    if bytes.len() > MAX_BODY_BYTES {
        return Err(fastify::error(
            Status::PAYLOAD_TOO_LARGE,
            "FST_ERR_CTP_BODY_TOO_LARGE",
            "Request body is too large",
        ));
    }
    let raw = match fastify::body(headers, bytes)? {
        Some(fastify::Body::Json(value)) => value,
        _ => return Err(crate::error(Status::BAD_REQUEST, "JSON request body is required")),
    };
    serde_json::from_value(raw).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid Discord request payload"))
}

async fn get_status(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let status = app.discord.status(now_ms()).map_err(map_store_error)?;
    Ok(Json(json!(status)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutConfigBody {
    #[serde(default)]
    bot_token: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    auto_mirror_new_threads: Option<bool>,
    /// Tri-state: omitted = keep, `Some(None)` = clear, `Some(Some(id))` = set.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    default_channel_id: Option<Option<String>>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

async fn put_config(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let body: PutConfigBody = parse_json_body(&headers, &bytes)?;

    let validated_default_channel = match body.default_channel_id {
        Some(Some(cid)) => Some(Some(validate_channel_id(&cid).map_err(|m| crate::error(Status::BAD_REQUEST, m))?)),
        Some(None) => Some(None),
        None => None,
    };

    let verified_bot = if let Some(raw_token) = body.bot_token {
        let token = validate_bot_token(&raw_token).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
        let test_base = app.discord.test_api_base();
        let me = api::get_current_user(&token, test_base.as_deref(), &principal.0).await.map_err(map_api_error)?;
        let _gateway = api::get_gateway_bot(&token, test_base.as_deref(), &principal.0).await.map_err(map_api_error)?;
        principal.live()?;
        Some((token, me.id, sanitize_label(&me.username)))
    } else {
        None
    };

    let status = app
        .discord
        .update_config(
            ConfigUpdate {
                bot_token: verified_bot,
                enabled: body.enabled,
                auto_mirror_new_threads: body.auto_mirror_new_threads,
                default_channel_id: validated_default_channel,
            },
            now_ms(),
        )
        .map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

async fn delete_config(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    require_local_caller(&principal, &headers)?;
    app.discord.delete_config().map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Status::NO_CONTENT.into_response())
}

async fn post_pairing(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let (challenge, status) = app.discord.issue_pairing_code(now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!({
        "code": challenge.code,
        "expiresAt": challenge.expires_at,
        "status": status,
    })))
}

async fn delete_pairing(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    require_local_caller(&principal, &headers)?;
    app.discord.cancel_pairing().map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Status::NO_CONTENT.into_response())
}

async fn delete_channel(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(raw_channel_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let channel_id = validate_channel_id(&raw_channel_id).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    let status = app.discord.unpair_channel(&channel_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBindingBody {
    channel_id: String,
}

async fn put_binding(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    if !valid_thread_id(&thread_id) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    let _thread =
        app.direct.get_thread(&thread_id).map_err(|_| crate::error(Status::NOT_FOUND, "Direct thread not found"))?;
    let body: PutBindingBody = parse_json_body(&headers, &bytes)?;
    let channel_id = validate_channel_id(&body.channel_id).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;

    let status = app.discord.set_binding(thread_id, channel_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

async fn delete_binding(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    if !valid_thread_id(&thread_id) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    let status = app.discord.remove_binding(&thread_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TestBody {
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    channel_id: Option<String>,
}

async fn post_test(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let body: TestBody = if bytes.is_empty() { TestBody::default() } else { parse_json_body(&headers, &bytes)? };
    if let Some(ref tid) = body.thread_id
        && !valid_thread_id(tid)
    {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    let validated_channel = match body.channel_id.as_deref() {
        Some(cid) => Some(validate_channel_id(cid).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
        None => None,
    };
    let target = app
        .discord
        .resolve_test_target(body.thread_id.as_deref(), validated_channel.as_deref())
        .map_err(map_store_error)?;
    let label = body
        .thread_id
        .as_deref()
        .and_then(|tid| app.direct.get_thread(tid).ok())
        .and_then(|t| t.label.or_else(|| (!t.title.trim().is_empty()).then_some(t.title)));
    let text = match label {
        Some(name) => format!("CodeNomad ({name}): Discord connection test OK."),
        None => "CodeNomad: Discord connection test OK.".to_owned(),
    };
    let test_base = app.discord.test_api_base();
    let sent = api::send_message(
        &target.bot_token,
        SendMessageParams { channel_id: &target.channel_id, content: &text, reply_to_message_id: None, buttons: &[] },
        test_base.as_deref(),
        &principal.0,
    )
    .await
    .map_err(map_api_error)?;
    principal.live()?;
    Ok(Json(json!({
        "ok": true,
        "channelId": target.channel_id,
        "messageId": sent.id,
    })))
}
