//! Helpers shared across domains: JavaScript text semantics, clocks, capped reads and process families.
pub mod data_owner;
pub mod fastify;
pub mod panic_guard;
pub mod process_group;

use tokio::io::{AsyncRead, AsyncReadExt};

/// JS `\s` (and `String.prototype.trim`) whitespace.
pub fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// JS `decodeURIComponent` (and fast-decode-uri-component): `None` on a malformed escape or UTF-8.
pub fn decode_component(text: &str) -> Option<String> {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::with_capacity(text.len()), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
            out.push((hex(i + 1)? << 4 | hex(i + 2)?) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A fresh, canonical scratch folder for one test.
#[cfg(test)]
pub fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cnrs-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dunce::canonicalize(dir).unwrap()
}

/// Wait for the child to exit before its caller removes a private test directory.
#[cfg(test)]
pub async fn test_child_output(command: &mut tokio::process::Command) -> std::io::Result<std::process::Output> {
    use std::{process::Stdio, time::Duration};

    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::try_join!(child.wait(), read_capped(stdout, 1024 * 1024), read_capped(stderr, 1024 * 1024))
    })
    .await;
    match result {
        Ok(Ok((status, stdout, stderr))) => Ok(std::process::Output { status, stdout, stderr }),
        result => {
            child.kill().await?;
            Err(match result {
                Ok(Err(error)) => error,
                _ => std::io::Error::new(std::io::ErrorKind::TimedOut, "Timed out waiting for fixture child"),
            })
        }
    }
}

/// A child process stream, refused past `max` bytes.
pub async fn read_capped(mut stream: impl AsyncRead + Unpin, max: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    (&mut stream).take((max + 1) as u64).read_to_end(&mut out).await?;
    if out.len() > max { Err(std::io::Error::other("Git output exceeds limit")) } else { Ok(out) }
}

/// Marker extension instructing the HTTP listener to drop the connection with no response bytes
/// (reference parity with Fastify `reply.hijack(); reply.raw.destroy()`).
#[derive(Clone, Copy)]
pub struct AbortResponse;

pub type AbortFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Extension registering an abort future with the connection's `WriteStallIo` so principal
/// revocation, workspace close, or daemon retirement aborts already-buffered socket writes.
#[derive(Clone)]
pub struct CancelWrite(std::sync::Arc<panic_guard::Lock<Option<AbortFuture>>>);

impl CancelWrite {
    pub fn new(fut: AbortFuture) -> Self {
        Self(std::sync::Arc::new(panic_guard::Lock::new(Some(fut))))
    }

    pub fn token(token: tokio_util::sync::CancellationToken) -> Self {
        Self::new(Box::pin(token.cancelled_owned()))
    }

    pub(crate) fn take(&self) -> Option<AbortFuture> {
        self.0.lock().unwrap().take()
    }
}

#[derive(Default)]
struct WriteCancelState {
    generation: u64,
    fut: Option<AbortFuture>,
    body_finished: bool,
}

#[derive(Clone, Default)]
pub struct WriteCancel(std::sync::Arc<panic_guard::Lock<WriteCancelState>>);

impl WriteCancel {
    pub fn new() -> Self {
        Self::default()
    }
    fn set(&self, fut: Option<AbortFuture>) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.body_finished = fut.is_none();
        let old = std::mem::replace(&mut state.fut, fut);
        let generation = state.generation;
        drop(state);
        drop(old);
        generation
    }
    fn mark_finished(&self, generation: u64) {
        let mut state = self.0.lock().unwrap();
        if state.generation == generation {
            state.body_finished = true;
        }
    }
    fn is_finished(&self, generation: u64) -> bool {
        let state = self.0.lock().unwrap();
        state.generation == generation && state.body_finished
    }
}

/// Marks a response body finished so `WriteStallIo::poll_flush` disarms its `CancelWrite` once
/// the final bytes flush and never aborts an idle keep-alive connection on a later workspace close,
/// daemon retirement, or stream-lifetime timer.
struct FinishBody {
    inner: axum::body::Body,
    cancel: WriteCancel,
    generation: u64,
}

impl FinishBody {
    fn mark_finished(&self) {
        self.cancel.mark_finished(self.generation);
    }
}

