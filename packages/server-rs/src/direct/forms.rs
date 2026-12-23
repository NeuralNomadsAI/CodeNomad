//! Native question forms in Direct: one card per OpenCode request, answered under its own form ID.
//!
//! OpenCode owns the form. A card only mirrors its state, which is read back from OpenCode
//! before publishing, after publishing and before answering, so an event missed during a
//! reconnection never leaves a settled question open.
use std::{sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};

use super::{
    delivery,
    model::{DirectThread, FormCard, FormStatus, MAX_TEXT_CHARS, MAX_TITLE_CHARS, MessageKind, ThreadTarget, now_ms},
    routes,
    store::PublishInput,
};
use crate::{
    App, Error, Shared,
    auth::Principal,
    opencode::{Endpoint, read_json, valid_id},
};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Forms above this size stay in the conversation: 128 threads share a 4 MiB store.
const MAX_FORM_BYTES: usize = 128 * 1024;

/// Follows `form.*` events of the server's own OpenCode connection, with or without an open window.
pub(crate) fn observe(app: &Shared, endpoint: &Arc<Endpoint>, event: &Value) {
    let data = &event["data"];
    match event["type"].as_str() {
        Some("form.created") => {
            let Some(card) = card(&data["form"]) else { return };
            let (app, endpoint) = (app.clone(), endpoint.clone());
            tokio::spawn(async move { publish(&app, &endpoint, card).await });
        }
        Some(kind @ ("form.replied" | "form.cancelled")) => {
            let Some(id) = data["id"].as_str() else { return };
            let status = if kind == "form.replied" { FormStatus::Answered } else { FormStatus::Cancelled };
            settle(app, id, status, data.get("answer").filter(|v| v.is_object()).cloned());
        }
        Some("session.deleted") => {
            for (session, form) in app.direct.pending_forms() {
                if data["sessionID"] == session.as_str() {
                    settle(app, &form, FormStatus::Cancelled, None);
                }
            }
        }
        _ => {}
    }
}

/// Settles the cards whose form ended while the server was away from OpenCode.
pub(crate) async fn reconcile(app: Shared, endpoint: Arc<Endpoint>) {
    for (session, form) in app.direct.pending_forms() {
        if let Ok((status, answer)) = read_state(&app, &endpoint, &session, &form).await {
            settle(&app, &form, status, answer);
        }
    }
}

fn card(row: &Value) -> Option<FormCard> {
    let id = row["id"].as_str().filter(|id| valid_id(id) && id.len() <= 120)?;
    let session = row["sessionID"].as_str().filter(|id| *id != "global" && valid_id(id))?;
    let fields = row["fields"].as_array().filter(|fields| !fields.is_empty())?;
    if row["metadata"]["kind"] != "question" || row.to_string().len() > MAX_FORM_BYTES {
        return None;
    }
    Some(FormCard {
        id: id.to_owned(),
        session_id: session.to_owned(),
        title: row["title"].as_str().unwrap_or_default().to_owned(),
        fields: fields.clone(),
        status: FormStatus::Pending,
        answer: None,
    })
}

