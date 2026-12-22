//! Host-only HTTP administration routes (`/api/slack/*`) with `Cache-Control: no-store`.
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
    api::{self, ApiError, PostMessageParams},
    model::{now_ms, sanitize_label, validate_app_token, validate_bot_token, validate_channel_id, validate_thread_ts},
    store::{ConfigUpdate, StoreError, VerifiedBot},
    worker::emit_status_updated,
};
use crate::{Error, Shared, auth::Principal, direct::model::valid_thread_id, shared::fastify};

const MAX_BODY_BYTES: usize = 16 * 1024;

pub fn routes() -> Router<Shared> {
    let unavailable = || async { crate::unavailable() };
    Router::new()
        .route("/api/slack/status", get(get_status).fallback(unavailable))
        .route("/api/slack/config", put(put_config).delete(delete_config).fallback(unavailable))
        .route("/api/slack/pairing", post(post_pairing).delete(delete_pairing).fallback(unavailable))
        .route("/api/slack/channels/{channelId}", delete(delete_channel).fallback(unavailable))
        .route("/api/slack/bindings/{threadId}", put(put_binding).delete(delete_binding).fallback(unavailable))
        .route("/api/slack/test", post(post_test).fallback(unavailable))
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
            eprintln!("slack bridge credential store failed: {msg}");
            crate::error(Status::SERVICE_UNAVAILABLE, &msg)
        }
        StoreError::Io(detail) => {
            eprintln!("slack bridge storage failed: {detail}");
            crate::error(Status::SERVICE_UNAVAILABLE, "Slack bridge storage unavailable")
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
    serde_json::from_value(raw).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid Slack request payload"))
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

async fn get_status(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let status = app.slack.status(now_ms()).map_err(map_store_error)?;
    Ok(Json(json!(status)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutConfigBody {
    #[serde(default)]
    bot_token: Option<String>,
    #[serde(default)]
    app_token: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    auto_mirror_new_threads: Option<bool>,
    /// Tri-state: omitted = keep, `Some(None)` = clear, `Some(Some(id))` = set.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    default_channel_id: Option<Option<String>>,
}

async fn put_config(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let body: PutConfigBody = parse_json_body(&headers, &bytes)?;

    let default_channel_id = match body.default_channel_id {
        Some(Some(raw)) => Some(Some(validate_channel_id(&raw).map_err(|m| crate::error(Status::BAD_REQUEST, m))?)),
        Some(None) => Some(None),
        None => None,
    };

    let raw_bot = match body.bot_token {
        Some(raw) => Some(validate_bot_token(&raw).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
        None => None,
    };
    let raw_app = match body.app_token {
        Some(raw) => Some(validate_app_token(&raw).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
        None => None,
    };
    app.slack.preflight_config_tokens(raw_bot.is_some(), raw_app.is_some(), body.enabled).map_err(map_store_error)?;

    let test_base = app.slack.test_api_base();
    let verified_bot = if let Some(token) = raw_bot {
        let info = api::auth_test(&token, test_base.as_deref(), &principal.0).await.map_err(map_api_error)?;
        principal.live()?;
        Some(VerifiedBot {
            token,
            team_id: info.team_id,
            team_name: info.team_name,
            bot_user_id: info.bot_user_id,
            bot_id: info.bot_id,
        })
    } else {
        None
    };

    let verified_app = if let Some(token) = raw_app {
        let _ = api::open_socket_connection(&token, test_base.as_deref(), &principal.0).await.map_err(map_api_error)?;
        principal.live()?;
        Some(token)
    } else {
        None
    };

    let status = app
        .slack
        .update_config(
            ConfigUpdate {
                bot: verified_bot,
                app_token: verified_app,
                enabled: body.enabled,
                auto_mirror_new_threads: body.auto_mirror_new_threads,
                default_channel_id,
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
    app.slack.delete_config().map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Status::NO_CONTENT.into_response())
}

async fn post_pairing(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    require_local_caller(&principal, &headers)?;
    let (challenge, status) = app.slack.issue_pairing_code(now_ms()).map_err(map_store_error)?;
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
    app.slack.cancel_pairing().map_err(map_store_error)?;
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
    let status = app.slack.unpair_channel(&channel_id, now_ms()).map_err(map_store_error)?;
    emit_status_updated(&app);
    Ok(Json(json!(status)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBindingBody {
    channel_id: String,
    #[serde(default)]
    thread_ts: Option<String>,
    #[serde(default)]
    create_thread: bool,
    #[serde(default)]
    thread_label: Option<String>,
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
    let thread =
        app.direct.get_thread(&thread_id).map_err(|_| crate::error(Status::NOT_FOUND, "Direct thread not found"))?;
    let body: PutBindingBody = parse_json_body(&headers, &bytes)?;
    let channel_id = validate_channel_id(&body.channel_id).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
    if body.create_thread && body.thread_ts.is_some() {
        return Err(crate::error(Status::BAD_REQUEST, "Specify either createThread or threadTs, not both"));
    }
    let explicit_ts = match body.thread_ts.as_deref() {
        Some(raw) => Some(validate_thread_ts(raw).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
        None => None,
    };

    let (thread_ts, thread_label, expected_epoch) = if body.create_thread {
        let label = body
            .thread_label
            .as_deref()
            .and_then(sanitize_label)
            .or_else(|| thread.label.as_deref().and_then(sanitize_label))
            .or_else(|| sanitize_label(&thread.title))
            .unwrap_or_else(|| "CodeNomad".to_owned());
        let (epoch, bot_token) = app.slack.thread_creation_context(&channel_id).map_err(map_store_error)?;
        let header_text = format!("CodeNomad · {label}");
        let test_base = app.slack.test_api_base();
        let posted = api::post_message(
            &bot_token,
            PostMessageParams { channel_id: &channel_id, thread_ts: None, text: &header_text, buttons: &[] },
            test_base.as_deref(),
            &principal.0,
        )
        .await
        .map_err(map_api_error)?;
        principal.live()?;
        let valid_ts = validate_thread_ts(&posted.ts).map_err(|m| crate::error(Status::BAD_GATEWAY, m))?;
        (Some(valid_ts), Some(label), Some(epoch))
    } else {
        (explicit_ts, body.thread_label.as_deref().and_then(sanitize_label), None)
    };

    let status = app
        .slack
        .set_binding(thread_id, channel_id, thread_ts, thread_label, expected_epoch, now_ms())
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
    let status = app.slack.remove_binding(&thread_id, now_ms()).map_err(map_store_error)?;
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
    let channel_id = match body.channel_id.as_deref() {
        Some(raw) => Some(validate_channel_id(raw).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
        None => None,
    };
    let target =
        app.slack.resolve_test_target(body.thread_id.as_deref(), channel_id.as_deref()).map_err(map_store_error)?;
    let label = body
        .thread_id
        .as_deref()
        .and_then(|tid| app.direct.get_thread(tid).ok())
        .and_then(|t| t.label.or_else(|| (!t.title.trim().is_empty()).then_some(t.title)));
    let text = match label {
        Some(name) => format!("CodeNomad ({name}): Slack connection test OK."),
        None => "CodeNomad: Slack connection test OK.".to_owned(),
    };
    let test_base = app.slack.test_api_base();
    let posted = api::post_message(
        &target.bot_token,
        PostMessageParams {
            channel_id: &target.channel_id,
            thread_ts: target.thread_ts.as_deref(),
            text: &text,
            buttons: &[],
        },
        test_base.as_deref(),
        &principal.0,
    )
    .await
    .map_err(map_api_error)?;
    principal.live()?;
    Ok(Json(json!({
        "ok": true,
        "channelId": target.channel_id,
        "threadTs": target.thread_ts,
        "messageTs": posted.ts,
    })))
}
