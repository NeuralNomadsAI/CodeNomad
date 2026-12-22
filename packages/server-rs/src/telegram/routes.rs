//! Host-only HTTP administration routes (`/api/telegram/*`) with `Cache-Control: no-store`.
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
    model::{
        now_ms, sanitize_label, sanitize_topic_name, validate_bot_token, validate_chat_id, validate_message_thread_id,
    },
    store::{ConfigUpdate, StoreError},
    worker::emit_status_updated,
};
use crate::{Error, Shared, auth::Principal, direct::model::valid_thread_id, shared::fastify};

const MAX_BODY_BYTES: usize = 16 * 1024;

pub fn routes() -> Router<Shared> {
    let unavailable = || async { crate::unavailable() };
    Router::new()
        .route("/api/telegram/status", get(get_status).fallback(unavailable))
        .route("/api/telegram/config", put(put_config).delete(delete_config).fallback(unavailable))
        .route("/api/telegram/pairing", post(post_pairing).delete(delete_pairing).fallback(unavailable))
        .route("/api/telegram/chats/{chatId}", delete(delete_chat).fallback(unavailable))
        .route("/api/telegram/bindings/{threadId}", put(put_binding).delete(delete_binding).fallback(unavailable))
        .route("/api/telegram/test", post(post_test).fallback(unavailable))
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
            eprintln!("telegram bridge credential store failed: {msg}");
            crate::error(Status::SERVICE_UNAVAILABLE, &msg)
        }
        StoreError::Io(detail) => {
            eprintln!("telegram bridge storage failed: {detail}");
            crate::error(Status::SERVICE_UNAVAILABLE, "Telegram bridge storage unavailable")
        }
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
    serde_json::from_value(raw).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid Telegram request payload"))
}

async fn get_status(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let status = app.telegram.status(now_ms()).map_err(map_store_error)?;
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
    default_chat_id: Option<Option<i64>>,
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

    if let Some(Some(cid)) = body.default_chat_id {
        validate_chat_id(cid).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    }

    let (verified_bot, bot_topics_enabled) = if let Some(raw_token) = body.bot_token {
        let token = validate_bot_token(&raw_token).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
        let test_base = app.telegram.test_api_base();
        let me = api::get_me(&token, test_base.as_deref()).await.map_err(map_api_error)?;
        principal.live()?;
        (Some((token, me.id, me.username.as_deref().and_then(sanitize_label))), Some(me.has_topics_enabled))
    } else {
        (None, None)
    };

    let status = app
        .telegram
        .update_config(
            ConfigUpdate {
                bot_token: verified_bot,
                bot_topics_enabled,
                enabled: body.enabled,
                auto_mirror_new_threads: body.auto_mirror_new_threads,
                default_chat_id: body.default_chat_id,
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
    app.telegram.delete_config().map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Status::NO_CONTENT.into_response())
}

async fn post_pairing(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let (challenge, status) = app.telegram.issue_pairing_code(now_ms()).map_err(map_store_error)?;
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
    app.telegram.cancel_pairing().map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Status::NO_CONTENT.into_response())
}

async fn delete_chat(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(raw_chat_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let chat_id: i64 = raw_chat_id.parse().map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid Telegram chatId"))?;
    validate_chat_id(chat_id).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    let status = app.telegram.unpair_chat(chat_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

fn map_api_error(err: ApiError) -> Error {
    match err {
        ApiError::Unauthorized(msg) | ApiError::Rejected(msg) => crate::error(Status::BAD_REQUEST, &msg),
        ApiError::Transient(msg) => crate::error(Status::BAD_GATEWAY, &msg),
        ApiError::Cancelled => crate::error(Status::SERVICE_UNAVAILABLE, "Request cancelled"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBindingBody {
    chat_id: i64,
    #[serde(default)]
    message_thread_id: Option<i64>,
    #[serde(default)]
    create_topic: bool,
    #[serde(default)]
    topic_name: Option<String>,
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
    // Verify the target thread exists in Direct store before creating a binding.
    let thread =
        app.direct.get_thread(&thread_id).map_err(|_| crate::error(Status::NOT_FOUND, "Direct thread not found"))?;
    let body: PutBindingBody = parse_json_body(&headers, &bytes)?;
    validate_chat_id(body.chat_id).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    if body.create_topic && body.message_thread_id.is_some() {
        return Err(crate::error(Status::BAD_REQUEST, "Specify either createTopic or messageThreadId, not both"));
    }
    if let Some(mtid) = body.message_thread_id {
        validate_message_thread_id(mtid).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    }

    let (message_thread_id, topic_name, expected_epoch) = if body.create_topic {
        let requested_name = body
            .topic_name
            .as_deref()
            .and_then(sanitize_topic_name)
            .or_else(|| thread.label.as_deref().and_then(sanitize_topic_name))
            .or_else(|| sanitize_topic_name(&thread.title))
            .unwrap_or_else(|| "CodeNomad".to_owned());
        let (epoch, token, is_private, topics_enabled) =
            app.telegram.topic_creation_context(body.chat_id).map_err(map_store_error)?;
        let test_base = app.telegram.test_api_base();
        if is_private && !topics_enabled {
            api::set_my_settings(&token, Some(true), Some(true), test_base.as_deref(), &principal.0)
                .await
                .map_err(map_api_error)?;
            principal.live()?;
            app.telegram.mark_bot_topics_enabled(epoch, true).map_err(map_store_error)?;
        }
        let created =
            api::create_forum_topic(&token, body.chat_id, &requested_name, test_base.as_deref(), &principal.0)
                .await
                .map_err(map_api_error)?;
        principal.live()?;
        let valid_mtid =
            validate_message_thread_id(created.message_thread_id).map_err(|m| crate::error(Status::BAD_GATEWAY, m))?;
        let final_name = sanitize_topic_name(&created.name).unwrap_or(requested_name);
        (Some(valid_mtid), Some(final_name), Some(epoch))
    } else {
        (body.message_thread_id, body.topic_name.as_deref().and_then(sanitize_topic_name), None)
    };

    let status = app
        .telegram
        .set_binding(thread_id, body.chat_id, message_thread_id, topic_name, expected_epoch, now_ms())
        .map_err(map_store_error)?;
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
    let status = app.telegram.remove_binding(&thread_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TestBody {
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    chat_id: Option<i64>,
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
    if let Some(cid) = body.chat_id {
        validate_chat_id(cid).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    }
    let target = app.telegram.resolve_test_target(body.thread_id.as_deref(), body.chat_id).map_err(map_store_error)?;
    let label = body
        .thread_id
        .as_deref()
        .and_then(|tid| app.direct.get_thread(tid).ok())
        .and_then(|t| t.label.or_else(|| (!t.title.trim().is_empty()).then_some(t.title)));
    let text = match label {
        Some(name) => format!("CodeNomad ({name}): Telegram connection test OK."),
        None => "CodeNomad: Telegram connection test OK.".to_owned(),
    };
    let test_base = app.telegram.test_api_base();
    let sent = api::send_message(
        &target.bot_token,
        SendMessageParams {
            chat_id: target.chat_id,
            message_thread_id: target.message_thread_id,
            text: &text,
            reply_to_message_id: None,
            inline_keyboard: Vec::new(),
        },
        test_base.as_deref(),
        &principal.0,
    )
    .await
    .map_err(map_api_error)?;
    principal.live()?;
    Ok(Json(json!({
        "ok": true,
        "chatId": target.chat_id,
        "messageThreadId": target.message_thread_id,
        "messageId": sent.message_id,
    })))
}
