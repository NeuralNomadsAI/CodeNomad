//! Private parent-channel requests for Rune's session-owned native previews.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use codenomad_client::{Receiver, Sender, Wake, bounded, http::random_uuid_v4, previews};
use codenomad_desktop_webview::{PageOp, WebViewError};
use rune::Tx;
use serde_json::{Value, json};

use super::{
    PlatformHost, ViewKind, WebViewEvent, native_browser_hold,
    native_browser_page::{self, PageBegin, PageRunner},
    native_browser_snapshot, native_browser_upload,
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
    sessions: HashMap<String, Work>,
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
    session: String,
    registration: String,
    document: String,
    expires: Instant,
    cancelled: Cancelled,
    file_chooser_intercepted: bool,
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

struct Navigation {
    request: Request,
    kind: NavKind,
    view: View,
    session: String,
    registration: String,
    first_navigation: u64,
    initial_revision: u64,
    expected_url: Option<String>,
}

/// The window whose native view serves a request's session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Main,
    Floating,
}

/// The request's binding and view: the floating window serves its session first.
fn route(s: &State, params: &Value, binding: Option<&Backend>) -> Option<(Backend, View, String)> {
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
        return Some((
            backend,
            View::Floating,
            s.preview.detached.as_ref()?.tab_key.clone(),
        ));
    }
    native_browser_hold::docked_target(s, session, matches).map(|(b, tab)| (b, View::Main, tab))
}

fn platform<'a>(s: &'a State, view: View, session: &str) -> Option<&'a PlatformHost> {
    match view {
        View::Main => super::native_browser_views::platform(s, session),
        View::Floating => s.preview.detached.as_ref().map(|d| &d.platform),
    }
}

fn platform_mut<'a>(s: &'a mut State, view: View, session: &str) -> Option<&'a mut PlatformHost> {
    match view {
        View::Main => super::native_browser_views::platform_mut(s, session),
        View::Floating => s.preview.detached.as_mut().map(|d| &mut d.platform),
    }
}

fn doc_text<'a>(s: &State, view: View, session: &str, raw: &'a str) -> std::borrow::Cow<'a, str> {
    platform(s, view, session).map_or(raw.into(), |platform| platform.document().text(raw))
}

fn is_target(s: &State, view: View, session: &str) -> bool {
    platform(s, view, session).is_some_and(|platform| {
        platform.active_key() == Some(&(ViewKind::WebPreview, session.to_owned()))
    })
}

impl Bridge {
    pub(super) fn attach(wake: Wake) -> Self {
        let (sender, inbox) = bounded(CAPACITY);
        let delivery = Delivery(sender, wake);
        *CHANNEL.lock().unwrap() = Some(delivery.clone());
        Self {
            delivery,
            inbox,
            sessions: HashMap::new(),
            next_lease: 0,
        }
    }

    pub(super) fn delivery(&self) -> Delivery {
        self.delivery.clone()
    }