async fn publish(app: &Shared, endpoint: &Arc<Endpoint>, card: FormCard) {
    let (form, session) = (card.id.clone(), card.session_id.clone());
    let Ok((_, owned, record)) = delivery::verify_owned_session_at(app, endpoint, &session).await else { return };
    if !matches!(read_state(app, endpoint, &session, &form).await, Ok((FormStatus::Pending, _))) {
        return;
    }
    // An existing thread keeps the name its agent chose.
    let known = app.direct.list_for_session(&session, None).is_ok_and(|threads| !threads.is_empty());
    let title = record["title"].as_str().map(one_line).filter(|title| !known && !title.is_empty());
    let input = PublishInput {
        thread_id: None,
        target: ThreadTarget { session_id: session.clone(), directory: owned.directory, mission_id: None },
        title,
        label: None,
        kind: MessageKind::Question,
        text: summary(&card),
        choices: Vec::new(),
        source_ref: None,
        client_message_id: Some(format!("form:{form}")),
        form: Some(card),
    };
    match app.direct.publish_agent_message(input, now_ms()) {
        Ok(outcome) if !outcome.deduplicated => routes::announce_agent_message(app, &outcome),
        Ok(_) => {}
        Err(err) => eprintln!("direct question card failed: {err:?}"),
    }
    // The answer may have landed between the first read and the publication.
    for _ in 0..3 {
        if let Ok((status, answer)) = read_state(app, endpoint, &session, &form).await {
            settle(app, &form, status, answer);
            return;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn settle(app: &Shared, form: &str, status: FormStatus, answer: Option<Value>) {
    if status == FormStatus::Pending {
        return;
    }
    // A larger answer stays in the conversation; the card still closes.
    let answer = answer.filter(|answer| answer.to_string().len() <= MAX_FORM_BYTES);
    match app.direct.settle_form(form, status, answer) {
        Ok(Some(thread)) => {
            app.direct.form_drafts.lock().unwrap().retain(|(_, id), _| id != form);
            routes::emit_thread_updated(app, &thread);
            let card = thread.messages.iter().find(|m| m.form.as_ref().is_some_and(|card| card.id == form));
            if let Some(message) = card {
                routes::notify_messengers(app, &thread.id, &message.id);
            }
        }
        Ok(None) => {}
        Err(err) => eprintln!("direct question card update failed: {err:?}"),
    }
}

/// The form's state in OpenCode. A form OpenCode no longer knows can't be answered: it is cancelled.
async fn read_state(
    app: &App,
    endpoint: &Endpoint,
    session: &str,
    form: &str,
) -> Result<(FormStatus, Option<Value>), Error> {
    let failed = || crate::error(Status::SERVICE_UNAVAILABLE, "Question state is unavailable");
    let response = app
        .native
        .request_at(endpoint, Method::GET, &format!("/api/session/{session}/form/{form}"))
        .timeout(READ_TIMEOUT)
        .send()
        .await
        .map_err(|_| failed())?;
    let status = response.status();
    let body = read_json(response, 2 * 1024 * 1024).await.map_err(|_| failed())?;
    if status == Status::NOT_FOUND
        && matches!(body["_tag"].as_str(), Some("FormNotFoundError" | "SessionNotFoundError"))
    {
        return Ok((FormStatus::Cancelled, None));
    }
    let row = &body["data"];
    if !status.is_success() || row["id"] != form || row["sessionID"] != session {
        return Err(failed());
    }
    match row["state"]["status"].as_str() {
        Some("pending") => Ok((FormStatus::Pending, None)),
        Some("cancelled") => Ok((FormStatus::Cancelled, None)),
        Some("answered") => Ok((FormStatus::Answered, row["state"].get("answer").cloned())),
        Some(_) => Err(failed()),
        None => Err(failed()),
    }
}

/// Answers the exact form of a card, or dismisses it without an `answer`.
pub async fn respond(
    app: &Shared,
    principal: &Principal,
    thread: &str,
    form: &str,
    answer: Option<Value>,
) -> Result<DirectThread, Error> {
    principal.live()?;
    let card = app.direct.form_card(thread, form).map_err(routes::map_store_error)?;
    let settled = || crate::error(Status::CONFLICT, "Question is already settled");
    if card.status != FormStatus::Pending {
        return Err(settled());
    }
    let endpoint =
        app.native.endpoint().ok_or_else(|| crate::error(Status::SERVICE_UNAVAILABLE, "OpenCode is unavailable"))?;
    let (current, recorded) = read_state(app, &endpoint, &card.session_id, form).await?;
    if current != FormStatus::Pending {
        settle(app, form, current, recorded);
        return Err(settled());
    }

    // A disconnecting client must not cut the answer off from its card.
    let (task_app, task_principal) = (app.clone(), principal.clone());
    tokio::spawn(async move {
        let app = task_app;
        let (method, route, payload, status) = match &answer {
            Some(answer) => {
                (Method::POST, format!("form/{}/reply", card.id), json!({ "answer": answer }), FormStatus::Answered)
            }
            None => (Method::DELETE, format!("form/{}", card.id), Value::Null, FormStatus::Cancelled),
        };
        let sent = delivery::send_guarded(
            &app,
            &endpoint,
            &task_principal,
            &card.session_id,
            method,
            &route,
            &payload,
            || Ok(()),
        )
        .await;
        match sent {
            Ok(()) => settle(&app, &card.id, status, answer),
            Err(detail) => {
                // Only OpenCode knows whether a lost response was recorded, or another device answered first.
                let (now, recorded) = read_state(&app, &endpoint, &card.session_id, &card.id)
                    .await
                    .unwrap_or((FormStatus::Pending, None));
                settle(&app, &card.id, now, recorded);
                let status = if now == FormStatus::Pending { Status::BAD_GATEWAY } else { Status::CONFLICT };
                return Err(crate::error(status, &detail));
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| crate::error(Status::INTERNAL_SERVER_ERROR, "Question reply task failed"))??;
    principal.live()?;
    app.direct.get_thread(thread).map_err(routes::map_store_error)
}

fn one_line(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    text.trim().chars().take(MAX_TITLE_CHARS).collect()
}

/// Plain text of the questions, for the inbox preview and notifications.
fn summary(card: &FormCard) -> String {
    let mut lines = Vec::new();
    for field in card.fields.iter().filter(|field| field["hidden"] != true) {
        let text = |key: &str| field[key].as_str().map(str::trim).filter(|text| !text.is_empty());
        lines.extend(text("description").or_else(|| text("title")).map(str::to_owned));
        for option in field["options"].as_array().into_iter().flatten() {
            let label = option["label"].as_str().or_else(|| option["value"].as_str());
            lines.extend(label.map(|label| format!("• {label}")));
        }
    }
    if lines.is_empty() {
        lines.push(card.title.clone());
    }
    let text: String =
        lines.join("\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).take(MAX_TEXT_CHARS).collect();
    if text.trim().is_empty() { "?".to_owned() } else { text }
}