impl Drop for FinishBody {
    fn drop(&mut self) {
        self.mark_finished();
    }
}

impl hyper::body::Body for FinishBody {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        let result = std::pin::Pin::new(&mut self.inner).poll_frame(cx);
        if matches!(&result, std::task::Poll::Ready(None))
            || (matches!(&result, std::task::Poll::Ready(Some(Ok(_)))) && self.inner.is_end_stream())
        {
            self.mark_finished();
        }
        result
    }

    fn is_end_stream(&self) -> bool {
        let ended = self.inner.is_end_stream();
        if ended {
            self.mark_finished();
        }
        ended
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

pub fn abort_response() -> axum::response::Response {
    let mut response = axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    response.extensions_mut().insert(AbortResponse);
    response
}

use axum::response::IntoResponse;

pub fn abortable_service(
    router: axum::Router,
    cancel: WriteCancel,
) -> impl hyper::service::Service<
    hyper::Request<hyper::body::Incoming>,
    Response = axum::response::Response,
    Error = std::io::Error,
    Future = impl std::future::Future<Output = Result<axum::response::Response, std::io::Error>>,
> {
    hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
        let svc = hyper_util::service::TowerToHyperService::new(router.clone());
        let cancel = cancel.clone();
        async move {
            cancel.set(None);
            let mut res = hyper::service::Service::call(&svc, req).await.map_err(std::io::Error::other)?;
            if res.extensions().get::<AbortResponse>().is_some() {
                return Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "response aborted"));
            }
            if let Some(write) = res.extensions().get::<CancelWrite>()
                && let Some(fut) = write.take()
            {
                let generation = cancel.set(Some(fut));
                let finish_cancel = cancel.clone();
                res = res.map(move |body| {
                    axum::body::Body::new(FinishBody { inner: body, cancel: finish_cancel, generation })
                });
            }
            Ok(res)
        }
    })
}

pub fn stream_abort(
    app: crate::Shared,
    workspace_key: String,
    workspace: crate::Workspace,
    endpoint: std::sync::Arc<crate::opencode::Endpoint>,
    cancel: tokio_util::sync::CancellationToken,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let workspace_closed = async {
            loop {
                let notified = app.workspace_closed.notified();
                if !app
                    .workspace(&workspace_key)
                    .is_ok_and(|current| current.id == workspace.id && current.path == workspace.path)
                {
                    return;
                }
                notified.await;
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = app.native.wait_retired(&endpoint) => {}
            _ = workspace_closed => {}
        }
    })
}

/// Stream abort bound to principal revocation, daemon retirement, and an optional total lifetime
/// (without cancelling on workspace close or server shutdown once a proxied request has been
/// dispatched, matching TS `proxy.ts:37-115` and `http-server.ts:261-273`).
pub fn proxy_stream_abort(
    app: crate::Shared,
    endpoint: std::sync::Arc<crate::opencode::Endpoint>,
    principal: tokio_util::sync::CancellationToken,
    max_duration: Option<std::time::Duration>,
) -> AbortFuture {
    let deadline = max_duration.map(|d| tokio::time::Instant::now() + d);
    Box::pin(async move {
        match deadline {
            Some(at) => tokio::select! {
                biased;
                _ = principal.cancelled() => {}
                _ = app.native.wait_retired(&endpoint) => {}
                _ = tokio::time::sleep_until(at) => {}
            },
            None => tokio::select! {
                biased;
                _ = principal.cancelled() => {}
                _ = app.native.wait_retired(&endpoint) => {}
            },
        }
    })
}

/// Abort future for already-materialized and validated response bodies: cancels only on
/// principal revocation or total stream lifetime cap, so a daemon rotation or workspace close
/// after final validation does not truncate an already-built response (TS `session-media.ts:83-94`,
/// `session-navigation.ts:96-115`, `compatibility/proxy.ts:81-94`).
pub fn materialized_stream_abort(
    principal: tokio_util::sync::CancellationToken,
    max_duration: std::time::Duration,
) -> AbortFuture {
    let deadline = tokio::time::Instant::now() + max_duration;
    Box::pin(async move {
        tokio::select! {
            biased;
            _ = principal.cancelled() => {}
            _ = tokio::time::sleep_until(deadline) => {}
        }
    })
}

