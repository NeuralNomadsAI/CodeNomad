//! Authenticated user HTTP routes (`/api/direct/*`) and loopback plugin bridge modes
//! (`direct-probe`, `direct-publish`, `direct-read`).
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    delivery, forms,
    model::{
        Choice, DirectThread, MAX_CLIENT_MESSAGE_ID_CHARS, MAX_LABEL_CHARS, MAX_TEXT_CHARS, MAX_TITLE_CHARS,
        MessageKind, ReplyFile, SourceRef, describe_file, now_ms, sanitize_line, sanitize_text, valid_message_id,
        valid_mission_id, valid_thread_id, valid_token, validate_choices, validate_source_ref,
    },
    store::{PublishInput, PublishOutcome, ReplyInput, StoreError},
};
use crate::{
    Error, Shared,
    auth::{Principal, remote::DeviceAdmission},
    shared::fastify,
};

const MAX_BODY_BYTES: usize = 64 * 1024;

pub fn routes() -> Router<Shared> {
    let unavailable = || async { crate::unavailable() };
    Router::new()
        .route("/api/direct/threads", get(list_threads).fallback(unavailable))
        .route("/api/direct/threads/{id}", get(get_thread).fallback(unavailable))
        .route(
            "/api/direct/threads/{id}/replies",
            // Attached files travel in the body, under the composer's prompt bound.
            post(post_reply).layer(DefaultBodyLimit::max(crate::opencode::prompt::BODY_LIMIT)).fallback(unavailable),
        )
        .route("/api/direct/threads/{id}/read", post(post_read).fallback(unavailable))
        .route("/api/direct/threads/{id}/forms/{form}/reply", post(post_form_reply).fallback(unavailable))
        .route("/api/direct/threads/{id}/forms/{form}", delete(delete_form).fallback(unavailable))
        .layer(middleware::from_fn(apply_no_store))
}

async fn apply_no_store(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) fn map_store_error(err: StoreError) -> Error {
    match err {
        StoreError::NotFound(msg) => crate::error(Status::NOT_FOUND, msg),
        StoreError::Forbidden(msg) => crate::error(Status::FORBIDDEN, msg),
        StoreError::Invalid(msg) => crate::error(Status::BAD_REQUEST, msg),
        StoreError::Conflict(msg) => crate::error(Status::CONFLICT, msg),
        StoreError::Io(detail) => {
            eprintln!("direct thread storage failed: {detail}");
            crate::error(Status::INTERNAL_SERVER_ERROR, "Direct thread storage failed")
        }
    }
}

pub(super) fn emit_thread_updated(app: &Shared, thread: &DirectThread) {
    app.emit(json!({
        "type": "direct.threadUpdated",
        "threadId": thread.id,
        "updatedAt": thread.updated_at,
        "unreadCount": thread.unread_count,
        "needsReply": thread.needs_reply,
    }));
}

/// Tells every client, device and messenger about a new agent message.
///
/// Messengers skip question forms: a chat reply there is a message, not an answer to the form.
pub(super) fn announce_agent_message(app: &Shared, outcome: &PublishOutcome) {
    let (thread, message) = (&outcome.thread, &outcome.message);
    emit_thread_updated(app, thread);
    app.direct.arrived(&thread.id);
    crate::push::notify_direct_message(app, &thread.id, &thread.target.session_id, &message.id);
    notify_messengers(app, &thread.id, &message.id);
}

pub(super) fn notify_messengers(app: &Shared, thread_id: &str, message_id: &str) {
    app.telegram.notify_direct_message(thread_id.to_owned(), message_id.to_owned());
    app.discord.notify_direct_message(thread_id.to_owned(), message_id.to_owned());
    app.slack.notify_direct_message(thread_id.to_owned(), message_id.to_owned());
}

async fn list_threads(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    let threads = app.direct.list_summaries().map_err(map_store_error)?;
    Ok(Json(json!({ "threads": threads })))
}

