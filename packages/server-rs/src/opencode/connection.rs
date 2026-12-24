//! Shared OpenCode daemon connection state, binary adoption, invalidation and HTTP request helpers.
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use reqwest::{Client, Method, RequestBuilder, Url};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    POOL_IDLE_TIMEOUT, POOL_IDLE_TIMEOUT_KEEPALIVE_60S, PROXY_IDLE, RECHECK,
    acquire::AcquireFlight,
    admission::{self, Refusal},
    daemon::{self, Endpoint},
    supports_long_keepalive, update,
};
use crate::{App, Shared, bench};

pub(super) struct NativeInner {
    pub(super) client: Client,
    /// Pooled HTTP client with a 30 s idle timeout for OpenCode `>= 2.6.4` (60 s keep-alive).
    pub(super) keepalive_client: Client,
    /// Tracks whether the currently attached endpoint supports the 60 s HTTP keep-alive window.
    pub(super) use_long_keepalive: AtomicBool,
    /// Pool-free HTTP client used by liveness probes so reused keep-alive sockets are never probed.
    pub(super) probe_client: Client,
    pub(super) endpoint: RwLock<Option<Arc<Endpoint>>>,
    pub(super) capabilities: RwLock<admission::Capabilities>,
    /// `None`: the bench's fixture daemon, never rediscovered.
    pub(super) lifecycle: RwLock<Option<daemon::Lifecycle>>,
    pub(super) config_path: RwLock<Option<PathBuf>>,
    pub(super) pinned_binary: AtomicBool,
    /// Serializes async binary resolution + hot-adoption so concurrent config PATCHes
    /// always converge to the latest committed setting.
    pub(super) binary_adopt: tokio::sync::Mutex<()>,
    /// Incremented on invalidation, retirement or binary hot-adoption so stale acquires retry.
    pub(super) generation: AtomicU64,
    pub(super) next_flight_id: AtomicU64,
    /// When the current endpoint was last confirmed; `None` once invalidated.
    pub(super) validated: Mutex<Option<Instant>>,
    #[cfg(test)]
    pub(super) recheck_forced: AtomicBool,
    pub(super) inflight: Mutex<Option<(u64, AcquireFlight)>>,
    /// Coalesces liveness probes triggered by reused-socket transport resets for one endpoint.
    pub(super) health_probing: Mutex<Option<Arc<Endpoint>>>,
    pub(super) retired: tokio::sync::Notify,
}

impl NativeInner {
    pub(super) fn validation_fresh(&self, at: Instant) -> bool {
        #[cfg(test)]
        if self.recheck_forced.load(Ordering::SeqCst) {
            return false;
        }
        at.elapsed() < RECHECK
    }

    pub(super) fn record_validated(&self, slot: &mut Option<Instant>) {
        #[cfg(test)]
        self.recheck_forced.store(false, Ordering::SeqCst);
        *slot = Some(Instant::now());
    }

    pub(super) fn set_endpoint(&self, slot: &mut Option<Arc<Endpoint>>, next: Option<Arc<Endpoint>>) {
        let long_keepalive = next.as_ref().is_some_and(|ep| supports_long_keepalive(&ep.version));
        *slot = next;
        self.use_long_keepalive.store(long_keepalive, Ordering::Release);
    }

    pub(super) fn http_client(&self) -> &Client {
        if self.use_long_keepalive.load(Ordering::Acquire) { &self.keepalive_client } else { &self.client }
    }

    pub(super) fn client_for(&self, endpoint: &Endpoint) -> &Client {
        if supports_long_keepalive(&endpoint.version) { &self.keepalive_client } else { &self.client }
    }
}

#[derive(Clone)]
pub struct Native {
    pub client: Client,
    pub(super) inner: Arc<NativeInner>,
}

impl crate::opencode_wire::HttpClient for Native {
    fn http_client(&self) -> &Client {
        self.inner.http_client()
    }
}

impl crate::opencode_wire::NativeConnection for Native {
    fn client(&self) -> &Client {
        self.inner.http_client()
    }

    fn endpoint(&self) -> Option<Arc<Endpoint>> {
        self.endpoint()
    }