pub const RESPONSE_CHUNK: usize = 64 * 1024;
const MEDIA_MEM_UNITS: usize = 1024;
const HISTORY_WINDOW_MEM_UNITS: usize = 640;
const HISTORY_OUTLINE_MEM_UNITS: usize = 896;
const LIST_MEM_UNITS: usize = 4096;

#[derive(Clone, Copy)]
pub enum ResponsePool {
    /// 64 MiB isolated pool for `session-media` images (<= 6 MiB each) so slow list streams
    /// cannot starve image fetches across workspaces.
    Media,
    /// History has separate 40 MiB window and 56 MiB outline pools.
    HistoryWindow,
    HistoryOutline,
    /// 256 MiB pool exclusively for deferred `message.list` (single builder slot, deadlock-free).
    List,
}

static MEDIA_RESPONSE_MEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(MEDIA_MEM_UNITS)));
static HISTORY_WINDOW_RESPONSE_MEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(HISTORY_WINDOW_MEM_UNITS)));
static HISTORY_OUTLINE_RESPONSE_MEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(HISTORY_OUTLINE_MEM_UNITS)));
static LIST_RESPONSE_MEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(LIST_MEM_UNITS)));

pub fn response_memory_units(pool: ResponsePool, bytes: usize) -> u32 {
    let cap = match pool {
        ResponsePool::Media => MEDIA_MEM_UNITS,
        ResponsePool::HistoryWindow => HISTORY_WINDOW_MEM_UNITS,
        ResponsePool::HistoryOutline => HISTORY_OUTLINE_MEM_UNITS,
        ResponsePool::List => LIST_MEM_UNITS,
    };
    bytes.div_ceil(RESPONSE_CHUNK).clamp(1, cap) as u32
}

pub async fn acquire_response_units(
    pool: ResponsePool,
    units: u32,
) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::AcquireError> {
    let sem = match pool {
        ResponsePool::Media => &*MEDIA_RESPONSE_MEM,
        ResponsePool::HistoryWindow => &*HISTORY_WINDOW_RESPONSE_MEM,
        ResponsePool::HistoryOutline => &*HISTORY_OUTLINE_RESPONSE_MEM,
        ResponsePool::List => &*LIST_RESPONSE_MEM,
    };
    sem.clone().acquire_many_owned(units).await
}

pub async fn reserve_response_memory(
    pool: ResponsePool,
    bytes: usize,
) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::AcquireError> {
    acquire_response_units(pool, response_memory_units(pool, bytes)).await
}

pub fn permit_body(
    bytes: axum::body::Bytes,
    mem: Option<tokio::sync::OwnedSemaphorePermit>,
    abort: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
) -> axum::body::Body {
    let mut chunks = std::collections::VecDeque::with_capacity(1);
    if !bytes.is_empty() {
        let len = bytes.len();
        chunks.push_back((bytes, len));
    }
    permit_body_chunks(chunks, mem, None, None, abort)
}

