//! Validation and control helpers for Mission `start` / `resume` with an optional user message.
use std::sync::Arc;

use axum::http::{Method, StatusCode as Status};
use codenomad_missions::{Mission, Owed, Stop, Store, continue_text, resume_message_id};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Record, now, observe, rpc::refused, with};
use crate::{App, Error, auth::Principal, error, opencode_wire::Endpoint};

const MAX_MESSAGE_UTF16: usize = 8000;

/// Extracts and validates an optional `message` attached to a `start` or `resume` control action.
pub(super) fn parse_control_message(input: &Value, action: &str) -> Result<Option<String>, Error> {
    let Some(raw) = input.get("message") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    if !matches!(action, "start" | "resume") {
        return Err(error(Status::BAD_REQUEST, "Mission control message is only valid for start or resume"));
    }
    let Some(text) = raw.as_str() else {
        return Err(error(Status::BAD_REQUEST, "Mission control message must be a string"));
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > MAX_MESSAGE_UTF16 {
        return Err(error(Status::BAD_REQUEST, "Invalid Mission control message length"));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Resumes a Mission and the sub-Missions paused with it, optionally delivering `message` cleanly.
pub(super) async fn resume(
    app: &App,
    endpoint: &Arc<Endpoint>,
    record: &Record,
    seen: Option<i64>,
    mission: Mission,
    message: Option<String>,
) -> Result<(), Error> {
    let (id, session) = (mission.id.clone(), mission.session);
    let known = id.clone();
    let mut passes = with(record, move |store| match store.current_pass(&known)? {
        Some(pass) => Ok([store.held(&pass.id)?, vec![(pass.id, session)]].concat()),
        None => Ok(vec![]),
    })
    .await
    .map_err(refused)?;
    if message.is_some() && passes.is_empty() {
        return Err(error(Status::CONFLICT, "Mission has no open pass to resume with a message"));
    }
    let mut stops = Vec::new();
    for (pass, session) in passes.drain(..) {
        let stop = match &session {
            Some(session) => {
                let cancel = CancellationToken::new();
                match observe::latest_stop(app, endpoint, &cancel, session).await {
                    Ok(stop) => stop,
                    Err(observe::Unread::Gone) => None,
                    Err(_) => return Err(error(Status::SERVICE_UNAVAILABLE, "OpenCode unavailable")),
                }
            }
            None => None,
        };
        stops.push((pass, session, stop));
    }
    let message_for_store = message.clone();
    let id_for_store = id.clone();
    let stops_for_store = stops.clone();
    let prompt_fallback = with(record, move |store| {
        store.at_revision(&id_for_store, seen)?;
        let Some(open) = store.current_pass(&id_for_store)? else {
            if message_for_store.is_some() {
                return Err(codenomad_missions::Error::Conflict(
                    "Mission has no open pass to resume with a message".into(),
                ));
            }
            store.suspend(&id_for_store, false, now())?;
            return Ok(None);
        };
        let held = store.held(&open.id)?;
        if let Some(msg) = message_for_store.as_deref() {
            let (open_session, open_stop) = stops_for_store
                .iter()
                .find(|(pass, _, _)| *pass == open.id)
                .map(|(_, session, stop)| (session.as_deref(), stop.as_ref().map(|s| s.id.as_str())))
                .unwrap_or((None, None));
            let (resumed, delivered) = store.resume_with_message(&open.id, open_session, open_stop, msg, now())?;
            if !delivered {
                let pause_stamp = store.pass_pause_stamp(&open.id)?;
                let target_session = resumed.session.or_else(|| open_session.map(str::to_owned));
                return Ok(Some((open.id, pause_stamp, target_session, open_stop.map(str::to_owned))));
            }
            resume_held(store, &open.id, &held, &stops_for_store)?;
            return Ok(None);
        }
        for (pass, session, stop) in &stops_for_store {
            if *pass != open.id && !held.iter().any(|(held, _)| held == pass) {
                continue;
            }
            let owed = stop.as_ref().zip(session.as_ref()).map(|(stop, session)| Owed {
                session,
                stop: &stop.id,
                text: continue_text(0),
                failures: 0,
            });
            store.resume(pass, owed.as_ref(), now())?;
        }
        Ok(None)
    })
    .await
    .map_err(refused)?;
    if let (Some(msg), Some((open_pass, pause_stamp, target_session, open_stop))) =
        (message.as_deref(), prompt_fallback)
    {
        let Some(target_session) = target_session else {
            return Err(error(Status::CONFLICT, "Mission has no conversation to receive resume message"));
        };
        let prompt_id = resume_message_id(&open_pass, open_stop.as_deref(), msg);
        deliver_resume_prompt(app, endpoint, &target_session, &prompt_id, msg).await?;
        with(record, move |store| {
            let Some(open) = store.current_pass(&id)? else {
                return Ok(());
            };
            if open.id != open_pass {
                return Ok(());
            }
            // Clear pause only if the pass still holds the same pause stamp; edits or coordinator
            // reports during POST /prompt do not block resume, while a newer manual pause is kept.
            let current = store.mission(&id)?;
            let current_stamp = store.pass_pause_stamp(&open.id)?;
            if current.status == codenomad_missions::Status::Paused && current_stamp == pause_stamp {
                let held = store.held(&open.id)?;
                store.resume(&open.id, None, now())?;
                resume_held(store, &open.id, &held, &stops)?;
            }
            Ok(())
        })
        .await
        .map_err(refused)?;
    }
    Ok(())
}

fn resume_held(
    store: &mut Store,
    open_pass: &str,
    held: &[(String, Option<String>)],
    stops: &[(String, Option<String>, Option<Stop>)],
) -> codenomad_missions::Result<()> {
    for (pass, session, stop) in stops {
        if pass == open_pass || !held.iter().any(|(h, _)| h == pass) {
            continue;
        }
        let owed = stop.as_ref().zip(session.as_ref()).map(|(stop, session)| Owed {
            session,
            stop: &stop.id,
            text: continue_text(0),
            failures: 0,
        });
        store.resume(pass, owed.as_ref(), now())?;
    }
    Ok(())
}

/// Queues a user-supplied unblock/rerun message directly to the coordinator conversation with a
/// deterministic message ID before committing resume when `resume_with_message` cannot attach to
/// an unsent turn.
async fn deliver_resume_prompt(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session: &str,
    id: &str,
    text: &str,
) -> Result<(), Error> {
    let principal = Principal(CancellationToken::new());
    let payload = json!({
        "id": id,
        "text": text,
        "delivery": "queue",
    });
    crate::direct::delivery::send_guarded(app, endpoint, &principal, session, Method::POST, "prompt", &payload, || {
        Ok(())
    })
    .await
    .map_err(|why| error(Status::SERVICE_UNAVAILABLE, &why))
}