    fn current(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.current(endpoint)
    }

    fn acquire(&self, deadline: Instant) -> futures_util::future::BoxFuture<'_, Result<Arc<Endpoint>, ()>> {
        Box::pin(async move { self.acquire(deadline).await.map_err(|_| ()) })
    }
}

pub struct ConnectionGuard<'a> {
    _validated: std::sync::MutexGuard<'a, Option<Instant>>,
    _endpoint: std::sync::RwLockReadGuard<'a, Option<Arc<Endpoint>>>,
}

/// Port 0 refuses every connection: before the first acquisition, native requests fail
/// like the reference's unconfigured lifecycle.
static UNCONNECTED: std::sync::LazyLock<Url> = std::sync::LazyLock::new(|| Url::parse("http://127.0.0.1:0/").unwrap());

fn build_pooled_client(pool_idle_timeout: Duration) -> Result<Client, reqwest::Error> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .read_timeout(PROXY_IDLE)
        .pool_idle_timeout(pool_idle_timeout)
        .build()
}

impl Native {
    /// The bench's fixture daemon when the positional launch injects it, else the CLI lifecycle of `binary`.
    pub fn connect(binary: &str) -> Result<Self, Box<dyn std::error::Error>> {
        // Keep legacy pooled sockets strictly below OpenCode < 2.6.4's 4-5 s keep-alive timeout;
        // OpenCode >= 2.6.4 raises HTTP keep-alive to 60 s so a 30 s pool idle timeout is safe.
        let client = build_pooled_client(POOL_IDLE_TIMEOUT)?;
        let keepalive_client = build_pooled_client(POOL_IDLE_TIMEOUT_KEEPALIVE_60S)?;
        let probe_client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .read_timeout(Duration::from_secs(2))
            .pool_max_idle_per_host(0)
            .build()?;
        let (endpoint, lifecycle) = if bench::native_endpoint_set() && !crate::config::serve() {
            let (url, password) = bench::native_endpoint().ok_or("The fixture daemon is not attested")?.clone();
            (Some(Arc::new(Endpoint { url, password, version: String::new(), pid: 0 })), None)
        } else {
            (None, Some(daemon::Lifecycle::new(binary.into(), client.clone())))
        };
        let use_long_keepalive =
            AtomicBool::new(endpoint.as_ref().is_some_and(|ep| supports_long_keepalive(&ep.version)));
        let validated = Mutex::new(endpoint.as_ref().map(|_| Instant::now()));
        let inner = Arc::new(NativeInner {
            client: client.clone(),
            keepalive_client,
            use_long_keepalive,
            probe_client,
            endpoint: RwLock::new(endpoint),
            capabilities: RwLock::new(admission::Capabilities::default()),
            lifecycle: RwLock::new(lifecycle),
            config_path: RwLock::new(None),
            pinned_binary: AtomicBool::new(false),
            binary_adopt: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
            next_flight_id: AtomicU64::new(0),
            validated,
            #[cfg(test)]
            recheck_forced: AtomicBool::new(false),
            inflight: Mutex::new(None),
            health_probing: Mutex::new(None),
            retired: tokio::sync::Notify::new(),
        });
        Ok(Self { client, inner })
    }

    pub fn attach_settings(&self, config_path: PathBuf) {
        *self.inner.config_path.write().unwrap() = Some(config_path.clone());
        if let Some(lifecycle) = self.inner.lifecycle.write().unwrap().as_mut() {
            lifecycle.config_path = Some(config_path);
        }
    }

    pub fn pin_binary(&self) {
        self.inner.pinned_binary.store(true, Ordering::Relaxed);
    }

    pub fn is_pinned(&self) -> bool {
        self.inner.pinned_binary.load(Ordering::Relaxed)
    }

    pub fn binary(&self) -> Option<String> {
        self.inner.lifecycle.read().unwrap().as_ref().map(|lifecycle| lifecycle.binary.clone())
    }

    pub(crate) fn config_path(&self) -> Option<PathBuf> {
        self.inner
            .lifecycle
            .read()
            .unwrap()
            .as_ref()
            .and_then(|lifecycle| lifecycle.config_path.clone())
            .or_else(|| self.inner.config_path.read().unwrap().clone())
    }

