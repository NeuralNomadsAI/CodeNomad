//! One receiver per leased Rune window, including windows attached to the backend of another Rune process.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{admitted, hold_id};
use crate::{Error, Shared, app::error, auth::BrowserHoldCaller};
use axum::http::StatusCode as Status;

pub(super) const HEADER: &str = "x-codenomad-preview-channel";
pub(super) const POLL: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Window {
    pending: Mutex<Option<Pending>>,
    notify: Notify,
    ended: CancellationToken,
    has_preview: AtomicBool,
}

struct Pending {
    id: Uuid,
    probe: bool,
    open: bool,
    request: Option<Value>,
    reply: oneshot::Sender<Reply>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Reply {
    Ok { value: Value },
    Error { message: String },
}

impl Window {
    pub(super) fn can_preempt(&self) -> bool {
        self.pending.lock().unwrap().is_none() && !self.has_preview.load(Ordering::Acquire)
    }

    pub(super) fn retire(&self) {
        self.ended.cancel();
    }

    pub(super) async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = Uuid::new_v4();
        let (reply, result) = oneshot::channel();
        {
            let mut slot = self.pending.lock().unwrap();
            if self.ended.is_cancelled() || slot.is_some() {
                return Err("The browser window is unavailable or busy".into());
            }
            let deadline = crate::shared::now_ms().saturating_add(timeout.as_millis() as u64);
            *slot = Some(Pending {
                id,
                probe: method == "browser.probe",
                open: method == "browser.execute" && params["command"]["action"] == "open",
                request: Some(json!({ "id": id, "method": method, "params": params, "deadline": deadline })),
                reply,
            });
        }
        let _pending = Remove(self, id);
        self.notify.notify_one();
        tokio::select! {
            biased;
            _ = self.ended.cancelled() => Err("The browser window released this conversation".into()),
            reply = tokio::time::timeout(timeout, result) => match reply {
                Ok(Ok(Reply::Ok { value })) => Ok(value),
                Ok(Ok(Reply::Error { message })) => Err(message),
                _ => Err("The browser window did not answer in time".into()),
            }
        }
    }

    async fn next(&self) -> Option<Value> {
        tokio::time::timeout(POLL, async {
            loop {
                let notified = self.notify.notified();
                if self.ended.is_cancelled() {
                    return None;
                }
                if let Some(request) = self.pending.lock().unwrap().as_mut().and_then(|pending| pending.request.take())
                {
                    return Some(request);
                }
                tokio::select! {
                    biased;
                    _ = self.ended.cancelled() => return None,
                    _ = notified => {},
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    fn answer(&self, id: Uuid, reply: Reply) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if self.ended.is_cancelled()
            || pending.as_ref().is_none_or(|pending| pending.id != id || pending.request.is_some())
        {
            return false;
        }
        let accepted = pending.take().unwrap();
        if let Reply::Ok { value } = &reply {
            if accepted.open || accepted.probe && value["available"] == true {
                self.has_preview.store(true, Ordering::Release);
            } else if accepted.probe
                && let Some(has_preview) = value["hasPreview"].as_bool()
            {
                self.has_preview.store(has_preview, Ordering::Release);
            }
        }
        accepted.reply.send(reply).is_ok()
    }
}

struct Remove<'a>(&'a Window, Uuid);
impl Drop for Remove<'_> {
    fn drop(&mut self) {
        let mut pending = self.0.pending.lock().unwrap();
        if pending.as_ref().is_some_and(|pending| pending.id == self.1) {
            pending.take();
        }
    }
}

pub(super) fn routes() -> Router<Shared> {
    Router::new().route("/api/native-browser/holds/{hold_id}/channel", get(next).post(answer))
}

fn window(app: &Shared, caller: Option<Extension<BrowserHoldCaller>>, id: &str) -> Result<Arc<Window>, Error> {
    admitted(caller)?;
    app.native_browser.channel(hold_id(id)?).ok_or_else(|| error(Status::NOT_FOUND, "Browser hold is no longer active"))
}

async fn next(
    State(app): State<Shared>,
    caller: Option<Extension<BrowserHoldCaller>>,
    Path(id): Path<String>,
) -> Result<Response, Error> {
    let window = window(&app, caller, &id)?;
    Ok(window.next().await.map_or_else(|| Status::NO_CONTENT.into_response(), |command| Json(command).into_response()))
}

#[derive(Deserialize)]
struct Delivery {
    id: Uuid,
    reply: Reply,
}

async fn answer(
    State(app): State<Shared>,
    caller: Option<Extension<BrowserHoldCaller>>,
    Path(id): Path<String>,
    Json(delivery): Json<Delivery>,
) -> Result<Status, Error> {
    let window = window(&app, caller, &id)?;
    if window.answer(delivery.id, delivery.reply) { Ok(Status::NO_CONTENT) } else { Ok(Status::NOT_FOUND) }
}