    pub(super) fn holds_session(&self, session: &str) -> bool {
        self.sessions.get(session).is_some_and(|work| {
            work.flight.is_some() || work.lease.as_ref().is_some_and(Lease::live)
        })
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn busy(&self) -> bool {
        !self.sessions.is_empty()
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
    // Chromium File objects can read their backing paths lazily, even after navigation.
    // Keep admitted batches until the WebView closes; refuse new batches rather than evict live files.
    uploads: Vec<tempfile::TempDir>,
    /// Set while the view shows a proxied preview: the agent reads the site's own addresses.
    pub(super) site: Option<super::bridge::Site>,
    /// A proxied view left its site: the agent of another machine does not read what this
    /// one can reach.
    off_site: bool,
}

impl Document {
    fn page_op_refusal(&self, op: &PageOp) -> Option<&'static str> {
        (self.site.is_some() && matches!(op, PageOp::Evaluate { .. }))
            .then_some("JavaScript evaluation is not supported in proxied previews")
    }

    /// Page output as the agent may read it.
    pub(super) fn text<'a>(&self, raw: &'a str) -> std::borrow::Cow<'a, str> {
        self.site.as_ref().map_or(raw.into(), |site| site.text(raw))
    }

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
                let url = match &self.site {
                    Some(site) => match site.logical(url) {
                        Some(logical) => {
                            self.off_site = !site.serves(url);
                            logical
                        }
                        None => return,
                    },
                    None => {
                        self.off_site = false;
                        url.clone()
                    }
                };
                if self.url != url {
                    self.revision += 1;
                }
                self.url = url;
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
    for work in bridge.sessions.values_mut() {
        if let Some(flight) = work.flight.take() {
            work.flight = confirm(s, flight);
            if let Some(pending) = &work.flight {
                tx.wake_after(
                    pending
                        .request
                        .expires
                        .saturating_duration_since(Instant::now()),
                );
            }
        }
        if let Some(lease) = work.lease.take() {
            work.lease = poll_lease(s, tx, lease);
        }
    }
    let mut changed = false;
    for _ in 0..CAPACITY {
        let Ok(message) = bridge.inbox.try_recv() else {
            break;
        };
        match message {
            Message::Request(request) => {
                if !request.live() {
                    request.answer(Err("Browser preview request expired".into()));
                    continue;
                }
                let Some(session) = request.params["sessionID"].as_str() else {
                    request.answer(Err("Browser session is missing".into()));
                    continue;
                };
                let work = bridge.sessions.entry(session.to_owned()).or_default();
                changed |= dispatch(s, tx, work, request);
            }
            Message::Step(step) => {
                dispatch_step(s, tx, &mut bridge, step);
            }
        }
    }
    bridge
        .sessions
        .retain(|_, work| work.flight.is_some() || work.lease.is_some());
    s.preview.native_browser_bridge = Some(bridge);
    changed
}

fn release_lease(s: &State, lease: Lease) {
    if let Some(inflight) = lease.inflight {
        let _ = inflight
            .reply
            .try_send(Err("Browser preview target changed".into()));
    }
    if is_target(s, lease.view, &lease.session)
        && let Some(webview) = platform(s, lease.view, &lease.session)
            .filter(|host| host.document().registration == lease.registration)
            .and_then(PlatformHost::webview)
    {
        let _ = webview.page_op(PageOp::ReleaseHandles, None, |_| {});
        if lease.file_chooser_intercepted {
            let _ = webview.page_op(
                PageOp::SetFileChooserIntercept { enabled: false },
                None,
                |_| {},
            );
        }
    }
}

fn lease_valid(s: &State, lease: &Lease, allow_changed: bool) -> bool {
    let owned = route(s, &lease.params, Some(&lease.binding)).is_some_and(|(backend, view, _)| {
        view == lease.view
            && is_target(s, view, &backend.session)
            && preview_connection_matches(s, &backend)
    });
    if !lease.live() || !owned {
        return false;
    }
    platform(s, lease.view, &lease.session)
        .map(PlatformHost::document)
        .is_some_and(|doc| {
            if allow_changed {
                doc.registration == lease.registration
            } else {
                doc.ready
                    && !doc.loading
                    && !doc.off_site
                    && !awaits_content(s, &lease.session)
                    && doc.witness() == lease.document
            }
        })
}

fn poll_lease(s: &mut State, tx: &mut Tx, mut lease: Lease) -> Option<Lease> {
    let allow_changed = lease
        .inflight
        .as_ref()
        .is_some_and(|f| matches!(f.kind, InFlightKind::Op { is_cleanup: true }));
    if !lease_valid(s, &lease, allow_changed) {
        release_lease(s, lease);
        return None;
    }
    if let Some(inflight) = lease.inflight.take() {
        match inflight.content.try_recv() {
            Ok(Ok(raw)) => {
                let result = finish_inflight(s, lease.view, &lease.session, inflight.kind, &raw);
                let _ = inflight.reply.try_send(result);
            }
            Ok(Err(WebViewError::UnsupportedPlatform)) => {
                let _ = inflight.reply.try_send(Err(
                    "This browser action is not supported on this platform".into(),
                ));
            }
            Ok(Err(_)) | Err(codenomad_client::TryRecvError::Closed) => {
                let _ = inflight.reply.try_send(Err(inflight.failure.into()));
            }
            Err(codenomad_client::TryRecvError::Empty) => {
                tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                lease.inflight = Some(inflight);
            }
        }
    } else {
        tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
    }
    Some(lease)
}

