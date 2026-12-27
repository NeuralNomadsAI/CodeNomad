//! One receiver per leased Rune window, including windows attached to the backend of another Rune process.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{admitted, hold_id};
use crate::{Error, Shared, auth_types::BrowserHoldCaller, error};
use axum::http::StatusCode as Status;

pub(super) const HEADER: &str = "x-codenomad-preview-channel";
pub(super) const POLL: Duration = Duration::from_secs(10);
// Accommodates 5 MiB base64 PNG screenshots (~6.7 MiB) and 8 MiB page snapshots plus JSON framing.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
static ACTIVITY: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Window {
    pending: Mutex<Option<Pending>>,
    notify: Notify,
    ended: CancellationToken,
    has_preview: AtomicBool,
    last_used: AtomicU64,
}

struct Pending {
    id: Uuid,
    probe: bool,
    report_ownership: bool,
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

    pub(super) fn renew_preview(&self, has_preview: bool) {
        let mut pending = self.pending.lock().unwrap();
        if let Some(probe) = pending.as_mut().filter(|request| request.probe) {
            probe.report_ownership = false;
        }
        self.has_preview.store(has_preview, Ordering::Release);
    }

    pub(super) fn has_preview(&self) -> bool {
        self.has_preview.load(Ordering::Acquire)
    }

    pub(super) fn last_used(&self) -> u64 {
        self.last_used.load(Ordering::Relaxed)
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
                report_ownership: method == "browser.probe",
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
            if !accepted.probe {
                self.last_used.store(ACTIVITY.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
            }
            if accepted.open || accepted.report_ownership && value["available"] == true {
                self.has_preview.store(true, Ordering::Release);
            } else if accepted.report_ownership
                && let Some(has_preview) = value["hasPreview"].as_bool()
            {
                self.has_preview.store(has_preview, Ordering::Release);
            }
        }
        accepted.reply.send(reply).is_ok()
    }
}

#[cfg(test)]
impl Window {
    /// Answers every request with `host`, as the application does over its channel.
    pub(super) async fn serve(&self, host: impl Fn(&str, &Value) -> Result<Value, String>) {
        while !self.ended.is_cancelled() {
            let Some(request) = self.next().await else { continue };
            let reply = match host(request["method"].as_str().unwrap(), &request["params"]) {
                Ok(value) => Reply::Ok { value },
                Err(message) => Reply::Error { message },
            };
            self.answer(request["id"].as_str().unwrap().parse().unwrap(), reply);
        }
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
    Router::new().route(
        "/api/native-browser/holds/{hold_id}/channel",
        get(next).post(answer).layer(DefaultBodyLimit::max(MAX_REPLY_BYTES)),
    )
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
