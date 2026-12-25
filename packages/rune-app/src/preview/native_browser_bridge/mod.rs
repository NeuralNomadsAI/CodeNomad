//! Private parent-channel requests for Rune's session-owned native previews.
mod dispatch;
mod document;
mod poll;
#[cfg(test)]
mod tests;
mod traversal;

pub(super) use document::Document;
pub(super) use poll::poll;

use poll::allows_workspace;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use traversal::Traversal;

use codenomad_client::{Receiver, Sender, Wake, bounded};
use codenomad_desktop_webview::{PageOp, WebViewError};
use serde_json::Value;

use super::{
    PlatformHost, PreviewHost, PreviewKey, ViewKind, native_browser_hold,
    native_browser_page::{self, PageBegin, PageRunner},
    native_browser_upload,
};
use crate::{State, backend::Backend};

const CAPACITY: usize = 32;
type Reply = Result<Value, String>;
type Cancelled = Arc<dyn Fn() -> bool + Send + Sync>;

enum Message {
    Request(Request),
    Step(PageStep),
}

enum PageStep {
    Begin {
        params: Value,
        binding: Option<Backend>,
        expires: Instant,
        cancelled: Cancelled,
        reply: Sender<Result<(u64, PageBegin), String>>,
    },
    Check {
        lease: u64,
        reply: Sender<Result<String, String>>,
    },
    ResolveRef {
        lease: u64,
        reference: String,
        reply: Sender<Result<u64, String>>,
    },
    Op {
        lease: u64,
        op: PageOp,
        upload: Option<tempfile::TempDir>,
        reply: Sender<Reply>,
    },
    Snapshot {
        lease: u64,
        command: Value,
        reply: Sender<Reply>,
    },
    Diagnostics {
        lease: u64,
        after: u64,
        reply: Sender<Reply>,
    },
    End {
        lease: u64,
    },
}

struct Request {
    method: String,
    params: Value,
    binding: Option<Backend>,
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

#[derive(Clone)]
pub(super) struct Delivery(Sender<Message>, Wake);

static CHANNEL: Mutex<Option<Delivery>> = Mutex::new(None);

pub(crate) fn accept(method: &str, params: Value, expires: Instant, cancelled: Cancelled) -> Reply {
    let delivery = CHANNEL
        .lock()
        .unwrap()
        .clone()
        .ok_or("Browser preview window is unavailable")?;
    crate::platform::block_on(submit(&delivery, method, params, None, expires, cancelled))
}

impl Delivery {
    pub(super) async fn from_relay(
        &self,
        backend: &Backend,
        command: &Value,
        stopped: Receiver<()>,
    ) -> Reply {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let deadline = command["deadline"].as_u64().unwrap_or_default();
        let method = command["method"]
            .as_str()
            .filter(|method| matches!(*method, "browser.probe" | "browser.execute"))
            .ok_or("Invalid preview request method")?;
        let expires =
            Instant::now() + Duration::from_millis(deadline.saturating_sub(now).min(55_000));
        submit(
            self,
            method,
            command["params"].clone(),
            Some(backend.clone()),
            expires,
            Arc::new(move || stopped.is_closed()),
        )
        .await
    }
}

async fn submit(
    delivery: &Delivery,
    method: &str,
    mut params: Value,
    binding: Option<Backend>,
    expires: Instant,
    cancelled: Cancelled,
) -> Reply {
    let Delivery(sender, wake) = delivery.clone();
    if method == "browser.execute"
        && params["command"]["action"]
            .as_str()
            .is_some_and(native_browser_page::is_page_action)
    {
        let command = params["command"].take();
        let dropped = Arc::new(AtomicBool::new(false));
        let runner_dropped = dropped.clone();
        let cancelled: Cancelled =
            Arc::new(move || cancelled() || runner_dropped.load(Ordering::Acquire));
        let mut runner = BridgeRunner {
            sender,
            wake,
            params,
            binding,
            expires,
            cancelled,
            dropped,
            lease: None,
        };
        return native_browser_page::execute(&mut runner, &command, expires).await;
    }
    let (reply, result) = bounded(1);
    sender
        .try_send(Message::Request(Request {
            method: method.to_owned(),
            params,
            binding,
            expires,
            cancelled,
            reply,
        }))
        .map_err(|_| "Browser preview window is unavailable or busy")?;
    wake();
    codenomad_client::runtime::recv_timeout(
        &result,
        expires.saturating_duration_since(Instant::now()),
    )
    .await
    .ok_or_else(|| String::from("Browser preview request expired"))?
}

struct BridgeRunner {
    sender: Sender<Message>,
    wake: Wake,
    params: Value,
    binding: Option<Backend>,
    expires: Instant,
    cancelled: Cancelled,
    dropped: Arc<AtomicBool>,
    lease: Option<u64>,
}

impl BridgeRunner {
    fn live(&self) -> Result<(), String> {
        if (self.cancelled)() || Instant::now() >= self.expires {
            return Err("Browser preview request expired".into());
        }
        Ok(())
    }