fn finish_inflight(
    s: &mut State,
    view: View,
    session: &str,
    kind: InFlightKind,
    raw: &str,
) -> Reply {
    match kind {
        InFlightKind::Snapshot(command) => match platform_mut(s, view, session) {
            Some(platform) => {
                native_browser_snapshot::receive(raw, &command, platform.document_mut())
            }
            None => Err("Browser preview target changed".into()),
        },
        InFlightKind::Screenshot => {
            let parsed: Value = serde_json::from_str(raw)
                .map_err(|_| "Browser screenshot is unavailable".to_string())?;
            let data = parsed["data"]
                .as_str()
                .filter(|data| !data.is_empty() && data.len() <= 16 * 1024 * 1024)
                .ok_or_else(|| "Browser screenshot is unavailable or too large".to_string())?;
            let url = platform(s, view, session)
                .map(|p| p.document().url.clone())
                .unwrap_or_default();
            Ok(json!({ "image": { "mime": "image/png", "data": data }, "url": url }))
        }
        InFlightKind::Op { .. } => {
            let parsed: Value = serde_json::from_str(&doc_text(s, view, session, raw))
                .map_err(|_| "Invalid browser page response".to_string())?;
            if cfg!(target_os = "windows") {
                return Ok(parsed);
            }
            // WebKit reader returns `{"document": "<token>", "result": {...}}`.
            let token = parsed["document"]
                .as_str()
                .filter(|t| !t.is_empty() && t.len() <= 128)
                .ok_or_else(|| "Browser preview target changed".to_string())?;
            let Some(platform) = platform_mut(s, view, session) else {
                return Err("Browser preview target changed".into());
            };
            let doc = platform.document_mut();
            match doc.read_token.as_deref() {
                Some(prev) if prev != token => {
                    doc.revision += 1;
                    doc.read_token = Some(token.to_owned());
                    doc.refs = Default::default();
                    return Err("Browser page document changed; inspect again".into());
                }
                None => doc.read_token = Some(token.to_owned()),
                _ => {}
            }
            let result = parsed["result"].clone();
            if result["error"]["code"] == "unsupported" {
                return Err("This browser action is not supported in WebKit previews".into());
            }
            Ok(result)
        }
    }
}