    pub(crate) fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Acquire)
    }

    pub fn can_restart(&self) -> bool {
        self.inner.lifecycle.read().unwrap().is_some()
    }

    pub fn can_reload(&self) -> bool {
        self.inner.lifecycle.read().unwrap().is_some()
    }

    pub fn capabilities(&self) -> admission::Capabilities {
        *self.inner.capabilities.read().unwrap()
    }

    pub fn lifecycle_for(&self, binary: &str) -> Option<daemon::Lifecycle> {
        let existing = self.inner.lifecycle.read().unwrap();
        let existing = existing.as_ref()?;
        let config_path = existing.config_path.clone().or_else(|| self.inner.config_path.read().unwrap().clone());
        Some(daemon::Lifecycle::with_config(binary.to_owned(), self.client.clone(), config_path))
    }

    /// Hot-adopts a newly configured OpenCode executable for future discovery/startup without
    /// stopping or restarting any running daemon.
    pub fn adopt_binary(&self, binary: &str) {
        if self.is_pinned() {
            return;
        }
        {
            let mut guard = self.inner.lifecycle.write().unwrap();
            let Some(lifecycle) = guard.as_mut() else {
                return;
            };
            if lifecycle.binary == binary {
                return;
            }
            lifecycle.binary = binary.to_owned();
            let mut validated = self.inner.validated.lock().unwrap();
            self.inner.generation.fetch_add(1, Ordering::SeqCst);
            *validated = None;
            *self.inner.inflight.lock().unwrap() = None;
        }
        self.inner.retired.notify_waiters();
    }

    /// Retires client authority for the current shared connection without stopping the daemon,
    /// updates workspace binary labels, and acquires a fresh admitted connection for `binary`.
    pub async fn reconnect(&self, app: &App, binary: &str, deadline: Instant) -> Result<Arc<Endpoint>, Refusal> {
        if self.inner.lifecycle.read().unwrap().is_none() {
            return self.endpoint().ok_or_else(|| Refusal::Failed("OpenCode fixture endpoint is missing".into()));
        }
        {
            let _adopt = self.inner.binary_adopt.lock().await;
            let (selected, _, _) = update::selected_binary(app).await;
            if selected != binary {
                return Err(Refusal::Failed("OpenCode selection changed during activation".into()));
            }
            if !self.is_pinned()
                && let Some(lifecycle) = self.inner.lifecycle.write().unwrap().as_mut()
            {
                lifecycle.binary = binary.to_owned();
            }
            {
                let mut endpoint = self.inner.endpoint.write().unwrap();
                let mut validated = self.inner.validated.lock().unwrap();
                self.inner.generation.fetch_add(1, Ordering::SeqCst);
                self.inner.set_endpoint(&mut endpoint, None);
                *self.inner.capabilities.write().unwrap() = admission::Capabilities::default();
                *validated = None;
                *self.inner.inflight.lock().unwrap() = None;
            }
            self.inner.retired.notify_waiters();
            update_workspace_binaries(app);
        }
        self.acquire(deadline).await
    }

    pub fn endpoint(&self) -> Option<Arc<Endpoint>> {
        self.inner.endpoint.read().unwrap().clone()
    }
    pub fn current(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.guard_current(endpoint).is_some()
    }
    pub fn guard_current(&self, endpoint: &Arc<Endpoint>) -> Option<ConnectionGuard<'_>> {
        let live = self.inner.endpoint.read().unwrap();
        let validated = self.inner.validated.lock().unwrap();
        if live.as_ref().is_some_and(|current| Arc::ptr_eq(current, endpoint)) && validated.is_some() {
            Some(ConnectionGuard { _endpoint: live, _validated: validated })
        } else {
            None
        }
    }
    pub async fn wait_retired(&self, endpoint: &Arc<Endpoint>) {
        loop {
            let notified = self.inner.retired.notified();
            if !self.current(endpoint) {
                return;
            }
            notified.await;
        }
    }
    pub fn url(&self) -> Url {
        self.endpoint().map_or_else(|| UNCONNECTED.clone(), |e| e.url.clone())
    }
    pub fn password(&self) -> String {
        self.endpoint().map(|e| e.password.clone()).unwrap_or_default()
    }

    /// The event stream of `endpoint` ended or failed: the next acquisition discovers again
    /// (and starts the daemon when it is gone). Requests keep it until then.
    pub fn invalidate(&self, endpoint: &Arc<Endpoint>) {
        let _ = self.invalidate_if_current_with(endpoint, || {});
    }

    /// Handles an upstream `reqwest::RequestBuilder::send()` transport failure.
    /// Fresh connection failures (`is_connect()` / `ConnectionRefused`) invalidate `endpoint`
    /// immediately. Resets on a reused pooled socket (such as a keep-alive close race) do not
    /// blindly retire the shared connection or disrupt the SSE bridge; instead they run a single
    /// coalesced liveness probe on a dedicated pool-free HTTP client (validating `/api/info` with
    /// `/api/status` -> `/api/health` fallback on 404 and matching `(version, pid)`) and invalidate
    /// whenever the daemon is unreachable, replaced, or returns a non-2xx/invalid response.
    pub(crate) fn handle_transport_error(&self, endpoint: &Arc<Endpoint>, err: &reqwest::Error) {
        if is_connect_transport_error(err) {
            self.invalidate(endpoint);
            return;
        }
        if self.inner.lifecycle.read().unwrap().is_none() || !self.current(endpoint) {
            return;
        }
        {
            let mut probing = self.inner.health_probing.lock().unwrap_or_else(|e| e.into_inner());
            if probing.as_ref().is_some_and(|active| Arc::ptr_eq(active, endpoint)) {
                return;
            }
            *probing = Some(Arc::clone(endpoint));
        }
        struct ProbeGuard {
            inner: Arc<NativeInner>,
            endpoint: Arc<Endpoint>,
        }
        impl Drop for ProbeGuard {
            fn drop(&mut self) {
                let mut probing = self.inner.health_probing.lock().unwrap_or_else(|e| e.into_inner());
                if probing.as_ref().is_some_and(|active| Arc::ptr_eq(active, &self.endpoint)) {
                    *probing = None;
                }
            }
        }
        let native = self.clone();
        let endpoint = Arc::clone(endpoint);
        let probe_guard = ProbeGuard { inner: Arc::clone(&native.inner), endpoint: Arc::clone(&endpoint) };
        tokio::spawn(async move {
            let _guard = probe_guard;
            if !native.current(&endpoint) {
                return;
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            if !daemon::verify_endpoint_live(&native.inner.probe_client, &endpoint, deadline).await {
                native.invalidate(&endpoint);
            }
        });
    }

    /// Invalidates `endpoint` only if it is still live and validated, invoking `on_retire`
    /// while holding the validation lock and before waking `wait_retired`. Returns `true`
    /// only for the single caller that transitioned `endpoint` to retired.
    pub(crate) fn invalidate_if_current_with(&self, endpoint: &Arc<Endpoint>, on_retire: impl FnOnce()) -> bool {
        let has_lifecycle = self.inner.lifecycle.read().unwrap().is_some();
        if !has_lifecycle {
            return false;
        }
        let live = self.inner.endpoint.read().unwrap();
        if live.as_ref().is_some_and(|e| Arc::ptr_eq(e, endpoint)) {
            let mut validated = self.inner.validated.lock().unwrap();
            self.inner.generation.fetch_add(1, Ordering::SeqCst);
            if validated.take().is_some() {
                on_retire();
                drop(validated);
                drop(live);
                self.inner.retired.notify_waiters();
                return true;
            }
        }
        false
    }

    /// Returns the pooled HTTP client matching the currently attached OpenCode endpoint's
    /// keep-alive window (`30 s` for `>= 2.6.4`, `2 s` for `< 2.6.4` or unknown).
    pub fn http_client(&self) -> &Client {
        self.inner.http_client()
    }

    /// Returns the pooled HTTP client matching `endpoint.version`.
    pub fn client_for(&self, endpoint: &Endpoint) -> &Client {
        self.inner.client_for(endpoint)
    }

    pub fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.http_client().request(method, url).basic_auth("opencode", Some(self.password()))
    }
    pub fn request_at(&self, endpoint: &Endpoint, method: Method, path: &str) -> RequestBuilder {
        self.client_for(endpoint)
            .request(method, endpoint.url.join(path).expect("static native path"))
            .basic_auth("opencode", Some(&endpoint.password))
    }
    pub fn get(&self, path: &str) -> RequestBuilder {
        self.request(Method::GET, self.url().join(path).expect("static native path"))
    }
    /// `POST /api/rpc/<plugin>/<method>` for one Location, pinned to `endpoint`.
    pub fn rpc(&self, endpoint: &Endpoint, route: &str, directory: &str, input: &Value) -> RequestBuilder {
        self.client_for(endpoint)
            .post(endpoint.url.join(&format!("/api/rpc/{route}")).expect("static native path"))
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("location[directory]", directory)])
            .json(&json!({ "input": input }))
    }
}