    async fn round_trip<T>(
        &self,
        step: PageStep,
        rx: Receiver<Result<T, String>>,
    ) -> Result<T, String> {
        self.live()?;
        self.sender
            .try_send(Message::Step(step))
            .map_err(|_| "Browser preview window is unavailable or busy")?;
        (self.wake)();
        codenomad_client::runtime::recv_timeout(
            &rx,
            self.expires.saturating_duration_since(Instant::now()),
        )
        .await
        .ok_or_else(|| String::from("Browser preview request expired"))?
    }
}

impl Drop for BridgeRunner {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Release);
        if let Some(lease) = self.lease.take() {
            let _ = self.sender.try_send(Message::Step(PageStep::End { lease }));
        }
        (self.wake)();
    }
}

impl PageRunner for BridgeRunner {
    async fn begin(&mut self) -> Result<PageBegin, String> {
        let (reply, rx) = bounded(1);
        let (lease, info) = self
            .round_trip(
                PageStep::Begin {
                    params: self.params.clone(),
                    binding: self.binding.clone(),
                    expires: self.expires,
                    cancelled: self.cancelled.clone(),
                    reply,
                },
                rx,
            )
            .await?;
        self.lease = Some(lease);
        Ok(info)
    }

    async fn resolve_ref(&mut self, reference: &str) -> Result<u64, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        let (reply, rx) = bounded(1);
        self.round_trip(
            PageStep::ResolveRef {
                lease,
                reference: reference.to_owned(),
                reply,
            },
            rx,
        )
        .await
    }

    async fn check(&mut self) -> Result<String, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        let (reply, rx) = bounded(1);
        self.round_trip(PageStep::Check { lease, reply }, rx).await
    }

    async fn op(&mut self, op: PageOp) -> Result<Value, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        let (reply, rx) = bounded(1);
        self.round_trip(
            PageStep::Op {
                lease,
                op,
                upload: None,
                reply,
            },
            rx,
        )
        .await
    }

    async fn set_files(&mut self, node: u64, files: Value) -> Result<Value, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        self.live()?;
        let (directory, files) =
            tokio::task::spawn_blocking(move || native_browser_upload::stage(&files))
                .await
                .map_err(|_| "Rune could not prepare temporary upload files.")??;
        let (reply, rx) = bounded(1);
        self.round_trip(
            PageStep::Op {
                lease,
                op: PageOp::SetFileInputFiles { node, files },
                upload: Some(directory),
                reply,
            },
            rx,
        )
        .await
    }

    async fn snapshot(&mut self, command: Value) -> Result<Value, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        let (reply, rx) = bounded(1);
        self.round_trip(
            PageStep::Snapshot {
                lease,
                command,
                reply,
            },
            rx,
        )
        .await
    }

    async fn diagnostics(&mut self, after: u64) -> Result<Value, String> {
        let lease = self.lease.ok_or("Browser preview target changed")?;
        let (reply, rx) = bounded(1);
        self.round_trip(
            PageStep::Diagnostics {
                lease,
                after,
                reply,
            },
            rx,
        )
        .await
    }

    async fn end(&mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = self.sender.try_send(Message::Step(PageStep::End { lease }));
            (self.wake)();
        }
    }
}

pub(super) struct Bridge {
    delivery: Delivery,
    inbox: Receiver<Message>,
    pages: HashMap<PreviewKey, Work>,
    next_lease: u64,
}

#[derive(Default)]
struct Work {
    flight: Option<Navigation>,
    lease: Option<Lease>,
}

struct Lease {
    id: u64,
    params: Value,
    binding: Backend,
    view: View,
    page: PreviewKey,
    registration: String,
    document: String,
    expires: Instant,
    cancelled: Cancelled,
    file_chooser_intercepted: bool,
    measured_input: Option<std::rc::Rc<()>>,
    inflight: Option<InFlight>,
}

impl Lease {
    fn live(&self) -> bool {
        Instant::now() < self.expires && !(self.cancelled)()
    }
}

enum InFlightKind {
    Snapshot(Value),
    Screenshot,
    Op { is_cleanup: bool },
}

struct InFlight {
    kind: InFlightKind,
    content: Receiver<Result<String, WebViewError>>,
    reply: Sender<Reply>,
    failure: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavKind {
    Open,
    Navigate,
    Back,
    Forward,
    Reload,
}

#[derive(Default)]
struct HistoryPosition {
    changes: u64,
    back: bool,
    forward: bool,
}

struct Navigation {
    request: Request,
    kind: NavKind,
    view: View,
    page: PreviewKey,
    registration: String,
    first_navigation: u64,
    initial_revision: u64,
    traversal: Option<Traversal>,
    expected_url: Option<String>,
}

/// The window whose native view serves a request's session.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    Main,
    Floating,
    Popup {
        floating: bool,
        registration: String,
    },
}

