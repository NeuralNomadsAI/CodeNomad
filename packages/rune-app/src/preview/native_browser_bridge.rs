//! Private parent-channel requests for Rune's visible native preview.
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use codenomad_client::{Receiver, Sender, Wake, bounded, http::random_uuid_v4, previews};
use rune::Tx;
use serde_json::{Value, json};

use super::{ViewKind, WebViewEvent, native_browser_hold, native_browser_snapshot};
use crate::State;

const CAPACITY: usize = 16;
type Reply = Result<Value, String>;
type Cancelled = Arc<dyn Fn() -> bool + Send + Sync>;
struct Request {
    method: String,
    params: Value,
    expires: Instant,
    cancelled: Cancelled,
    reply: Sender<Reply>,
}

impl Request {
    fn live(&self) -> bool {
        Instant::now() < self.expires && !(self.cancelled)()
    }

    fn answer(self, result: Reply) {
        let _ = self.reply.try_send(result);
    }
}

static CHANNEL: Mutex<Option<(Sender<Request>, Wake)>> = Mutex::new(None);

pub(crate) fn accept(method: &str, params: Value, expires: Instant, cancelled: Cancelled) -> Reply {
    crate::platform::block_on(submit(method, params, expires, cancelled))
}

pub(super) async fn from_relay(command: &Value, stopped: Receiver<()>) -> Reply {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let deadline = command["deadline"].as_u64().unwrap_or_default();
    let method = command["method"]
        .as_str()
        .filter(|method| matches!(*method, "browser.probe" | "browser.execute"))
        .ok_or("Invalid preview request method")?;
    let expires = Instant::now() + Duration::from_millis(deadline.saturating_sub(now).min(55_000));
    submit(
        method,
        command["params"].clone(),
        expires,
        Arc::new(move || stopped.is_closed()),
    )
    .await
}

async fn submit(method: &str, params: Value, expires: Instant, cancelled: Cancelled) -> Reply {
    let (sender, wake) = CHANNEL
        .lock()
        .unwrap()
        .clone()
        .ok_or("Browser preview window is unavailable")?;
    let (reply, result) = bounded(1);
    sender
        .try_send(Request {
            method: method.to_owned(),
            params,
            expires,
            cancelled,
            reply,
        })
        .map_err(|_| "Browser preview window is unavailable or busy")?;
    wake();
    codenomad_client::runtime::recv_timeout(
        &result,
        expires.saturating_duration_since(Instant::now()),
    )
    .await
    .ok_or_else(|| String::from("Browser preview request expired"))?
}

pub(super) struct Bridge {
    inbox: Receiver<Request>,
    flight: Option<Navigation>,
    snapshot: Option<Snapshot>,
}

struct Snapshot {
    request: Request,
    document: String,
    content: Receiver<Result<String, codenomad_desktop_webview::WebViewError>>,
}

struct Navigation {
    request: Request,
    session: String,
    workspace: String,
    registration: String,
    first_navigation: u64,
}

impl Bridge {
    pub(super) fn attach(wake: Wake) -> Self {
        let (sender, inbox) = bounded(CAPACITY);
        *CHANNEL.lock().unwrap() = Some((sender, wake));
        Self {
            inbox,
            flight: None,
            snapshot: None,
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.inbox.close();
        let mut channel = CHANNEL.lock().unwrap();
        if channel.as_ref().is_some_and(|(tx, _)| tx.is_closed()) {
            channel.take();
        }
    }
}

#[derive(Default)]
pub(super) struct Document {
    pub(super) registration: String,
    pub(super) revision: u64,
    pub(super) navigation: u64,
    pub(super) read_token: Option<String>,
    pub(super) refs: native_browser_snapshot::Refs,
    pub(super) url: String,
    pub(super) ready: bool,
    pub(super) visible: bool,
    pub(super) loading: bool,
    pub(super) success: bool,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
}

impl Document {
    pub(super) fn new() -> Self {
        Self {
            registration: random_uuid_v4().unwrap_or_default(),
            ..Self::default()
        }
    }

    fn witness(&self) -> String {
        format!("{}:{}", self.registration, self.revision)
    }