async fn get_thread(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    if !valid_thread_id(&id) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    let thread = app.direct.get_thread(&id).map_err(map_store_error)?;
    Ok(Json(json!({ "thread": thread })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReplyBody {
    client_message_id: String,
    text: String,
    #[serde(default)]
    files: Vec<ReplyFile>,
    #[serde(default)]
    in_reply_to: Option<String>,
    #[serde(default)]
    choice_id: Option<String>,
    #[serde(default)]
    source_ref: Option<SourceRef>,
}

#[derive(Deserialize)]
struct ReplyQuery {
    /// The answer will be read aloud.
    #[serde(default)]
    spoken: bool,
}

pub struct SubmitReplyOutcome {
    pub thread: DirectThread,
    pub message: super::model::DirectMessage,
    pub deduplicated: bool,
}

/// Shared idempotent human-reply submission path used by both `/api/direct/threads/{id}/replies`
/// and external bridges (such as the native Telegram bridge). Enforces per-(thread, clientMessageId)
/// singleflight serialization, detached OpenCode delivery with full proxy guards, SSE fan-out,
/// and outbound bridge mirroring for non-Telegram replies.
pub async fn submit_user_reply(
    app: &Shared,
    principal: &Principal,
    input: ReplyInput,
) -> Result<SubmitReplyOutcome, Error> {
    submit_reply(app, principal, input, Vec::new(), false).await
}

async fn submit_reply(
    app: &Shared,
    principal: &Principal,
    input: ReplyInput,
    files: Vec<ReplyFile>,
    spoken: bool,
) -> Result<SubmitReplyOutcome, Error> {
    let attached = files
        .iter()
        .map(describe_file)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|msg| crate::error(Status::BAD_REQUEST, msg))?;
    let lock = app.direct.reply_lock(&input.thread_id, &input.client_message_id);
    let guard = lock.lock_owned().await;
    principal.live()?;

    let ts = now_ms();
    let prepared = app.direct.prepare_user_reply(input, attached, ts).map_err(map_store_error)?;

    if prepared.already_delivered {
        principal.live()?;
        return Ok(SubmitReplyOutcome { thread: prepared.thread, message: prepared.message, deduplicated: true });
    }

    // Detach delivery from HTTP request cancellation so a client disconnect mid-flight cannot
    // tear down the OpenCode prompt or leave delivery status unrecorded.
    let task_app = app.clone();
    let task_principal = principal.clone();
    let task_thread = prepared.thread.clone();
    let task_msg = prepared.message.clone();
    let task_choice_label = prepared.choice_label.clone();
    let needs_reconcile = prepared.needs_reconcile;
    let (delivery_res, reconciled) = tokio::spawn(async move {
        let _guard = guard;
        let outcome = delivery::deliver_reply(
            &task_app,
            &task_principal,
            &task_thread,
            &task_msg,
            files,
            task_choice_label.as_deref(),
            spoken,
            needs_reconcile,
        )
        .await;
        let reconciled = outcome.as_ref().is_ok_and(|o| o.reconciled);
        let finished = task_app.direct.finish_delivery(&task_thread.id, &task_msg.id, outcome.map(|_| now_ms()));
        if let Ok((ref thread, ref message)) = finished {
            emit_thread_updated(&task_app, thread);
            if message.delivery.as_ref().is_some_and(|d| d.status == super::model::DeliveryStatus::Delivered)
                && !super::bridge_common::is_external_bridge_device(message.device_id.as_deref())
            {
                notify_messengers(&task_app, &thread.id, &message.id);
            }
        }
        (finished, reconciled)
    })
    .await
    .map_err(|_| crate::error(Status::INTERNAL_SERVER_ERROR, "Direct reply delivery task failed"))?;

    principal.live()?;
    let (thread, message) = delivery_res.map_err(map_store_error)?;
    Ok(SubmitReplyOutcome { thread, message, deduplicated: reconciled })
}

async fn post_reply(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    admission: Option<Extension<DeviceAdmission>>,
    Path(id): Path<String>,
    Query(query): Query<ReplyQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    if !valid_thread_id(&id) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    let raw = match fastify::body(&headers, &bytes)? {
        Some(fastify::Body::Json(value)) => value,
        _ => return Err(crate::error(Status::BAD_REQUEST, "JSON request body is required")),
    };
    // Up to 32 MiB, not to be held through the delivery.
    drop(bytes);
    // The composer's limits on the number and size of attached files.
    crate::opencode::prompt::budget(&raw)?;
    let parsed: ReplyBody =
        serde_json::from_value(raw).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid reply payload"))?;

    let client_message_id = parsed.client_message_id.trim().to_owned();
    if !valid_token(&client_message_id, MAX_CLIENT_MESSAGE_ID_CHARS) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid clientMessageId"));
    }
    let text = if parsed.text.trim().is_empty() && !parsed.files.is_empty() {
        String::new()
    } else {
        sanitize_text(&parsed.text, MAX_TEXT_CHARS).map_err(|msg| crate::error(Status::BAD_REQUEST, msg))?
    };
    let in_reply_to = match parsed.in_reply_to {
        Some(mid) => {
            let trimmed = mid.trim().to_owned();
            if !valid_message_id(&trimmed) {
                return Err(crate::error(Status::BAD_REQUEST, "Invalid inReplyTo message ID"));
            }
            Some(trimmed)
        }
        None => None,
    };
    let choice_id = parsed.choice_id.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
    let source_ref = match parsed.source_ref {
        Some(sr) => Some(validate_source_ref(sr).map_err(|msg| crate::error(Status::BAD_REQUEST, msg))?),
        None => None,
    };
    let device_id = admission.map(|Extension(a)| a.id.to_string());

    let outcome = submit_reply(
        &app,
        &principal,
        ReplyInput { thread_id: id, text, in_reply_to, choice_id, source_ref, client_message_id, device_id },
        parsed.files,
        query.spoken,
    )
    .await?;
    Ok(Json(json!({
        "thread": outcome.thread,
        "message": outcome.message,
        "deduplicated": outcome.deduplicated,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormReplyBody {
    answer: serde_json::Map<String, Value>,
}

async fn post_form_reply(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, form)): Path<(String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    let invalid = || crate::error(Status::BAD_REQUEST, "Invalid question reply");
    let Some(fastify::Body::Json(raw)) = fastify::body(&headers, &bytes)? else { return Err(invalid()) };
    let body: FormReplyBody = serde_json::from_value(raw).map_err(|_| invalid())?;
    let thread = forms::respond(&app, &principal, &id, &form, Some(Value::Object(body.answer))).await?;
    Ok(Json(json!({ "thread": thread })))
}

async fn delete_form(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, form)): Path<(String, String)>,
) -> Result<Json<Value>, Error> {
    let thread = forms::respond(&app, &principal, &id, &form, None).await?;
    Ok(Json(json!({ "thread": thread })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadBody {
    #[serde(default)]
    message_id: Option<String>,
}

async fn post_read(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    if !valid_thread_id(&id) {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid direct thread ID"));
    }
    if bytes.len() > MAX_BODY_BYTES {
        return Err(fastify::error(
            Status::PAYLOAD_TOO_LARGE,
            "FST_ERR_CTP_BODY_TOO_LARGE",
            "Request body is too large",
        ));
    }
    let body: ReadBody = match fastify::body(&headers, &bytes)? {
        None => ReadBody::default(),
        Some(fastify::Body::Json(value)) => {
            serde_json::from_value(value).map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid read payload"))?
        }
        _ => return Err(crate::error(Status::BAD_REQUEST, "Invalid read payload")),
    };
    let message_id = match body.message_id {
        Some(mid) => {
            let trimmed = mid.trim().to_owned();
            if !valid_message_id(&trimmed) {
                return Err(crate::error(Status::BAD_REQUEST, "Invalid messageId"));
            }
            Some(trimmed)
        }
        None => None,
    };
    let (thread, changed) = app.direct.mark_read(&id, message_id.as_deref()).map_err(map_store_error)?;
    if changed {
        emit_thread_updated(&app, &thread);
    }
    Ok(Json(json!({ "thread": thread })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BridgePublishCommand {
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    mission_id: Option<String>,
    #[serde(default)]
    kind: Option<MessageKind>,
    text: String,
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    source_ref: Option<SourceRef>,
    #[serde(default)]
    client_message_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BridgeReadCommand {
    #[serde(default)]
    thread_id: Option<String>,
}

/// Loopback automation bridge handler for `direct-publish` and `direct-read`.
/// Canonical identity is always `session` (OpenCode's `ctx.sessionID`), verified live and owned.
pub async fn bridge(app: &Shared, mode: &str, session: &str, command: Option<Value>) -> Result<Json<Value>, Error> {
    if !matches!(mode, "direct-publish" | "direct-read") {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid automation bridge request"));
    }
    let directory = delivery::verify_owned_session(app, session).await?;
    match mode {
        "direct-read" => {
            let cmd: BridgeReadCommand = match command {
                None | Some(Value::Null) => BridgeReadCommand::default(),
                Some(v) => serde_json::from_value(v)
                    .map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid direct-read command"))?,
            };
            let thread_id = match cmd.thread_id {
                Some(tid) => {
                    let trimmed = tid.trim().to_owned();
                    if !valid_thread_id(&trimmed) {
                        return Err(crate::error(Status::BAD_REQUEST, "Invalid threadId"));
                    }
                    Some(trimmed)
                }
                None => None,
            };
            let threads = app.direct.list_for_session(session, thread_id.as_deref()).map_err(map_store_error)?;
            Ok(Json(json!({ "result": { "threads": threads } })))
        }
        "direct-publish" => {
            let cmd: BridgePublishCommand = serde_json::from_value(command.unwrap_or(Value::Null))
                .map_err(|_| crate::error(Status::BAD_REQUEST, "Invalid direct-publish command"))?;
            let thread_id = match cmd.thread_id {
                Some(tid) => {
                    let trimmed = tid.trim().to_owned();
                    if !valid_thread_id(&trimmed) {
                        return Err(crate::error(Status::BAD_REQUEST, "Invalid threadId"));
                    }
                    Some(trimmed)
                }
                None => None,
            };
            let mission_id = match cmd.mission_id {
                Some(mid) => {
                    let trimmed = mid.trim().to_owned();
                    if !valid_mission_id(&trimmed) {
                        return Err(crate::error(Status::BAD_REQUEST, "Invalid missionId"));
                    }
                    Some(trimmed)
                }
                None => None,
            };
            let title = match cmd.title {
                Some(t) if !t.trim().is_empty() => {
                    Some(sanitize_line(&t, MAX_TITLE_CHARS).map_err(|m| crate::error(Status::BAD_REQUEST, m))?)
                }
                _ => None,
            };
            let label = match cmd.label {
                Some(l) if !l.trim().is_empty() => {
                    Some(sanitize_line(&l, MAX_LABEL_CHARS).map_err(|m| crate::error(Status::BAD_REQUEST, m))?)
                }
                _ => None,
            };
            let kind = cmd.kind.unwrap_or(MessageKind::Update);
            if !kind.is_agent_kind() {
                return Err(crate::error(Status::BAD_REQUEST, "Agent messages cannot use kind=reply"));
            }
            let text = sanitize_text(&cmd.text, MAX_TEXT_CHARS).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
            let choices = validate_choices(cmd.choices).map_err(|m| crate::error(Status::BAD_REQUEST, m))?;
            let source_ref = match cmd.source_ref {
                Some(sr) => Some(validate_source_ref(sr).map_err(|m| crate::error(Status::BAD_REQUEST, m))?),
                None => None,
            };
            let client_message_id = match cmd.client_message_id {
                Some(cid) => {
                    let trimmed = cid.trim().to_owned();
                    if !valid_token(&trimmed, MAX_CLIENT_MESSAGE_ID_CHARS) {
                        return Err(crate::error(Status::BAD_REQUEST, "Invalid clientMessageId"));
                    }
                    Some(trimmed)
                }
                None => None,
            };
            let outcome = app
                .direct
                .publish_agent_message(
                    PublishInput {
                        thread_id,
                        target: super::model::ThreadTarget { session_id: session.to_owned(), directory, mission_id },
                        title,
                        label,
                        kind,
                        text,
                        choices,
                        source_ref,
                        client_message_id,
                        form: None,
                    },
                    now_ms(),
                )
                .map_err(map_store_error)?;
            if !outcome.deduplicated {
                announce_agent_message(app, &outcome);
            }
            Ok(Json(json!({
                "result": {
                    "thread": outcome.thread,
                    "message": outcome.message,
                    "deduplicated": outcome.deduplicated,
                }
            })))
        }
        _ => unreachable!(),
    }
}