impl View {
    fn same_target_class(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Main | Self::Floating, Self::Main | Self::Floating) => true,
            (
                Self::Popup {
                    registration: a, ..
                },
                Self::Popup {
                    registration: b, ..
                },
            ) => a == b,
            _ => false,
        }
    }
}

/// The request's binding, view and page: the floating window serves its page first.
/// Never falls back to the root view if `params["target"]` names a missing, malformed, or
/// proxied child registration.
fn route(
    s: &State,
    params: &Value,
    binding: Option<&Backend>,
) -> Result<(Backend, View, PreviewKey), &'static str> {
    let Some((backend, root, page)) = root_route(s, params, binding) else {
        return Err("No connected desktop window has the owning project tab");
    };
    if let Some(raw_target) = params.get("target").filter(|v| !v.is_null()) {
        let Some((registration, _)) = raw_target
            .as_str()
            .and_then(|target| target.split_once(':'))
            .filter(|(registration, _)| !registration.is_empty())
        else {
            return Err("Browser preview target changed");
        };
        let Some(host) = platform(s, &root, &page) else {
            return Err("Browser preview target changed");
        };
        if registration != host.document().registration {
            if host.document().site.is_some() {
                return Err("Browser preview target changed");
            }
            return host
                .popup(registration)
                .map(|_| {
                    (
                        backend,
                        View::Popup {
                            floating: root == View::Floating,
                            registration: registration.to_owned(),
                        },
                        page,
                    )
                })
                .ok_or("Browser preview target changed");
        }
    }
    Ok((backend, root, page))
}

fn root_route(
    s: &State,
    params: &Value,
    binding: Option<&Backend>,
) -> Option<(Backend, View, PreviewKey)> {
    let session = params["sessionID"].as_str()?;
    let matches = |b: &Backend| {
        b.session == session
            && allows_workspace(params, &b.workspace)
            && binding.map_or_else(
                || !b.client.relayed(),
                |bound| native_browser_hold::same_target(bound, b),
            )
    };
    if let Some(backend) = super::detached::hold_target(s).filter(matches) {
        let page = s.preview.detached.as_ref()?.page.clone();
        return Some((backend, View::Floating, page));
    }
    native_browser_hold::docked_target(s, session, matches)
        .map(|(b, tab)| (b, View::Main, PreviewKey::new(tab, session)))
}

fn platform<'a>(s: &'a State, view: &View, page: &PreviewKey) -> Option<&'a PlatformHost> {
    match view {
        View::Main => super::native_browser_views::platform(s, page),
        View::Floating => s.preview.detached.as_ref().map(|d| &d.platform),
        View::Popup {
            floating,
            registration,
        } => {
            let owner = if *floating {
                View::Floating
            } else {
                View::Main
            };
            platform(s, &owner, page)?.popup(registration)
        }
    }
}

fn platform_mut<'a>(
    s: &'a mut State,
    view: &View,
    page: &PreviewKey,
) -> Option<&'a mut PlatformHost> {
    match view {
        View::Main => super::native_browser_views::platform_mut(s, page),
        View::Floating => s.preview.detached.as_mut().map(|d| &mut d.platform),
        View::Popup {
            floating,
            registration,
        } => {
            let owner = if *floating {
                View::Floating
            } else {
                View::Main
            };
            platform_mut(s, &owner, page)?.popup_mut(registration)
        }
    }
}

fn doc_text<'a>(
    s: &State,
    view: &View,
    page: &PreviewKey,
    raw: &'a str,
) -> std::borrow::Cow<'a, str> {
    platform(s, view, page).map_or(raw.into(), |platform| platform.document().text(raw))
}

fn is_target(s: &State, view: &View, page: &PreviewKey) -> bool {
    platform(s, view, page).is_some_and(|platform| {
        platform.active_key() == Some(&(ViewKind::WebPreview, page.clone()))
    })
}

impl Bridge {
    pub(super) fn attach(wake: Wake) -> Self {
        let (sender, inbox) = bounded(CAPACITY);
        let delivery = Delivery(sender, wake);
        *CHANNEL.lock().unwrap() = Some(delivery.clone());
        crate::platform::host::register_browser_bridge(accept);
        Self {
            delivery,
            inbox,
            pages: HashMap::new(),
            next_lease: 0,
        }
    }

    pub(super) fn delivery(&self) -> Delivery {
        self.delivery.clone()
    }

    pub(super) fn holds_page(&self, page: &PreviewKey) -> bool {
        self.pages.get(page).is_some_and(|work| {
            work.flight.is_some() || work.lease.as_ref().is_some_and(Lease::live)
        })
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn busy(&self) -> bool {
        !self.pages.is_empty()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.inbox.close();
        let mut channel = CHANNEL.lock().unwrap();
        if channel
            .as_ref()
            .is_some_and(|delivery| delivery.0.is_closed())
        {
            channel.take();
        }
    }
}