pub(crate) fn is_connect_transport_error(err: &reqwest::Error) -> bool {
    if err.is_connect() {
        return true;
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = source {
        if cause.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused) {
            return true;
        }
        source = cause.source();
    }
    false
}

/// Returns `true` only when a request failed before receiving any HTTP response due to a stale
/// reused keep-alive connection closing (never on timeouts, fresh connect failures, or HTTP status errors).
pub(crate) fn is_stale_reused_socket_error(err: &reqwest::Error) -> bool {
    if !err.is_request()
        || err.is_timeout()
        || err.is_connect()
        || err.is_status()
        || err.is_builder()
        || err.is_redirect()
    {
        return false;
    }
    let mut matched = false;
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(cause) = source {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            match io_err.kind() {
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut => return false,
                std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof => matched = true,
                _ => {}
            }
        } else if let Some(hyper_err) = cause.downcast_ref::<hyper::Error>() {
            if hyper_err.is_timeout() || hyper_err.is_canceled() {
                return false;
            }
            if hyper_err.is_incomplete_message() || hyper_err.is_closed() {
                matched = true;
            }
        }
        source = cause.source();
    }
    matched
}

/// The same request on a connection of its own that waits for the answer however long OpenCode
/// works; the caller bounds it.
pub(crate) fn without_idle_limit(request: RequestBuilder) -> Result<RequestBuilder, reqwest::Error> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .pool_max_idle_per_host(0)
        .build()?;
    let request = request.build_split().1?;
    Ok(RequestBuilder::from_parts(client, request))
}
/// Sends an upstream request, retrying **once** on a fresh connection when an idempotent
/// `GET` or `HEAD` fails before receiving any HTTP response due to a stale reused keep-alive socket.
pub(crate) async fn send_idempotent_with_retry(request: RequestBuilder) -> Result<reqwest::Response, reqwest::Error> {
    let (client, built) = request.build_split();
    let req = built?;
    let retry = matches!(*req.method(), Method::GET | Method::HEAD).then(|| req.try_clone()).flatten();
    match client.execute(req).await {
        Ok(response) => Ok(response),
        Err(err) if is_stale_reused_socket_error(&err) => match retry {
            Some(retry_req) => client.execute(retry_req).await,
            None => Err(err),
        },
        Err(err) => Err(err),
    }
}

fn update_workspace_binaries(app: &App) {
    let mut store = app.inner.lock().unwrap();
    let path = app.current_binary();
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    for workspace in &mut store.workspaces {
        workspace.binary_id.clone_from(&path);
        workspace.binary_label = label.to_string();
    }
}

/// Resolves the currently configured OpenCode executable and hot-adopts it on `app.native`
/// without restarting any running daemon. Runs in a detached serialized task so concurrent
/// config PATCHes always converge to the latest committed `opencodeBinary` even if the HTTP
/// handler is cancelled mid-wait.
pub async fn adopt_configured_binary(app: &Shared) {
    if app.native.is_pinned() {
        return;
    }
    let app = app.clone();
    let _ = tokio::spawn(async move {
        let _guard = app.native.inner.binary_adopt.lock().await;
        let (binary, _, _) = update::selected_binary(&app).await;
        app.native.adopt_binary(&binary);
        update_workspace_binaries(&app);
    })
    .await;
}