fn dispatch_step(s: &mut State, tx: &mut Tx, bridge: &mut Bridge, step: PageStep) {
    let mut stale = Work::default();
    let work = match &step {
        PageStep::Begin { params, .. } => {
            let Some(session) = params["sessionID"].as_str() else {
                return;
            };
            Some(bridge.sessions.entry(session.to_owned()).or_default())
        }
        PageStep::Check { lease, .. }
        | PageStep::ResolveRef { lease, .. }
        | PageStep::Op { lease, .. }
        | PageStep::Snapshot { lease, .. }
        | PageStep::Diagnostics { lease, .. }
        | PageStep::End { lease } => bridge
            .sessions
            .values_mut()
            .find(|work| work.lease.as_ref().is_some_and(|l| l.id == *lease)),
    }
    .unwrap_or(&mut stale);
    match step {
        PageStep::Begin {
            params,
            binding,
            expires,
            cancelled,
            reply,
        } => {
            if Instant::now() >= expires || cancelled() {
                let _ = reply.try_send(Err("Browser preview request expired".into()));
                return;
            }
            let Some((backend, view, _)) = route(s, &params, binding.as_ref()) else {
                let _ = reply.try_send(Err(
                    "No connected desktop window has the owning project tab".into(),
                ));
                return;
            };
            let Some(doc) = platform(s, view, &backend.session).map(PlatformHost::document) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if work.flight.is_some()
                || work.lease.is_some()
                || !is_target(s, view, &backend.session)
                || !doc.ready
                || doc.loading
                || doc.off_site
                || doc.site.is_some() != backend.client.relayed()
                || awaits_content(s, &backend.session)
                || !preview_connection_matches(s, &backend)
                || params["target"] != doc.witness()
            {
                let _ = reply.try_send(Err("Browser preview target changed or is busy".into()));
                return;
            }
            bridge.next_lease += 1;
            let id = bridge.next_lease;
            let info = PageBegin {
                url: doc.url.clone(),
                is_cdp: cfg!(target_os = "windows"),
            };
            let document = doc.witness();
            let registration = doc.registration.clone();
            if reply.try_send(Ok((id, info))).is_err() {
                return;
            }
            work.lease = Some(Lease {
                id,
                params,
                binding: backend.clone(),
                view,
                session: backend.session.clone(),
                registration,
                document,
                expires,
                cancelled,
                file_chooser_intercepted: false,
                inflight: None,
            });
            s.preview.native_browser_hold.note_activity(&backend, tx);
            tx.wake_after(expires.saturating_duration_since(Instant::now()));
        }
        PageStep::Check { lease: id, reply } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let url = platform(s, lease.view, &lease.session)
                .map(|p| p.document().url.clone())
                .unwrap_or_default();
            let _ = reply.try_send(Ok(url));
        }
        PageStep::ResolveRef {
            lease: id,
            reference,
            reply,
        } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let resolved = platform(s, lease.view, &lease.session)
                .and_then(|p| p.document().refs.resolve(&reference))
                .ok_or_else(|| "Unknown or stale ref in this preview".to_string());
            let _ = reply.try_send(resolved);
        }
        PageStep::Diagnostics {
            lease: id,
            after,
            reply,
        } => {
            let Some(lease) = work.lease.as_ref().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let result = match platform(s, lease.view, &lease.session)
                .and_then(PlatformHost::webview)
            {
                Some(webview) => match webview.read_diagnostics(after) {
                    Ok(raw) => serde_json::from_str(&doc_text(s, lease.view, &lease.session, &raw))
                        .map_err(|_| "Browser diagnostics are unavailable".to_string()),
                    Err(WebViewError::UnsupportedPlatform) => {
                        Err("Browser diagnostics are unavailable in WebKit previews".into())
                    }
                    Err(_) => Err("Browser diagnostics are unavailable".into()),
                },
                None => Err("Browser preview target changed".into()),
            };
            let _ = reply.try_send(result);
        }
        PageStep::Snapshot {
            lease: id,
            command,
            reply,
        } => {
            let Some(lease) = work.lease.as_mut().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if lease.inflight.is_some() || !lease_valid(s, lease, false) {
                if let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let (sender, content) = bounded(1);
            let wake = s.wake.clone();
            let started = platform(s, lease.view, &lease.session).map(|p| {
                p.snapshot(move |result| {
                    let _ = sender.try_send(result);
                    wake();
                })
            });
            match started {
                Some(Ok(())) => {
                    tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                    lease.inflight = Some(InFlight {
                        kind: InFlightKind::Snapshot(command),
                        content,
                        reply,
                        failure: "Browser preview snapshot is unavailable",
                    });
                }
                _ => {
                    let _ = reply.try_send(Err("Browser preview snapshot is unavailable".into()));
                }
            }
        }
        PageStep::Op {
            lease: id,
            op,
            upload,
            reply,
        } => {
            let is_cleanup = matches!(
                op,
                PageOp::ReleaseHandles | PageOp::SetFileChooserIntercept { enabled: false }
            );
            let Some(lease) = work.lease.as_mut().filter(|l| l.id == id) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            if lease.inflight.is_some() || !lease_valid(s, lease, is_cleanup) {
                if !is_cleanup && let Some(lease) = work.lease.take() {
                    release_lease(s, lease);
                }
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            }
            let Some(host) = platform(s, lease.view, &lease.session) else {
                let _ = reply.try_send(Err("Browser preview target changed".into()));
                return;
            };
            let doc = host.document();
            if let Some(message) = doc.page_op_refusal(&op) {
                let _ = reply.try_send(Err(message.into()));
                return;
            }
            if matches!(op, PageOp::SetFileChooserIntercept { enabled: true }) {
                lease.file_chooser_intercepted = true;
            } else if matches!(op, PageOp::SetFileChooserIntercept { enabled: false }) {
                lease.file_chooser_intercepted = false;
            }
            let is_screenshot = matches!(op, PageOp::Screenshot);
            let expected_doc = doc.read_token.as_deref();
            let failure = if !doc.visible
                && matches!(
                    op,
                    PageOp::Pointer(_)
                        | PageOp::Wheel(_)
                        | PageOp::Keyboard(_)
                        | PageOp::InsertText { .. }
                        | PageOp::Screenshot
                ) {
                "The hidden preview could not send input or capture the page. Show the session's Web preview and inspect the page before retrying."
            } else {
                "Browser preview operation failed"
            };
            if upload.is_some() && doc.uploads.len() >= 16 {
                let _ = reply.try_send(Err("This preview has reached its temporary upload limit. Close and reopen the preview to upload more files.".into()));
                return;
            }
            let (sender, content) = bounded(1);
            let wake = s.wake.clone();
            let started = host.webview().map(|webview| {
                webview.page_op(op, expected_doc, move |result| {
                    let _ = sender.try_send(result);
                    wake();
                })
            });
            match started {
                Some(Ok(())) => {
                    // Only a dispatched batch can back the input's files; a refused one is dropped here.
                    if let Some(directory) = upload
                        && let Some(host) = platform_mut(s, lease.view, &lease.session)
                    {
                        host.document_mut().uploads.push(directory);
                    }
                    tx.wake_after(lease.expires.saturating_duration_since(Instant::now()));
                    lease.inflight = Some(InFlight {
                        kind: if is_screenshot {
                            InFlightKind::Screenshot
                        } else {
                            InFlightKind::Op { is_cleanup }
                        },
                        content,
                        reply,
                        failure,
                    });
                }
                Some(Err(WebViewError::UnsupportedPlatform)) => {
                    let _ = reply.try_send(Err(
                        "This browser action is not supported on this platform".into(),
                    ));
                }
                _ => {
                    let _ = reply.try_send(Err(failure.into()));
                }
            }
        }
        PageStep::End { .. } => {
            if let Some(lease) = work.lease.take() {
                release_lease(s, lease);
            }
        }
    }
}