struct HeldChunk {
    bytes: Vec<u8>,
    _mem: Option<tokio::sync::OwnedSemaphorePermit>,
    _slot: Option<tokio::sync::OwnedSemaphorePermit>,
    _guard: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl AsRef<[u8]> for HeldChunk {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// Streams `(bytes, release_backing_bytes)` segments while holding `ResponsePool` permits, an
/// optional concurrency `slot` held until draining completes, and an optional
/// `(large_guard, threshold_bytes)` permit released once remaining backing drops to or below
/// `threshold_bytes`. Each entry specifies how many bytes of backing heap allocation are freed
/// when that segment is popped (`0` for non-final slices of a shared `Bytes`, full backing size
/// on the final slice).
pub fn permit_body_chunks(
    mut chunks: std::collections::VecDeque<(axum::body::Bytes, usize)>,
    mut mem: Option<tokio::sync::OwnedSemaphorePermit>,
    mut slot: Option<tokio::sync::OwnedSemaphorePermit>,
    mut extra_guard: Option<(tokio::sync::OwnedSemaphorePermit, usize)>,
    mut abort: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
) -> axum::body::Body {
    let mut remaining_backing: usize = chunks.iter().map(|(_, backing)| *backing).sum();
    if extra_guard.as_ref().is_some_and(|(_, threshold)| remaining_backing <= *threshold) {
        drop(extra_guard.take());
    }
    let mut done = false;
    axum::body::Body::from_stream(futures_util::stream::poll_fn(move |cx| {
        if done {
            return std::task::Poll::Ready(None);
        }
        if std::future::Future::poll(abort.as_mut(), cx).is_ready() {
            done = true;
            drop(mem.take());
            drop(slot.take());
            drop(extra_guard.take());
            chunks.clear();
            return std::task::Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response stream aborted",
            ))));
        }
        while chunks.front().is_some_and(|(bytes, _)| bytes.is_empty()) {
            if let Some((_, dropped)) = chunks.pop_front() {
                remaining_backing = remaining_backing.saturating_sub(dropped);
            }
        }
        let Some((front, _)) = chunks.front_mut() else {
            done = true;
            drop(mem.take());
            drop(slot.take());
            drop(extra_guard.take());
            return std::task::Poll::Ready(None);
        };
        // Copy out at most `RESPONSE_CHUNK` (64 KiB) and split permit units only once a backing
        // `Bytes` segment is actually popped and dropped, attaching those units to `HeldChunk`.
        let take = front.len().min(RESPONSE_CHUNK);
        let slice = front[..take].to_vec();
        bytes::Buf::advance(front, take);
        if front.is_empty()
            && let Some((_, dropped)) = chunks.pop_front()
        {
            remaining_backing = remaining_backing.saturating_sub(dropped);
        }
        let keep_units = if remaining_backing == 0 { 0 } else { remaining_backing.div_ceil(RESPONSE_CHUNK) };
        let chunk_permit = if keep_units == 0 {
            mem.take()
        } else if let Some(permit) = &mut mem {
            let release = permit.num_permits().saturating_sub(keep_units);
            if release > 0 { permit.split(release) } else { None }
        } else {
            None
        };
        let chunk_slot = if remaining_backing == 0 { slot.take() } else { None };
        let chunk_guard = if extra_guard.as_ref().is_some_and(|(_, threshold)| remaining_backing <= *threshold) {
            extra_guard.take().map(|(permit, _)| permit)
        } else {
            None
        };
        let chunk = axum::body::Bytes::from_owner(HeldChunk {
            bytes: slice,
            _mem: chunk_permit,
            _slot: chunk_slot,
            _guard: chunk_guard,
        });
        std::task::Poll::Ready(Some(Ok::<_, std::io::Error>(chunk)))
    }))
}

/// Bounds continuous write stalls (a peer whose TCP receive window stays full) and immediately
/// aborts buffered writes on principal revocation, workspace close, or daemon retirement without
/// interfering with idle SSE streams.
pub struct WriteStallIo<T> {
    inner: T,
    timeout: std::time::Duration,
    stall: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
    cancel: WriteCancel,
    seen_generation: u64,
    wait_cancel: Option<AbortFuture>,
    aborted: bool,
}

impl<T> WriteStallIo<T> {
    pub fn new(inner: T, timeout: std::time::Duration, cancel: WriteCancel) -> Self {
        Self { inner, timeout, stall: None, cancel, seen_generation: 0, wait_cancel: None, aborted: false }
    }