    pub(super) fn observe(&mut self, event: &WebViewEvent) {
        match event {
            WebViewEvent::Ready => self.ready = true,
            WebViewEvent::InitFailed(_) => self.ready = false,
            WebViewEvent::NavigationStarting(_) => {
                self.navigation += 1;
                self.revision += 1;
                self.read_token = None;
                self.refs = Default::default();
                self.loading = true;
                self.success = false;
            }
            WebViewEvent::SourceChanged(url) => {
                if self.url != *url {
                    self.revision += 1;
                }
                self.url.clone_from(url);
            }
            WebViewEvent::NavigationCompleted {
                success,
                can_go_back,
                can_go_forward,
            } => {
                self.loading = false;
                self.success = *success;
                self.can_go_back = *can_go_back;
                self.can_go_forward = *can_go_forward;
            }
            WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                self.can_go_back = *can_go_back;
                self.can_go_forward = *can_go_forward;
            }
            _ => {}
        }
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut bridge) = s.preview.native_browser_bridge.take() else {
        return false;
    };
    if let Some(flight) = bridge.flight.take() {
        bridge.flight = confirm(s, flight);
        if let Some(pending) = &bridge.flight {
            tx.wake_after(
                pending
                    .request
                    .expires
                    .saturating_duration_since(Instant::now()),
            );
        }
    }
    if let Some(snapshot) = bridge.snapshot.take() {
        let doc = s.preview.platform.document();
        let owned = native_browser_hold::target(s).is_some_and(|backend| {
            snapshot.request.params["sessionID"] == backend.session
                && allows_workspace(&snapshot.request.params, &backend.workspace)
                && s.preview.is_target(ViewKind::WebPreview, &backend.session)
        });
        if !snapshot.request.live()
            || !owned
            || super::is_occluded(s)
            || !super::is_showing_for_active_session(s)
            || !doc.visible
            || doc.loading
            || doc.witness() != snapshot.document
        {
            snapshot
                .request
                .answer(Err("Browser preview target changed".into()));
        } else {
            match snapshot.content.try_recv() {
                Ok(Ok(content)) => {
                    let result = native_browser_snapshot::receive(
                        &content,
                        &snapshot.request.params["command"],
                        s.preview.platform.document_mut(),
                    );
                    snapshot.request.answer(result);
                }
                Err(codenomad_client::TryRecvError::Empty) => {
                    tx.wake_after(
                        snapshot
                            .request
                            .expires
                            .saturating_duration_since(Instant::now()),
                    );
                    bridge.snapshot = Some(snapshot);
                }
                _ => snapshot
                    .request
                    .answer(Err("Browser preview snapshot is unavailable".into())),
            }
        }
    }
    let mut changed = false;
    for _ in 0..CAPACITY {
        let Ok(request) = bridge.inbox.try_recv() else {
            break;
        };
        if !request.live() {
            request.answer(Err("Browser preview request expired".into()));
            continue;
        }
        changed |= dispatch(s, tx, &mut bridge, request);
    }
    s.preview.native_browser_bridge = Some(bridge);
    changed
}

fn allows_workspace(params: &Value, workspace: &str) -> bool {
    params.get("workspaceIDs").is_none_or(|ids| {
        ids.as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == workspace))
    })
}

fn confirm(s: &State, flight: Navigation) -> Option<Navigation> {
    let current = native_browser_hold::target(s);
    let doc = s.preview.platform.document();
    if !flight.request.live()
        || !current.is_some_and(|backend| {
            backend.workspace == flight.workspace && backend.session == flight.session
        })
        || doc.registration != flight.registration
        || super::is_occluded(s)
        || !super::is_showing_for_active_session(s)
        || !s.preview.is_target(ViewKind::WebPreview, &flight.session)
    {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
    } else if s.preview.platform.unavailable_key().is_some() {
        flight
            .request
            .answer(Err("Browser preview is unavailable".into()));
    } else if doc.navigation > flight.first_navigation {
        flight
            .request
            .answer(Err("Browser preview navigation changed".into()));
    } else if doc.navigation == flight.first_navigation && !doc.loading && doc.visible && doc.ready
    {
        let result = if doc.success && previews::is_allowed_url(&doc.url) {
            Ok(json!({"url": doc.url, "registration": doc.registration, "target": doc.witness()}))
        } else {
            Err("Browser preview navigation did not complete".into())
        };
        flight.request.answer(result);
    } else {
        return Some(flight);
    }
    None
}

