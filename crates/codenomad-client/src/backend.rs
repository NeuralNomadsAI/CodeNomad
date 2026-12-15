use crate::history::{self, Page, Result};
use crate::http::{Http, client_id, endpoint};
use futures_lite::StreamExt;
use reqwest::Response;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
const DEFERRED_MEDIA_HEADER: &str = "x-codenomad-media";
const DEFERRED_MEDIA_VALUE: &str = "deferred";
pub const HISTORY_PLACEMENT_HEADER: &str = "x-codenomad-history-placement";

#[derive(Clone)]
pub struct Backend {
    pub client: Http,
    pub base: String,
    pub workspace: String,
    pub session: String,
    pub session_directory: Option<String>,
    pub client_id: String,
    pub fresh_mode: bool,
}
impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodeNomadConnection")
    }
}
pub(crate) fn percent_encode_header(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
const PROMPT_UPLOAD_CHUNK: usize = 64 * 1024;

#[cfg(not(target_arch = "wasm32"))]
struct UploadChunks {
    body: Vec<u8>,
    offset: usize,
    progress: std::sync::Arc<tokio::sync::Notify>,
}

#[cfg(not(target_arch = "wasm32"))]
impl futures_lite::Stream for UploadChunks {
    type Item = std::result::Result<Vec<u8>, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if self.offset >= self.body.len() {
            return std::task::Poll::Ready(None);
        }
        self.progress.notify_one();
        if self.offset == 0 && self.body.len() <= PROMPT_UPLOAD_CHUNK {
            let chunk = std::mem::take(&mut self.body);
            return std::task::Poll::Ready(Some(Ok(chunk)));
        }
        let start = self.offset;
        let end = (start + PROMPT_UPLOAD_CHUNK).min(self.body.len());
        self.offset = end;
        std::task::Poll::Ready(Some(Ok(self.body[start..end].to_vec())))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn send_prompt_with_idle_timeout(
    request: reqwest::RequestBuilder,
    idle_timeout: std::time::Duration,
    progress: std::sync::Arc<tokio::sync::Notify>,
) -> std::result::Result<reqwest::Response, crate::prompt::PromptError> {
    enum Step {
        Done(std::result::Result<reqwest::Response, reqwest::Error>),
        Progress,
        Idle,
    }
    let mut send = Box::pin(request.send());
    let mut sleep = Box::pin(tokio::time::sleep(idle_timeout));
    loop {
        match futures_lite::future::or(
            async { Step::Done(send.as_mut().await) },
            futures_lite::future::or(
                async {
                    progress.notified().await;
                    Step::Progress
                },
                async {
                    sleep.as_mut().await;
                    Step::Idle
                },
            ),
        )
        .await
        {
            Step::Done(result) => {
                return result.map_err(|error| {
                    // The dedicated prompt client has no proxy, redirects or retry policy,
                    // and this streamed body cannot be replayed. A refused dial has no HTTP peer.
                    use std::error::Error;
                    let mut cause = error.source();
                    while let Some(source) = cause {
                        if error.is_connect()
                            && source.downcast_ref::<std::io::Error>().is_some_and(|io| {
                                io.kind() == std::io::ErrorKind::ConnectionRefused
                            })
                        {
                            eprintln!(
                                "Session input POST refused before dispatch: connection refused"
                            );
                            return crate::prompt::PromptError::Rejected;
                        }
                        cause = source.source();
                    }
                    send_transport_error(&error)
                });
            }
            Step::Progress => {
                sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_timeout);
            }
            Step::Idle => {
                eprintln!("Session input POST acknowledgement stalled for {idle_timeout:?}");
                return Err(crate::prompt::PromptError::Unconfirmed);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn send_transport_error(error: &reqwest::Error) -> crate::prompt::PromptError {
    // A connection error describes the failed connection, not the dispatch history of the POST.
    if error.is_builder() {
        return crate::prompt::PromptError::Rejected;
    }
    crate::prompt::PromptError::Unconfirmed
}

pub(crate) const PRE_DISPATCH_HEADER: &str = "x-codenomad-before-dispatch";

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn before_dispatch(response: &reqwest::Response) -> bool {
    let mut values = response.headers().get_all(PRE_DISPATCH_HEADER).iter();
    values.next().is_some_and(|value| value == "1") && values.next().is_none()
}

pub(crate) fn classify_http_error(
    status: u16,
    before_dispatch: bool,
) -> crate::prompt::PromptError {
    if status == 401 {
        return crate::prompt::PromptError::AuthenticationRequired { before_dispatch };
    }
    if before_dispatch && (400..600).contains(&status) {
        return crate::prompt::PromptError::Rejected;
    }
    crate::prompt::PromptError::Unconfirmed
}

fn prompt_http_error(status: u16, before_dispatch: bool) -> crate::prompt::PromptError {
    eprintln!("Prompt POST failed: HTTP {status} (before_dispatch={before_dispatch})");
    classify_http_error(status, before_dispatch)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthStatus {
    pub authenticated: bool,
    pub pairing_required: bool,
}

impl Backend {
    /// The local host's base: a saved server's relay base without its `api/backends/<id>/`.
    pub fn host_base(&self) -> &str {
        if !self.client.relayed() {
            return &self.base;
        }
        self.base
            .rfind("api/backends/")
            .map_or(self.base.as_str(), |at| &self.base[..at])
    }

    pub fn same_session_scope(&self, other: &Self) -> bool {
        self.base == other.base
            && self.workspace == other.workspace
            && self.session == other.session
            && self.client.same_connection(&other.client)
    }

    pub fn history_fence(&self) -> HistoryFence {
        HistoryFence {
            backend: self.clone(),
            location: self
                .client
                .sse_hub()
                .placement_revision(&self.workspace, &self.session),
            history: self
                .client
                .sse_hub()
                .history_revision(&self.workspace, &self.session),
            transport: self.client.stream_drop_epoch(),
            revoked: Arc::default(),
        }
    }

    pub async fn connect(address: &str, password: &str) -> Result<Self> {
        Self::connect_with_bootstrap(address, password, None).await
    }
    /// Establish the managed child server cookie without storing its one-use token.
    pub async fn connect_with_bootstrap(
        address: &str,
        password: &str,
        bootstrap_token: Option<&str>,
    ) -> Result<Self> {
        let backend = Self::unauthenticated(address)?;
        backend.authenticate(password, bootstrap_token).await?;
        Ok(backend)
    }

    /// Establish a loopback connection seeded with a renewed managed-session cookie.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_session_cookie(
        address: &str,
        cookie_name: &str,
        session_id: &str,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_session_cookie(address, cookie_name, session_id)?,
            base: crate::http::loopback_endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    /// Establish a Remote Control connection seeded with a persisted paired-device cookie.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_device_cookie(address: &str, token: &str) -> Result<Self> {
        Self::connect_with_pinned_device_cookie(address, token, None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_pinned_device_cookie(
        address: &str,
        token: &str,
        tls_pin: Option<&crate::pairing::TlsPin>,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_device_cookie(address, token, tls_pin)?,
            base: crate::http::https_endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub fn connect_with_device_cookie_for_loopback_test(
        loopback_base: &str,
        origin: &str,
        token: &str,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_device_cookie_for_loopback_test(loopback_base, origin, token)?,
            base: crate::http::loopback_endpoint(loopback_base)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    /// Exchange a single-use HTTPS Remote Control pairing link for a paired device session.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn pair(
        link: &crate::pairing::PairingLink,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        if !link.base.starts_with("https://") {
            return Err(crate::pairing::PairingError::InsecureTransport);
        }
        Self::pair_at(link, &link.base, false).await
    }

    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub async fn pair_loopback(
        link: &crate::pairing::PairingLink,
        loopback_base: &str,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        let base = crate::http::loopback_endpoint(loopback_base)
            .map_err(|_| crate::pairing::PairingError::Unreachable)?;
        Self::pair_at(link, &base, true).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn pair_at(
        link: &crate::pairing::PairingLink,
        base: &str,
        loopback_test: bool,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        use crate::pairing::{PAIR_EXCHANGE_PATH, PairedConnection, PairingError};
        let origin = &link.origin;
        let builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        let tls_pin = link.tls_pin.as_ref();
        let client = crate::http::with_tls_pin(builder, tls_pin)
            .build()
            .map_err(|_| PairingError::Unreachable)?;
        let url = format!("{}{}", base.trim_end_matches('/'), PAIR_EXCHANGE_PATH);
        let mut body = json!({ "code": link.code() });
        if let Some(name) = crate::pairing::native_device_name() {
            body["deviceName"] = json!(name);
        }
        let response = client
            .post(url)
            .timeout(crate::http::REQUEST_TIMEOUT)
            .header(reqwest::header::ORIGIN, origin.as_str())
            .header(
                reqwest::header::USER_AGENT,
                crate::pairing::native_user_agent(),
            )
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                if crate::pairing::is_pin_mismatch(&error) {
                    PairingError::PinMismatch
                } else {
                    PairingError::Unreachable
                }
            })?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::TOO_MANY_REQUESTS => return Err(PairingError::RateLimited),
            reqwest::StatusCode::UNAUTHORIZED => return Err(PairingError::InvalidOrExpired),
            reqwest::StatusCode::CONFLICT => {
                let body = read_json_limited(response, 4096).await.ok();
                return Err(
                    if body.is_some_and(|body| body["code"] == "invitation_full") {
                        PairingError::Full
                    } else {
                        PairingError::Unreachable
                    },
                );
            }
            reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::NOT_FOUND
            | reqwest::StatusCode::METHOD_NOT_ALLOWED
            | reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(PairingError::Unavailable),
            _ => return Err(PairingError::Unreachable),
        }
        let token = crate::pairing::extract_device_cookie(response.headers())
            .ok_or(PairingError::InvalidResponse)?;
        let backend = if loopback_test {
            #[cfg(any(test, feature = "test-support"))]
            {
                Self::connect_with_device_cookie_for_loopback_test(base, origin, &token)
                    .map_err(|_| PairingError::InvalidResponse)?
            }
            #[cfg(not(any(test, feature = "test-support")))]
            {
                return Err(PairingError::InsecureTransport);
            }
        } else {
            Self::connect_with_pinned_device_cookie(base, &token, tls_pin)
                .map_err(|_| PairingError::InvalidResponse)?
        };
        Ok(PairedConnection::new(
            backend,
            origin.clone(),
            token,
            tls_pin.cloned(),
        ))
    }

    /// Extract a loopback session cookie value for local desktop second-window handoff.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn session_cookie(&self, name: &str) -> Option<String> {
        self.client.session_cookie(&self.base, name)
    }

    pub fn unauthenticated(address: &str) -> Result<Self> {
        Ok(Self {
            client: Http::for_endpoint(address)?,
            base: endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    pub async fn authenticate(&self, password: &str, bootstrap_token: Option<&str>) -> Result<()> {
        let base = &self.base;
        let client = &self.client;
        if let Some(token) = bootstrap_token.filter(|v| !v.is_empty()) {
            client
                .post(format!("{base}api/auth/token"))
                .json(&json!({"token":token}))
                .send()
                .await?
                .error_for_status()?;
        }
        if !password.is_empty() {
            self.sign_in("codenomad", password).await?;
        }
        Ok(())
    }
    pub async fn sign_in(&self, username: &str, password: &str) -> Result<()> {
        self.client
            .post(format!("{}api/auth/login", self.base))
            .json(&json!({"username":username,"password":password}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
    pub async fn auth_status_details(&self) -> Result<AuthStatus> {
        let request = self
            .client
            .get(format!("{}api/auth/status", self.base))
            .timeout(std::time::Duration::from_secs(5));
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request.send().await?.error_for_status()?;
        let body = read_json_limited(response, 4096).await?;
        let authenticated = body["authenticated"]
            .as_bool()
            .ok_or("Invalid authentication status")?;
        let pairing_required = body["pairingRequired"].as_bool().unwrap_or(false);
        Ok(AuthStatus {
            authenticated,
            pairing_required,
        })
    }
    pub async fn authentication_status(&self) -> Result<bool> {
        Ok(self.auth_status_details().await?.authenticated)
    }
    pub fn record_message_created(&self, message_id: &str, created_ms: u64) {
        self.client
            .record_message_created(&self.session, message_id, created_ms);
    }

    pub fn record_message_created_if_absent(&self, message_id: &str, created_ms: u64) {
        self.client
            .record_message_created_if_absent(&self.session, message_id, created_ms);
    }

    pub fn message_created(&self, message_id: &str) -> Option<u64> {
        self.client.message_created(&self.session, message_id)
    }

    pub fn record_message_meta(&self, message_id: &str, meta: crate::http::MessageAgentMeta) {
        self.client
            .record_message_meta(&self.session, message_id, meta, true);
    }

    pub fn record_message_meta_if_absent(
        &self,
        message_id: &str,
        meta: crate::http::MessageAgentMeta,
    ) {
        self.client
            .record_message_meta(&self.session, message_id, meta, false);
    }

    pub fn message_meta(&self, message_id: &str) -> Option<crate::http::MessageAgentMeta> {
        self.client.message_meta(&self.session, message_id)
    }

    pub(crate) fn extract_message_meta(row: &Value) -> Option<crate::http::MessageAgentMeta> {
        let bounded = |v: &Value, max: usize| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= max)
                .map(str::to_owned)
        };
        let model = row.get("model").filter(|v| v.is_object());
        let meta = crate::http::MessageAgentMeta {
            agent: bounded(&row["agent"], 128).or_else(|| bounded(&row["mode"], 128)),
            provider_id: model
                .and_then(|m| bounded(&m["providerID"], 256))
                .or_else(|| bounded(&row["providerID"], 256)),
            model_id: model
                .and_then(|m| bounded(&m["id"], 256).or_else(|| bounded(&m["modelID"], 256)))
                .or_else(|| bounded(&row["modelID"], 256)),
            variant: model
                .and_then(|m| bounded(&m["variant"], 128))
                .or_else(|| bounded(&row["variant"], 128)),
        };
        (!meta.is_empty()).then_some(meta)
    }

    fn current_unix_ms() -> Option<u64> {
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .filter(|ms| *ms > 0)
    }

    pub fn set_window_filter(&self, filter: Option<String>) {
        self.client.set_window_filter(filter);
    }

    pub fn window_filter(&self) -> Option<String> {
        self.client.window_filter()
    }

    async fn window_response(&self, target: &Value, prefetch: bool) -> Result<Response> {
        let mut request = self
            .client
            .post(format!(
                "{}api/workspaces/{}/session-history/window",
                self.base, self.workspace
            ))
            .header(
                "x-codenomad-user-files",
                crate::attachments::USER_FILES_REFERENCE,
            )
            .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
            .json(&json!({"sessionID":self.session,"target":target}));
        if let Some(filter) = self.client.window_filter() {
            request = request.header("x-codenomad-window-filter", filter);
        }
        if prefetch {
            request = request.header(HISTORY_PLACEMENT_HEADER, "1");
        }
        Ok(request.send().await?.error_for_status()?)
    }

    async fn read_latest_window(&self) -> Result<(Option<String>, Page, WindowMetadata)> {
        let target = json!({"kind":"latest"});
        let response = self.window_response(&target, true).await?;
        let stamp = history_stamp_header(&response).map(str::to_owned);
        let value = read_json_limited(response, history::WINDOW_BYTES).await?;
        let metadata = window_metadata(&value);
        let page = history::decode_target(value, &target)?;
        Ok((stamp, page, metadata))
    }

    pub async fn prefetch_window_for(
        &self,
        fence: &WindowFence,
    ) -> Option<PrefetchedWindowOutcome> {
        if !fence.placement.is_current() || fence.was_observed() && !fence.is_current() {
            return None;
        }
        futures_lite::future::race(
            async {
                match self.read_latest_window().await {
                    Ok((Some(stamp), page, metadata)) => {
                        Some(PrefetchedWindowOutcome::Page(PrefetchedWindowPage {
                            stamp,
                            page,
                            metadata,
                        }))
                    }
                    Err(error) if error.is::<history::HistoryUnavailable>() => {
                        Some(PrefetchedWindowOutcome::Unavailable)
                    }
                    Ok((None, _, _)) | Err(_) => None,
                }
            },
            async {
                fence.changed().await;
                None
            },
        )
        .await
        .filter(|_| fence.placement.is_current())
    }

    /// Stage-1 fast tail preview via native `GET /api/session/:id/message?limit=N&order=desc`.
    /// Bypasses the session-pruning plugin readiness wait so cold switches paint the visible
    /// bottom viewport immediately while Stage-2 (`prefetch_window_for`) backfills the full
    /// authoritative window in parallel. Never claims emptiness; returns `None` when empty or
    /// invalidated.
    pub async fn prefetch_fast_tail(&self, fence: &WindowFence) -> Option<PrefetchedTailPage> {
        // Fence only on the structural HistoryFence (revert/prune/move/disconnect), not on
        // live streaming deltas: Stage-1 fast_tail paints the bottom rows immediately while
        // the live reader synchronizes the full authoritative window.
        if !fence.placement.is_current() {
            return None;
        }
        let response = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/session/{}/message",
                self.base, self.workspace, self.session
            ))
            .query(&[
                ("limit", FAST_TAIL_LIMIT.to_string()),
                ("order", "desc".into()),
            ])
            .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let value = read_json_limited(response, history::WINDOW_BYTES)
            .await
            .ok()?;
        if !fence.placement.is_current() {
            return None;
        }
        PrefetchedTailPage::from_native_value(value, FAST_TAIL_LIMIT)
    }

    pub async fn page(&self, target: Value) -> Result<Page> {
        let (page, errors) = self.read_window(target).await?;
        errors.publish(self);
        Ok(page)
    }

    pub(crate) async fn read_window(&self, target: Value) -> Result<(Page, WindowMetadata)> {
        // Match the broker's window envelope; other endpoints retain their own limits.
        let value = read_json_limited(
            self.window_response(&target, false).await?,
            history::WINDOW_BYTES,
        )
        .await?;
        let metadata = window_metadata(&value);
        let page = history::decode_target(value, &target)?;
        Ok((page, metadata))
    }
    pub(crate) async fn page_raw_tools(
        &self,
        target: Value,
    ) -> Result<(Vec<(String, Vec<Value>)>, Option<Value>)> {
        let mut v = read_json_limited(
            self.client
                .post(format!(
                    "{}api/workspaces/{}/session-history/window",
                    self.base, self.workspace
                ))
                .header(
                    "x-codenomad-user-files",
                    crate::attachments::USER_FILES_REFERENCE,
                )
                .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
                .json(&json!({"sessionID":self.session,"target":target}))
                .send()
                .await?
                .error_for_status()?,
            history::WINDOW_BYTES,
        )
        .await?;
        if v["status"] != "window" {
            return Err("history unavailable or anchor changed".into());
        }
        let newer = history::cursor(&v["newer"], "after")?;
        if v["latest"].as_bool() != Some(newer.is_none()) {
            return Err("inconsistent latest marker".into());
        }
        let rows = v["messages"]
            .as_array_mut()
            .filter(|rows| rows.len() <= 200)
            .ok_or("invalid history window")?;
        let mut out = Vec::new();
        for row in rows.iter_mut() {
            let row_id = row["id"]
                .as_str()
                .filter(|id| history::valid_id(id))
                .ok_or("invalid history row id")?
                .to_owned();
            let Some(parts) = row["content"].as_array_mut() else {
                continue;
            };
            let mut tools = Vec::new();
            for part in parts.iter_mut() {
                if part["type"] == "tool" {
                    let mut raw = std::mem::take(part);
                    if let Some(items) = raw
                        .get_mut("state")
                        .and_then(|state| state.get_mut("content"))
                        .and_then(Value::as_array_mut)
                    {
                        for item in items.iter_mut() {
                            if matches!(item["type"].as_str(), Some("image" | "file"))
                                && let Some(obj) = item.as_object_mut()
                            {
                                obj.remove("data");
                                obj.remove("uri");
                                obj.remove("url");
                            }
                        }
                    }
                    tools.push(raw);
                }
            }
            if !tools.is_empty() {
                out.push((row_id, tools));
            }
        }
        Ok((out, newer))
    }
    pub async fn background(&self) -> Result<()> {
        self.client
            .post(format!(
                "{}workspaces/{}/instance/api/session/{}/background",
                self.base, self.workspace, self.session
            ))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn empty(&self) -> Result<Page> {
        let page = self.page(json!({"kind":"latest"})).await?;
        if !page.rows.is_empty() {
            return Err("fresh-session mode requires an empty session".into());
        }
        Ok(page)
    }
    pub async fn prompt(
        &self,
        input: &crate::prompt::Prompt,
    ) -> Result<crate::prompt::Acknowledgement> {
        let body = crate::prompt::encode(input)?;
        self.send_encoded_prompt(input.id.as_deref(), body).await
    }
    pub(crate) async fn send_encoded_prompt(
        &self,
        attempted_id: Option<&str>,
        body: Vec<u8>,
    ) -> Result<crate::prompt::Acknowledgement> {
        if self.client.server_identity_mismatch() {
            return Err(crate::prompt::PromptError::Rejected.into());
        }
        if let (Some(id), Some(now)) = (
            attempted_id.filter(|id| history::valid_id(id)),
            Self::current_unix_ms(),
        ) {
            self.record_message_created_if_absent(id, now);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let response = {
            let url = format!(
                "{}workspaces/{}/instance/api/session/{}/prompt",
                self.base, self.workspace, self.session
            );
            let idle_timeout = self.client.prompt_idle_timeout();
            let progress = std::sync::Arc::new(tokio::sync::Notify::new());
            let length = body.len();
            let mut request = self
                .client
                .post_prompt(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::CONTENT_LENGTH, length)
                .body(reqwest::Body::wrap_stream(UploadChunks {
                    body,
                    offset: 0,
                    progress: progress.clone(),
                }));
            if let Some(directory) = &self.session_directory {
                request = request.query(&[("directory", directory.as_str())]).header(
                    "x-codenomad-session-directory",
                    percent_encode_header(directory),
                );
            }
            let response = send_prompt_with_idle_timeout(request, idle_timeout, progress).await?;
            if !response.status().is_success() {
                return Err(prompt_http_error(
                    response.status().as_u16(),
                    before_dispatch(&response),
                )
                .into());
            }
            crate::prompt_receipt::read_with_idle_timeout(response, idle_timeout).await
        };
        #[cfg(target_arch = "wasm32")]
        let response = {
            let idle_timeout = crate::http::PROMPT_IDLE_TIMEOUT;
            // Fetch exposes no upload progress for a byte-array request. Bound the
            // response body by idle time without imposing a wall clock on the upload.
            let receipt = crate::prompt_browser::post(self, "prompt", &body, None).await?;
            if !receipt.response.ok() {
                return Err(prompt_http_error(
                    receipt.response.status(),
                    receipt.before_dispatch(),
                )
                .into());
            }
            crate::prompt_receipt::read_browser(&receipt.response, idle_timeout).await
        };
        let response = response.map_err(|_| crate::prompt::PromptError::Unconfirmed)?;
        let native = response.get("data").unwrap_or(&response);
        if !native.is_object() {
            return Err("invalid prompt acknowledgement".into());
        }
        if native
            .get("sessionID")
            .is_some_and(|session| session != &self.session)
        {
            return Err("prompt acknowledgement belongs to another session".into());
        }
        let id = match native.get("id") {
            Some(Value::String(id)) if !id.is_empty() => Some(id.as_str()),
            None | Some(Value::Null) | Some(Value::String(_))
                if native["sessionID"] == self.session =>
            {
                attempted_id
            }
            _ => None,
        }
        .filter(|id| history::valid_id(id))
        .ok_or("prompt acknowledgement has no valid identity")?;
        if let Some(created) = native["time"]["created"]
            .as_u64()
            .or_else(|| native["created"].as_u64())
            .filter(|ms| *ms > 0)
        {
            self.record_message_created(id, created);
        } else if let Some(now) = Self::current_unix_ms() {
            self.record_message_created_if_absent(id, now);
        }
        Ok(crate::prompt::Acknowledgement { id: id.into() })
    }
    pub(crate) async fn read_activity_session(&self, check_placement: bool) -> Result<Value> {
        let mut request = self.client.get(format!(
            "{}workspaces/{}/instance/api/session/{}",
            self.base, self.workspace, self.session
        ));
        if check_placement {
            request = request.header("x-codenomad-session-placement", "1");
        }
        let response = request.send().await?;
        if check_placement && response.status() == reqwest::StatusCode::FORBIDDEN {
            let body = read_json(response).await?;
            if body["reason"] == "session_located_elsewhere" {
                return Err(ColdPlacementChanged.into());
            }
            return Err("session activity unavailable".into());
        }
        let mut state = read_json(response.error_for_status()?).await?;
        Ok(state.get_mut("data").map(Value::take).unwrap_or(state))
    }

    fn apply_running(page: &mut Page, native: &Value) {
        if let Some(busy) = native["time"]["busy"].as_f64() {
            page.running = busy > native["time"]["idle"].as_f64().unwrap_or(0.0);
        }
    }

    pub(crate) async fn read_running(&self, page: &mut Page) -> Result<()> {
        Self::apply_running(page, &self.read_activity_session(false).await?);
        Ok(())
    }
    pub async fn restore(&self, first: Option<&str>) -> Result<Page> {
        let mut result = if let Some(first) = first {
            match self.page(json!({"kind":"around","messageID":first})).await {
                Ok(mut page) => {
                    if let Some(index) = page.rows.iter().position(|row| row.id == first) {
                        let has_older = index > 0 || page.older.is_some();
                        page.rows.drain(..index);
                        page.older = has_older.then(|| json!({"kind":"before","messageID":first}));
                        page
                    } else {
                        self.page(json!({"kind":"latest"})).await?
                    }
                }
                Err(error) if error.is::<history::AnchorMissing>() => {
                    self.page(json!({"kind":"latest"})).await?
                }
                Err(error) => return Err(error),
            }
        } else {
            self.page(json!({"kind":"latest"})).await?
        };
        let mut cursors = std::collections::HashSet::new();
        for _ in 0..16 {
            let Some(target) = result.newer.clone() else {
                self.read_running(&mut result).await?;
                return Ok(result);
            };
            if !cursors.insert(target.to_string()) {
                return Err("history cursor did not advance".into());
            }
            let next = self.page(target).await?;
            let joined = match history::join(&result.rows, &next.rows) {
                Err(error)
                    if error.is::<history::ReasoningLimit>()
                        || error.is::<history::ResidentLimit>() =>
                {
                    let mut latest = self.page(json!({"kind":"latest"})).await?;
                    self.read_running(&mut latest).await?;
                    return Ok(latest);
                }
                result => result?,
            };
            if joined.len() <= result.rows.len() {
                return Err("history page did not advance".into());
            }
            result.rows = joined;
            result.newer = next.newer;
            result.running = next.running;
            result.user_file_references &= next.user_file_references;
        }
        Err("recovery page budget reached".into())
    }

    pub(crate) async fn reading_window(
        &self,
        target: &crate::recovery::demand::Target,
    ) -> Result<(Page, WindowMetadata)> {
        use crate::recovery::demand::Target;
        let request = match target {
            Target::Latest | Target::JumpLatest => json!({"kind":"latest"}),
            Target::Oldest => json!({"kind":"oldest"}),
            Target::AwaitAnchor => return Err("awaiting an explicit history anchor".into()),
            Target::Around(id) => json!({"kind":"around", "messageID":id}),
        };
        let (mut page, errors) = match (target, self.read_window(request).await) {
            (Target::Around(_), Err(error)) if error.is::<history::AnchorMissing>() => {
                self.read_window(json!({"kind":"latest"})).await?
            }
            (Target::Around(id), Ok((page, _))) if !page.rows.iter().any(|row| &row.id == id) => {
                return Err("resident anchor missing".into());
            }
            (_, result) => result?,
        };
        if matches!(target, Target::Oldest) && page.older.is_some() {
            return Err("oldest history has an older cursor".into());
        }
        self.read_running(&mut page).await?;
        Ok((page, errors))
    }

    pub(crate) async fn confirm_prefetched_window(
        &self,
        mut window: PrefetchedWindowPage,
        fence: &WindowFence,
    ) -> Result<Option<Page>> {
        let native = self.check_cold_placement().await.inspect_err(|error| {
            if error.is::<ColdPlacementChanged>() {
                fence.invalidate();
            }
        })?;
        if window.stamp != history_stamp(&native) {
            fence.invalidate();
            return Ok(None);
        }
        if fence.is_current() {
            Self::apply_running(&mut window.page, &native);
            window.metadata.publish(self);
            Ok(Some(window.page))
        } else {
            Ok(None)
        }
    }

    pub(crate) async fn cold_latest(&self) -> Result<Page> {
        let (window, placement) =
            futures_lite::future::zip(self.read_latest_window(), self.check_cold_placement()).await;
        let (stamp, mut page, metadata, native) = match (window, placement) {
            (_, Err(error)) if error.is::<ColdPlacementChanged>() => return Err(error),
            (Err(error), _) if crate::http::authentication_expired(&error) => return Err(error),
            (_, Err(error)) if crate::http::authentication_expired(&error) => return Err(error),
            (Ok((stamp, page, metadata)), Ok(native)) => (stamp, page, metadata, native),
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        if stamp.is_some_and(|stamp| stamp != history_stamp(&native)) {
            return Err("history unavailable or anchor changed".into());
        }
        Self::apply_running(&mut page, &native);
        metadata.publish(self);
        Ok(page)
    }

    async fn check_cold_placement(&self) -> Result<Value> {
        let native = self.read_activity_session(true).await?;
        let location = &native["location"];
        if native["id"] != self.session
            || location.get("workspaceID").is_some()
            || !self
                .session_directory
                .as_deref()
                .zip(location["directory"].as_str())
                .is_some_and(|(bound, seen)| crate::server_path::same(bound, seen))
        {
            return Err(ColdPlacementChanged.into());
        }
        Ok(native)
    }

    pub(crate) fn extract_error_message(error: &Value) -> Option<String> {
        error
            .get("data")
            .and_then(|d| d.get("message"))
            .and_then(Value::as_str)
            .or_else(|| error.get("message").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(500).collect())
    }

    pub(crate) fn extract_message_error(row: &Value) -> Option<String> {
        let error = match row["type"].as_str().unwrap_or_default() {
            "assistant" => row.get("error"),
            "compaction" if row["status"].as_str() == Some("failed") => row.get("error"),
            "idle" if row["outcome"].as_str() == Some("failed") => row.get("error"),
            _ => None,
        }?;
        Self::extract_error_message(error)
    }

    fn error_scope_key(&self) -> (String, String, String) {
        (
            self.base.clone(),
            self.workspace.clone(),
            self.session.clone(),
        )
    }

    pub fn record_message_error(&self, message_id: &str, message: String) {
        let trimmed = message.trim();
        if message_id.is_empty() || trimmed.is_empty() {
            return;
        }
        let clipped: String = trimmed.chars().take(500).collect();
        let mut table = self.client.session_errors();
        let slot = table.slot_mut(self.error_scope_key());
        slot.insert_message_error(message_id, clipped);
    }

    pub fn set_session_retry(&self, message: Option<String>) {
        let normalized = message.and_then(|m| {
            let trimmed = m.trim();
            (!trimmed.is_empty()).then(|| trimmed.chars().take(500).collect())
        });
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        if normalized.is_some() {
            table.slot_mut(key).retry = normalized;
        } else if let Some(slot) = table.slots.get_mut(&key) {
            slot.retry = None;
        }
    }

    pub fn set_pending_execution_error(&self, message: Option<String>) {
        let normalized = message.and_then(|m| {
            let trimmed = m.trim();
            (!trimmed.is_empty()).then(|| trimmed.chars().take(500).collect())
        });
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        if normalized.is_some() {
            table.slot_mut(key).pending_execution_error = normalized;
        } else if let Some(slot) = table.slots.get_mut(&key) {
            slot.pending_execution_error = None;
        }
    }

    pub fn clear_session_errors(&self) {
        let mut table = self.client.session_errors();
        let key = self.error_scope_key();
        table.slots.remove(&key);
        table.order.retain(|k| k != &key);
    }

    /// Returns up to 3 deduplicated session-level errors matching Legacy `get_recent_errors`:
    /// active `retry.message` first, followed by message-level errors for the given newest-first
    /// message IDs (never tool-part errors), each capped at 500 characters.
    pub fn recent_session_errors(&self, message_ids_newest_first: &[&str]) -> Vec<String> {
        let table = self.client.session_errors();
        let key = self.error_scope_key();
        let Some(slot) = table.slots.get(&key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |raw: &str| -> bool {
            if out.len() >= 3 {
                return true;
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return false;
            }
            let clipped: String = trimmed.chars().take(500).collect();
            if seen.insert(clipped.clone()) {
                out.push(clipped);
            }
            out.len() >= 3
        };
        if let Some(retry) = slot.retry.as_deref()
            && push(retry)
        {
            return out;
        }
        if let Some(pending) = slot.pending_execution_error.as_deref()
            && push(pending)
        {
            return out;
        }
        for id in message_ids_newest_first {
            if let Some(err) = slot.message_errors.get(*id)
                && push(err)
            {
                break;
            }
        }
        out
    }
}

#[derive(Clone)]
pub struct HistoryFence {
    backend: Backend,
    location: u64,
    history: u64,
    transport: u64,
    revoked: Arc<AtomicBool>,
}

pub const FAST_TAIL_LIMIT: usize = 12;

pub struct PrefetchedTailPage {
    pub rows: Vec<history::Row>,
    pub has_older: bool,
    metadata: WindowMetadata,
}

impl PrefetchedTailPage {
    pub(crate) fn from_native_value(value: Value, limit: usize) -> Option<Self> {
        let metadata = window_metadata_from_rows(&value["data"], false);
        let (rows, has_older) = history::decode_tail_messages(value, limit).ok()?;
        (!rows.is_empty()).then_some(Self {
            rows,
            has_older,
            metadata,
        })
    }

    /// Declines the preview if the staged undo boundary is outside the tail.
    /// Only rows before the boundary in native order publish metadata.
    pub fn apply_revert_and_publish(
        mut self,
        backend: &Backend,
        revert_boundary: Option<&str>,
    ) -> Option<(Vec<history::Row>, bool)> {
        if let Some(boundary) = revert_boundary {
            let cut = self.rows.iter().position(|row| row.id == boundary)?;
            self.rows.truncate(cut);
            self.metadata
                .messages
                .retain(|entry| self.rows.iter().any(|row| row.id == entry.id));
        }
        if self.rows.is_empty() {
            return None;
        }
        self.metadata.publish(backend);
        Some((self.rows, self.has_older))
    }
}

pub struct PrefetchedWindowPage {
    pub stamp: String,
    pub page: Page,
    metadata: WindowMetadata,
}

pub enum PrefetchedWindowOutcome {
    Page(PrefetchedWindowPage),
    Unavailable,
}

#[derive(Debug)]
pub(crate) struct ColdPlacementChanged;

impl std::fmt::Display for ColdPlacementChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session scope changed")
    }
}

impl std::error::Error for ColdPlacementChanged {}

#[derive(Default)]
pub(crate) struct WindowMetadata {
    latest: bool,
    messages: Vec<WindowMessageMetadata>,
}

struct WindowMessageMetadata {
    id: String,
    created: Option<u64>,
    agent: Option<crate::http::MessageAgentMeta>,
    error: Option<String>,
}

impl WindowMetadata {
    pub(crate) fn publish(self, backend: &Backend) {
        for WindowMessageMetadata {
            id,
            created,
            agent,
            error,
        } in self.messages
        {
            if let Some(created) = created {
                backend.record_message_created(&id, created);
            }
            if let Some(meta) = agent {
                backend.record_message_meta(&id, meta);
            }
            if let Some(error) = error {
                backend.record_message_error(&id, error);
            }
        }
        if self.latest {
            backend.set_pending_execution_error(None);
        }
    }
}

fn window_metadata(value: &Value) -> WindowMetadata {
    window_metadata_from_rows(&value["messages"], value["latest"].as_bool() == Some(true))
}

fn window_metadata_from_rows(rows: &Value, latest: bool) -> WindowMetadata {
    let messages = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|id| history::valid_id(id))?;
            let created = row["time"]["created"].as_u64().filter(|ms| *ms > 0);
            let agent = (row["type"].as_str() != Some("user")
                && row["role"].as_str() != Some("user"))
            .then(|| Backend::extract_message_meta(row))
            .flatten();
            let error = Backend::extract_message_error(row);
            (created.is_some() || agent.is_some() || error.is_some()).then(|| {
                WindowMessageMetadata {
                    id: id.to_owned(),
                    created,
                    agent,
                    error,
                }
            })
        })
        .collect();
    WindowMetadata { latest, messages }
}

#[derive(Clone, Debug)]
pub struct WindowFence {
    placement: HistoryFence,
    changed: Option<crate::Receiver<()>>,
}

impl WindowFence {
    pub fn boundary(&self) -> HistoryFence {
        self.placement.clone()
    }

    pub(crate) fn invalidate(&self) {
        self.placement.revoked.store(true, Ordering::SeqCst);
        self.placement.backend.client.sse_hub().notify_fence();
        if let Some(changed) = &self.changed {
            changed.close();
        }
    }

    pub(crate) fn matches(&self, backend: &Backend) -> bool {
        let candidate = &self.placement.backend;
        candidate.base == backend.base
            && candidate.workspace == backend.workspace
            && candidate.session == backend.session
            && candidate.client.same_connection(&backend.client)
    }

    pub fn is_current(&self) -> bool {
        self.placement.is_current()
            && self
                .changed
                .as_ref()
                .is_some_and(|watch| !watch.is_closed())
    }

    pub fn preview_current(&self) -> bool {
        self.placement.is_current() && self.changed.as_ref().is_none_or(|watch| !watch.is_closed())
    }

    pub(crate) fn was_observed(&self) -> bool {
        self.changed.is_some()
    }

    pub(crate) async fn changed(&self) {
        if let Some(changed) = &self.changed {
            let _ = changed.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

impl std::fmt::Debug for HistoryFence {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("HistoryFence").finish_non_exhaustive()
    }
}

impl HistoryFence {
    pub(crate) fn subscribe(&self) -> crate::Receiver<()> {
        self.backend.client.sse_hub().subscribe_fence()
    }

    pub(crate) fn watch_window(&self) -> Option<WindowFence> {
        let fence = self.prefetched_window_fence();
        fence.was_observed().then_some(fence)
    }

    pub fn prefetched_window_fence(&self) -> WindowFence {
        let b = &self.backend;
        WindowFence {
            placement: self.clone(),
            changed: b.client.sse_hub().watch_live_window(b),
        }
    }

    pub fn placement_current(&self) -> bool {
        let b = &self.backend;
        self.location
            == b.client
                .sse_hub()
                .placement_revision(&b.workspace, &b.session)
            && self.transport == b.client.stream_drop_epoch()
            && !b.client.has_unattested_stream_drop()
            && !b.client.server_identity_mismatch()
    }

    pub fn is_current(&self) -> bool {
        self.placement_current() && self.history_current()
    }

    pub fn matches_backend_connection(&self, candidate: &Backend) -> bool {
        self.backend.base == candidate.base
            && self.backend.workspace == candidate.workspace
            && self.backend.client.same_connection(&candidate.client)
    }

    pub fn history_current(&self) -> bool {
        let b = &self.backend;
        !self.revoked.load(Ordering::SeqCst)
            && self.history
                == b.client
                    .sse_hub()
                    .history_revision(&b.workspace, &b.session)
    }
}

impl Backend {
    pub fn same_checkout(&self, next: &Self) -> bool {
        self.base == next.base
            && self.workspace == next.workspace
            && self.session_directory.is_some()
            && self.session_directory == next.session_directory
            && self.client.same_connection(&next.client)
    }
}

pub(crate) fn history_stamp_header(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(HISTORY_PLACEMENT_HEADER)?
        .to_str()
        .ok()
}

/// Serializes a JSON value with lexicographically sorted object keys so the
/// stamp matches regardless of whether `serde_json/preserve_order` is enabled.
fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&value.to_string());
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&str, &Value)> =
                map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_unstable_by_key(|(a, _)| *a);
            out.push('{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical_json(item, out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn history_stamp(row: &Value) -> String {
    let mut canonical = String::new();
    canonical.push('[');
    for (index, field) in [
        &row["id"],
        &row["projectID"],
        &row["location"]["directory"],
        &row["revert"],
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            canonical.push(',');
        }
        write_canonical_json(field, &mut canonical);
    }
    canonical.push(']');
    crate::speech::sha256_bytes_hex(canonical.as_bytes())
}

const MAX_ERROR_SESSIONS: usize = 64;
const MAX_ERRORS_PER_SESSION: usize = 256;

#[derive(Default)]
struct SessionErrorSlot {
    retry: Option<String>,
    pending_execution_error: Option<String>,
    message_errors: std::collections::HashMap<String, String>,
    message_order: std::collections::VecDeque<String>,
}

impl SessionErrorSlot {
    fn insert_message_error(&mut self, message_id: &str, message: String) {
        if let Some(existing) = self.message_errors.get_mut(message_id) {
            *existing = message;
            return;
        }
        while self.message_errors.len() >= MAX_ERRORS_PER_SESSION {
            if let Some(oldest) = self.message_order.pop_front() {
                self.message_errors.remove(&oldest);
            } else {
                break;
            }
        }
        self.message_errors.insert(message_id.to_owned(), message);
        self.message_order.push_back(message_id.to_owned());
    }
}

#[derive(Default)]
pub(crate) struct SessionErrorTable {
    slots: std::collections::HashMap<(String, String, String), SessionErrorSlot>,
    order: std::collections::VecDeque<(String, String, String)>,
}

impl SessionErrorTable {
    fn slot_mut(&mut self, key: (String, String, String)) -> &mut SessionErrorSlot {
        if !self.slots.contains_key(&key) {
            while self.slots.len() >= MAX_ERROR_SESSIONS {
                if let Some(oldest) = self.order.pop_front() {
                    self.slots.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
            self.slots.insert(key.clone(), SessionErrorSlot::default());
        }
        self.slots
            .get_mut(&key)
            .expect("session error slot was just inserted")
    }
}

#[derive(Debug)]
pub(crate) struct OversizedResponse;

impl std::fmt::Display for OversizedResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("oversized response")
    }
}

impl std::error::Error for OversizedResponse {}

pub async fn read_json(response: Response) -> Result<Value> {
    read_json_limited(response, 2 * 1024 * 1024).await
}
pub(crate) async fn read_json_limited(response: Response, limit: usize) -> Result<Value> {
    read_json_typed_limited(response, limit).await
}
pub(crate) async fn read_bytes_limited(response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(OversizedResponse.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
pub(crate) async fn read_json_typed_limited<T: serde::de::DeserializeOwned>(
    response: Response,
    limit: usize,
) -> Result<T> {
    let bytes = read_bytes_limited(response, limit).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod session_error_tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn client_http_recent_errors_are_scoped_to_the_attested_server() {
        let connect = |server: &str| {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            assert!(backend.client.attest(server, vec![]));
            backend.workspace = "ws_reused".into();
            backend.session = "ses_reused".into();
            backend
        };
        let first = connect("first");
        let replacement = connect("replacement");
        first.set_session_retry(Some("Retry scheduled".into()));
        assert_eq!(
            first.clone().recent_session_errors(&[]),
            ["Retry scheduled"]
        );
        let errors = replacement.recent_session_errors(&[]);
        first.clear_session_errors();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn extract_message_error_matches_legacy_assistant_compaction_and_idle_shapes() {
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "assistant",
                "error": { "data": { "message": "Provider quota exceeded" }, "message": "fallback" }
            }))
            .as_deref(),
            Some("Provider quota exceeded")
        );
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "assistant",
                "error": { "message": "Authentication expired" }
            }))
            .as_deref(),
            Some("Authentication expired")
        );
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "compaction",
                "status": "failed",
                "error": { "message": "Compaction failed" }
            }))
            .as_deref(),
            Some("Compaction failed")
        );
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "idle",
                "outcome": "failed",
                "error": { "message": "Execution aborted" }
            }))
            .as_deref(),
            Some("Execution aborted")
        );
        // Tool parts, succeeded idle, and user messages never produce session/message errors.
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "idle",
                "outcome": "succeeded",
                "error": { "message": "ignored" }
            })),
            None
        );
        assert_eq!(
            Backend::extract_message_error(&json!({
                "type": "user",
                "error": { "message": "ignored" }
            })),
            None
        );
    }

    #[test]
    fn recent_session_errors_prioritizes_retry_deduplicates_and_caps_at_three() {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = "ws_err".into();
        backend.session = "ses_err".into();
        backend.clear_session_errors();

        let long_msg = "x".repeat(600);
        backend.set_session_retry(Some("Rate limited".into()));
        backend.record_message_error("m4", "Rate limited".into());
        backend.record_message_error("m3", long_msg);
        backend.record_message_error("m2", "Invalid API key".into());
        backend.record_message_error("m1", "Fourth older error".into());

        let errors = backend.recent_session_errors(&["m4", "m3", "m2", "m1"]);
        assert_eq!(errors.len(), 3);
        assert_eq!(errors[0], "Rate limited");
        assert_eq!(errors[1].len(), 500);
        assert_eq!(errors[2], "Invalid API key");

        backend.set_session_retry(None);
        let after_clear = backend.recent_session_errors(&["m3", "m2", "m1"]);
        assert_eq!(after_clear.len(), 3);
        assert_eq!(after_clear[1], "Invalid API key");
        assert_eq!(after_clear[2], "Fourth older error");
        backend.clear_session_errors();
    }

    #[test]
    fn history_stamp_is_invariant_to_revert_object_key_order() {
        let insertion_order: Value = serde_json::from_str(
            r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"messageID":"msg_1","snapshot":"snap_1","files":[{"z":1,"a":2}]}}"#,
        )
        .unwrap();
        let sorted_order: Value = serde_json::from_str(
            r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}}"#,
        )
        .unwrap();
        let expected = crate::speech::sha256_bytes_hex(
            br#"["ses_1","proj_1","/repo",{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}]"#,
        );
        assert_eq!(history_stamp(&insertion_order), expected);
        assert_eq!(history_stamp(&sorted_order), expected);

        let unreverted = json!({
            "id": "ses_1",
            "projectID": "proj_1",
            "location": { "directory": "/repo" }
        });
        assert_eq!(
            history_stamp(&unreverted),
            crate::speech::sha256_bytes_hex(br#"["ses_1","proj_1","/repo",null]"#)
        );
    }
}