    fn poll_cancelled(&mut self, cx: &mut std::task::Context<'_>) -> bool {
        {
            let mut state = self.cancel.0.lock().unwrap();
            if state.generation != self.seen_generation {
                self.seen_generation = state.generation;
                self.wait_cancel = state.fut.take();
                self.aborted = false;
            }
        }
        if self.aborted {
            return true;
        }
        if let Some(fut) = &mut self.wait_cancel
            && std::future::Future::poll(fut.as_mut(), cx).is_ready()
        {
            self.wait_cancel = None;
            self.aborted = true;
            return true;
        }
        false
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for WriteStallIo<T> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for WriteStallIo<T> {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.poll_cancelled(cx) {
            this.stall = None;
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response write cancelled",
            )));
        }
        match std::pin::Pin::new(&mut this.inner).poll_write(cx, buf) {
            std::task::Poll::Ready(result) => {
                this.stall = None;
                std::task::Poll::Ready(result)
            }
            std::task::Poll::Pending => {
                if this.poll_cancelled(cx) {
                    this.stall = None;
                    return std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "response write cancelled",
                    )));
                }
                let timer = this.stall.get_or_insert_with(|| Box::pin(tokio::time::sleep(this.timeout)));
                if std::future::Future::poll(timer.as_mut(), cx).is_ready() {
                    this.stall = None;
                    std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "response write stalled",
                    )))
                } else {
                    std::task::Poll::Pending
                }
            }
        }
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_write_vectored(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.poll_cancelled(cx) {
            this.stall = None;
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response write cancelled",
            )));
        }
        match std::pin::Pin::new(&mut this.inner).poll_write_vectored(cx, bufs) {
            std::task::Poll::Ready(result) => {
                this.stall = None;
                std::task::Poll::Ready(result)
            }
            std::task::Poll::Pending => {
                if this.poll_cancelled(cx) {
                    this.stall = None;
                    return std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "response write cancelled",
                    )));
                }
                let timer = this.stall.get_or_insert_with(|| Box::pin(tokio::time::sleep(this.timeout)));
                if std::future::Future::poll(timer.as_mut(), cx).is_ready() {
                    this.stall = None;
                    std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "response write stalled",
                    )))
                } else {
                    std::task::Poll::Pending
                }
            }
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.poll_cancelled(cx) {
            this.stall = None;
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response flush cancelled",
            )));
        }
        match std::pin::Pin::new(&mut this.inner).poll_flush(cx) {
            std::task::Poll::Ready(result) => {
                this.stall = None;
                if result.is_ok() && this.cancel.is_finished(this.seen_generation) {
                    this.wait_cancel = None;
                    this.aborted = false;
                }
                std::task::Poll::Ready(result)
            }
            std::task::Poll::Pending => {
                if this.poll_cancelled(cx) {
                    this.stall = None;
                    return std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "response flush cancelled",
                    )));
                }
                let timer = this.stall.get_or_insert_with(|| Box::pin(tokio::time::sleep(this.timeout)));
                if std::future::Future::poll(timer.as_mut(), cx).is_ready() {
                    this.stall = None;
                    std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "response flush stalled",
                    )))
                } else {
                    std::task::Poll::Pending
                }
            }
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

const LOCAL_HEADER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const LOCAL_SHUTDOWN_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn serve_local(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: tokio_util::sync::CancellationToken,
    on_shutdown: impl FnOnce(),
) -> std::io::Result<()> {
    serve_local_with_drain_timeout(listener, router, shutdown, LOCAL_SHUTDOWN_DRAIN_TIMEOUT, on_shutdown).await
}

async fn serve_local_with_drain_timeout(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: tokio_util::sync::CancellationToken,
    drain_timeout: std::time::Duration,
    on_shutdown: impl FnOnce(),
) -> std::io::Result<()> {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        tokio::select! {
            _ = shutdown.cancelled() => {
                on_shutdown();
                break;
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);
                let router = router.clone();
                let stop = shutdown.clone();
                tasks.spawn(async move {
                    let cancel = WriteCancel::new();
                    let io = WriteStallIo::new(stream, std::time::Duration::from_secs(30), cancel.clone());
                    let service = abortable_service(router, cancel);
                    let local = hyper::service::service_fn(move |mut request: hyper::Request<_>| {
                        request.extensions_mut().insert(axum::extract::ConnectInfo(peer));
                        hyper::service::Service::call(&service, request)
                    });
                    let conn = hyper::server::conn::http1::Builder::new()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(LOCAL_HEADER_READ_TIMEOUT)
                        .serve_connection(hyper_util::rt::TokioIo::new(io), local)
                        .with_upgrades();
                    tokio::pin!(conn);
                    tokio::select! {
                        _ = &mut conn => {}
                        _ = stop.cancelled() => {
                            conn.as_mut().graceful_shutdown();
                            let _ = conn.await;
                        }
                    }
                });
            }
        }
    }
    drop(listener);
    let _ = tokio::time::timeout(drain_timeout, async { while tasks.join_next().await.is_some() {} }).await;
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests;