fn dispatch(s: &mut State, tx: &mut Tx, bridge: &mut Bridge, request: Request) -> bool {
    let Some(backend) = native_browser_hold::target(s).filter(|backend| {
        request.params["sessionID"] == backend.session
            && allows_workspace(&request.params, &backend.workspace)
    }) else {
        request.answer(Err(
            "No visible local window has the owning project tab".into()
        ));
        return false;
    };
    let doc = s.preview.platform.document();
    let showing = super::is_showing_for_active_session(s)
        && !super::is_occluded(s)
        && s.preview.is_target(ViewKind::WebPreview, &backend.session);
    if request.method == "browser.probe" {
        let available = showing && doc.ready && doc.visible && !doc.registration.is_empty();
        let result = if available {
            json!({"owns":true,"available":true, "target":doc.witness(), "registration":doc.registration,
                "loading":doc.loading, "url":doc.url, "canGoBack":doc.can_go_back, "canGoForward":doc.can_go_forward})
        } else {
            json!({"owns":true,"available":false})
        };
        request.answer(Ok(result));
        return false;
    }
    let command = &request.params["command"];
    let opening = command["action"] == "open";
    let snapshot = command["action"] == "snapshot";
    if !opening && !snapshot && command["action"] != "navigate" {
        request.answer(Err(
            "This browser action is not implemented by the Rune preview host".into(),
        ));
        return false;
    }
    if super::is_occluded(s)
        || super::is_active_sidecar(s)
        || super::conflict_for_active(s).is_some()
        || bridge.flight.is_some()
        || bridge.snapshot.is_some()
        || (s.preview.is_target(ViewKind::WebPreview, &backend.session) && doc.loading)
        || (!opening
            && (!showing
                || !doc.ready
                || !doc.visible
                || request.params["target"] != doc.witness()))
    {
        request.answer(Err("Browser preview target changed or is busy".into()));
        return false;
    }
    if snapshot {
        let document = doc.witness();
        let (sender, content) = bounded(1);
        let wake = s.wake.clone();
        match s.preview.platform.snapshot(move |result| {
            let _ = sender.try_send(result);
            wake();
        }) {
            Ok(()) => {
                tx.wake_after(request.expires.saturating_duration_since(Instant::now()));
                bridge.snapshot = Some(Snapshot {
                    request,
                    document,
                    content,
                });
            }
            Err(_) => request.answer(Err("Browser preview snapshot is unavailable".into())),
        }
        return false;
    }
    let Some(url) = command["url"]
        .as_str()
        .filter(|url| previews::is_allowed_url(url))
        .and_then(|url| previews::normalize_url(url).ok())
    else {
        request.answer(Err("Browser preview requires an HTTP(S) URL".into()));
        return false;
    };
    if showing && doc.url == url {
        if doc.success {
            request.answer(Ok(
                json!({"url": doc.url, "registration": doc.registration, "target": doc.witness()}),
            ));
        } else {
            request.answer(Err("Browser preview navigation did not complete".into()));
        }
        return false;
    }
    let old = (doc.registration.clone(), doc.navigation);
    let key = super::active_tab_key(s);
    super::open_session_preview(s, &backend.session, &key, Some(&url), None, tx);
    let doc = s.preview.platform.document();
    if doc.registration.is_empty() || !s.preview.is_target(ViewKind::WebPreview, &backend.session) {
        request.answer(Err("Browser preview is unavailable".into()));
        return true;
    }
    let first_navigation = if doc.registration == old.0 {
        old.1 + 1
    } else {
        1
    };
    tx.wake_after(request.expires.saturating_duration_since(Instant::now()));
    bridge.flight = Some(Navigation {
        request,
        registration: doc.registration.clone(),
        first_navigation,
        session: backend.session,
        workspace: backend.workspace,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_document_and_replaced_registration_invalidates_a_preview_witness() {
        let mut preview = Document::new();
        let initial = preview.witness();
        preview.observe(&WebViewEvent::NavigationStarting(
            "https://example.test/".into(),
        ));
        assert!(preview.loading);
        assert_ne!(preview.witness(), initial);
        preview.observe(&WebViewEvent::SourceChanged("https://example.test/".into()));
        let current = preview.witness();
        preview.observe(&WebViewEvent::NavigationCompleted {
            success: true,
            can_go_back: false,
            can_go_forward: false,
        });
        assert!(!preview.loading);
        assert_eq!(preview.witness(), current);
        assert_ne!(Document::new().witness(), current);
    }
}