fn allows_workspace(params: &Value, workspace: &str) -> bool {
    params.get("workspaceIDs").is_none_or(|ids| {
        ids.as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == workspace))
    })
}

/// A proxied page is hidden until its content address is issued.
fn awaits_content(s: &State, session: &str) -> bool {
    s.preview
        .sessions
        .get(session)
        .is_some_and(|entry| entry.loading)
}

fn preview_connection_matches(s: &State, backend: &Backend) -> bool {
    let Some(entry) = s.preview.sessions.get(&backend.session) else {
        return false;
    };
    if backend.client.relayed() {
        entry.site().is_some()
            && entry.proxy_backend.as_ref().is_some_and(|proxy| {
                proxy.base == backend.base && proxy.client.same_connection(&backend.client)
            })
    } else {
        !entry.restricted
    }
}

fn confirm(s: &State, mut flight: Navigation) -> Option<Navigation> {
    let current = route(s, &flight.request.params, flight.request.binding.as_ref());
    if !flight.request.live()
        || !current
            .as_ref()
            .is_some_and(|(_, view, _)| *view == flight.view)
    {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
        return None;
    }
    if awaits_content(s, &flight.session) {
        return Some(flight);
    }
    let Some(platform) = platform(s, flight.view, &flight.session) else {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
        return None;
    };
    let doc = platform.document();
    if flight.registration.is_empty() && is_target(s, flight.view, &flight.session) {
        flight.registration.clone_from(&doc.registration);
    }
    if doc.registration != flight.registration || !is_target(s, flight.view, &flight.session) {
        flight
            .request
            .answer(Err("Browser preview target changed".into()));
    } else if platform.unavailable_key().is_some() {
        flight
            .request
            .answer(Err("Browser preview is unavailable".into()));
    } else if doc.navigation > flight.first_navigation {
        flight
            .request
            .answer(Err("Browser preview navigation changed".into()));
    } else if !doc.loading
        && doc.ready
        && (doc.navigation == flight.first_navigation
            || (matches!(flight.kind, NavKind::Back | NavKind::Forward)
                && doc.revision > flight.initial_revision)
            || (matches!(flight.kind, NavKind::Open | NavKind::Navigate)
                && doc.revision > flight.initial_revision
                && flight.expected_url.as_deref() == Some(doc.url.as_str())))
    {
        let full_load = doc.navigation == flight.first_navigation;
        let ok = (!full_load || doc.success)
            && !doc.off_site
            && current.is_some_and(|(backend, _, _)| {
                doc.site.is_some() == backend.client.relayed()
                    && preview_connection_matches(s, &backend)
            })
            && previews::is_allowed_url(&doc.url);
        let result = if ok {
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

fn dispatch(s: &mut State, tx: &mut Tx, work: &mut Work, mut request: Request) -> bool {
    let Some((backend, view, tab)) = route(s, &request.params, request.binding.as_ref()) else {
        request.answer(Err(
            "No connected desktop window has the owning project tab".into(),
        ));
        return false;
    };
    request.binding = Some(backend.clone());
    let session = &backend.session;
    let empty = Document::default();
    let doc = platform(s, view, session).map_or(&empty, PlatformHost::document);
    let current = is_target(s, view, session)
        && !awaits_content(s, session)
        && doc.site.is_some() == backend.client.relayed()
        && preview_connection_matches(s, &backend);
    if request.method == "browser.probe" {
        let has_preview = super::native_browser_views::retains_target(s, session)
            && s.preview
                .owners
                .get(session)
                .is_some_and(|owner| owner.instance_id == tab);
        let active =
            doc.visible && (view == View::Floating || s.notifications.main_window_focused());
        let available = current && doc.ready && !doc.off_site && !doc.registration.is_empty();
        let result = if available {
            let title: String = platform(s, view, session)
                .and_then(PlatformHost::webview)
                .and_then(|v| v.title())
                .unwrap_or_default()
                .chars()
                .take(2_048)
                .collect();
            let url: String = doc.url.chars().take(16_384).collect();
            json!({"owns":true,"hasPreview":true,"activePreview":active,"available":true, "target":doc.witness(), "registration":doc.registration,
                "loading":doc.loading, "url":url, "title":title, "canGoBack":doc.can_go_back, "canGoForward":doc.can_go_forward,
                "fileUpload":cfg!(target_os = "windows"), "proxied":doc.site.is_some()})
        } else {
            json!({"owns":true,"hasPreview":has_preview,"activePreview":active,"available":false})
        };
        request.answer(Ok(result));
        return false;
    }
    let command = &request.params["command"];
    let nav_kind = match command["action"].as_str() {
        Some("open") => NavKind::Open,
        Some("navigate") => NavKind::Navigate,
        Some("back") => NavKind::Back,
        Some("forward") => NavKind::Forward,
        Some("reload") => NavKind::Reload,
        _ => {
            request.answer(Err(
                "This browser action is not implemented by the Rune preview host".into(),
            ));
            return false;
        }
    };
    let opening = nav_kind == NavKind::Open;
    if work.flight.is_some()
        || work.lease.is_some()
        || awaits_content(s, session)
        || (current && doc.loading)
        || (!opening
            && (!current
                || !doc.ready
                || doc.off_site
                || request.params["target"] != doc.witness()))
    {
        request.answer(Err("Browser preview target changed or is busy".into()));
        return false;
    }
    let old = (doc.registration.clone(), doc.navigation, doc.revision);
    if matches!(nav_kind, NavKind::Back | NavKind::Forward | NavKind::Reload) {
        if nav_kind == NavKind::Back && !doc.can_go_back {
            request.answer(Err("No previous page in browser history".into()));
            return false;
        }
        if nav_kind == NavKind::Forward && !doc.can_go_forward {
            request.answer(Err("No next page in browser history".into()));
            return false;
        }
        s.preview.native_browser_hold.note_activity(&backend, tx);
        let Some(host) = platform_mut(s, view, session) else {
            request.answer(Err("Browser preview target changed".into()));
            return false;
        };
        match nav_kind {
            NavKind::Back => host.go_back(),
            NavKind::Forward => host.go_forward(),
            NavKind::Reload => host.reload(),
            _ => {}
        }
        tx.wake_after(request.expires.saturating_duration_since(Instant::now()));
        work.flight = Some(Navigation {
            request,
            kind: nav_kind,
            view,
            registration: old.0,
            first_navigation: old.1 + 1,
            initial_revision: old.2,
            expected_url: None,
            session: backend.session,
        });
        return true;
    }

    let Some(url) = command["url"]
        .as_str()
        .filter(|url| previews::is_allowed_url(url))
        .and_then(|url| previews::normalize_url(url).ok())
    else {
        request.answer(Err("Browser preview requires an HTTP(S) URL".into()));
        return false;
    };
    if opening && let Some(webview) = platform(s, view, session).and_then(PlatformHost::webview) {
        // Drop old-page diagnostics on explicit open dispatch, including fragment-only opens (#1742).
        webview.restart_diagnostics();
    }
    if current && !doc.off_site && doc.url == url {
        if doc.success {
            s.preview.native_browser_hold.note_activity(&backend, tx);
            let Some(host) = platform_mut(s, view, session) else {
                request.answer(Err("Browser preview target changed".into()));
                return false;
            };
            let doc = host.document_mut();
            doc.revision += 1;
            doc.read_token = None;
            doc.refs = Default::default();
            let bounded_url: String = doc.url.chars().take(16_384).collect();
            request.answer(Ok(
                json!({"url": bounded_url, "registration": doc.registration, "target": doc.witness()}),
            ));
        } else {
            request.answer(Err("Browser preview navigation did not complete".into()));
        }
        return false;
    }
    if !opening {
        s.preview.native_browser_hold.note_activity(&backend, tx);
    }
    match view {
        View::Main => {
            super::open_docked_preview(
                s,
                session,
                &tab,
                Some(&url),
                None,
                Some(backend.clone()),
                tx,
            );
            super::native_browser_views::prepare(s, session);
        }
        View::Floating => super::detached::navigate(s, &url, tx),
    }
    // The view of a proxied page is created once its content address is issued: `confirm`
    // adopts its registration then.
    let registration = platform(s, view, session)
        .filter(|_| is_target(s, view, &backend.session))
        .map(|platform| platform.document().registration.clone())
        .unwrap_or_default();
    if registration.is_empty() && !awaits_content(s, &backend.session) {
        request.answer(Err("Browser preview is unavailable".into()));
        return true;
    }
    let first_navigation = if registration.is_empty() || registration != old.0 {
        1
    } else {
        old.1 + 1
    };
    tx.wake_after(request.expires.saturating_duration_since(Instant::now()));
    work.flight = Some(Navigation {
        request,
        kind: nav_kind,
        view,
        registration,
        first_navigation,
        initial_revision: old.2,
        expected_url: Some(url),
        session: backend.session,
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

    #[test]
    fn a_proxied_document_tells_the_agent_its_site_address() {
        let content = "http://cap.preview.localhost:4999/previews/tok";
        let mut preview = Document::new();
        let evaluate = PageOp::Evaluate {
            script: "location.origin".into(),
            handle: None,
            deadline: Instant::now(),
        };
        assert_eq!(preview.page_op_refusal(&evaluate), None);
        preview.site = super::super::bridge::Site::new(content, "http://localhost:3000/", "tok");
        assert_eq!(
            preview.page_op_refusal(&evaluate),
            Some("JavaScript evaluation is not supported in proxied previews")
        );
        assert_eq!(preview.page_op_refusal(&PageOp::Tree), None);
        preview.observe(&WebViewEvent::SourceChanged(format!("{content}/a")));
        assert_eq!(preview.url, "http://localhost:3000/a");
        // The page it replaced can no longer name itself.
        let current = preview.witness();
        preview.observe(&WebViewEvent::SourceChanged(
            "http://old.preview.localhost:4999/previews/old/".into(),
        ));
        assert_eq!(
            (preview.url.as_str(), preview.witness()),
            ("http://localhost:3000/a", current)
        );
        assert_eq!(
            preview.text(&format!(r#"{{"href":"{content}/b"}}"#)),
            r#"{"href":"http://localhost:3000/b"}"#
        );
        // A page of this machine or of the wider web is not the saved server's to read.
        assert!(!preview.off_site);
        preview.observe(&WebViewEvent::SourceChanged("http://127.0.0.1:631/".into()));
        assert!(preview.off_site);
        preview.observe(&WebViewEvent::SourceChanged(format!("{content}/a")));
        assert!(!preview.off_site);
    }
}
