use crate::history::{self, Page, Result};
use crate::http::{Http, client_id, endpoint};
use futures_lite::StreamExt;
use reqwest::Response;
use serde_json::{Value, json};
const DEFERRED_MEDIA_HEADER: &str = "x-codenomad-media";
const DEFERRED_MEDIA_VALUE: &str = "deferred";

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
            Step::Done(result) => return result.map_err(|error| send_transport_error(&error)),
            Step::Progress => {
                sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_timeout);
            }
            Step::Idle => return Err(crate::prompt::PromptError::Unconfirmed),
        }
    }
}

pub(crate) fn send_transport_error(error: &reqwest::Error) -> crate::prompt::PromptError {
    #[cfg(not(target_arch = "wasm32"))]
    if error.is_connect() || error.is_builder() {
        return crate::prompt::PromptError::Rejected;
    }
    #[cfg(target_arch = "wasm32")]
    if error.is_builder() {
        return crate::prompt::PromptError::Rejected;
    }
    crate::prompt::PromptError::Unconfirmed
}

async fn read_error_body(response: reqwest::Response) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::time::timeout(
            crate::http::REQUEST_TIMEOUT,
            crate::prompt_receipt::read_with_idle_timeout(response, None),
        )
        .await
        .map_err(|_| crate::prompt::PromptError::Unconfirmed)?
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::prompt_receipt::read(response).await
    }
}

pub(crate) async fn classify_http_error(response: reqwest::Response) -> crate::prompt::PromptError {
    let status = response.status();
    let before_dispatch = response
        .headers()
        .get("x-codenomad-before-dispatch")
        .and_then(|value| value.to_str().ok())
        == Some("1");
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return crate::prompt::PromptError::AuthenticationRequired { before_dispatch };
    }
    if !before_dispatch {
        return crate::prompt::PromptError::Unconfirmed;
    }
    if status.is_client_error() {
        return crate::prompt::PromptError::Rejected;
    }
    match status {
        reqwest::StatusCode::NOT_IMPLEMENTED => {
            if let Ok(body) = read_error_body(response).await
                && body["error"].as_str() == Some("Route not implemented in this prototype")
            {
                return crate::prompt::PromptError::Rejected;
            }
        }
        reqwest::StatusCode::BAD_GATEWAY => {
            if let Ok(body) = read_error_body(response).await
                && matches!(
                    body["error"].as_str(),
                    Some(
                        "session_environment_failed"
                            | "opencode_unavailable_before_send"
                            | "OpenCode service is not ready"
                            | "PROVIDER_ACCOUNT_SELECTION_FAILED"
                    )
                )
            {
                return crate::prompt::PromptError::Rejected;
            }
        }
        reqwest::StatusCode::SERVICE_UNAVAILABLE => {
            if let Ok(body) = read_error_body(response).await
                && matches!(
                    body["error"].as_str(),
                    Some(
                        "Mission schedule carrier ownership could not be verified"
                            | "Conversation permissions unavailable"
                            | "Git ownership could not be verified"
                            | "Session mutation transport is unavailable"
                    )
                )
            {
                return crate::prompt::PromptError::Rejected;
            }
        }
        _ => {}
    }
    crate::prompt::PromptError::Unconfirmed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthStatus {
    pub authenticated: bool,
    pub pairing_required: bool,
}

impl Backend {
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
        Ok(Self {
            client: Http::with_device_cookie(address, token)?,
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
        Self::pair_at(&link.origin, &link.base, link.code(), false).await
    }

    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub async fn pair_loopback(
        link: &crate::pairing::PairingLink,
        loopback_base: &str,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        let base = crate::http::loopback_endpoint(loopback_base)
            .map_err(|_| crate::pairing::PairingError::Unreachable)?;
        Self::pair_at(&link.origin, &base, link.code(), true).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn pair_at(
        origin: &str,
        base: &str,
        code: &str,
        loopback_test: bool,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        use crate::pairing::{PAIR_EXCHANGE_PATH, PairedConnection, PairingError};
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| PairingError::Unreachable)?;
        let url = format!("{}{}", base.trim_end_matches('/'), PAIR_EXCHANGE_PATH);
        let response = client
            .post(url)
            .timeout(crate::http::REQUEST_TIMEOUT)
            .header(reqwest::header::ORIGIN, origin)
            .header(
                reqwest::header::USER_AGENT,
                crate::pairing::native_user_agent(),
            )
            .json(&json!({ "code": code }))
            .send()
            .await
            .map_err(|_| PairingError::Unreachable)?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::TOO_MANY_REQUESTS => return Err(PairingError::RateLimited),
            reqwest::StatusCode::BAD_REQUEST
            | reqwest::StatusCode::UNAUTHORIZED
            | reqwest::StatusCode::GONE => return Err(PairingError::InvalidOrExpired),
            reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::NOT_FOUND
            | reqwest::StatusCode::METHOD_NOT_ALLOWED => return Err(PairingError::Unavailable),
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
            Self::connect_with_device_cookie(base, &token)
                .map_err(|_| PairingError::InvalidResponse)?
        };
        Ok(PairedConnection::new(backend, origin.to_owned(), token))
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

    pub async fn page(&self, target: Value) -> Result<Page> {
        // Match the broker's window envelope; other endpoints retain their own limits.
        let value = read_json_limited(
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
        if let Some(rows) = value["messages"].as_array() {
            for row in rows {
                if let Some(id) = row["id"].as_str().filter(|id| history::valid_id(id)) {
                    if let Some(created) = row["time"]["created"].as_u64().filter(|ms| *ms > 0) {
                        self.record_message_created(id, created);
                    }
                    if row["type"].as_str() != Some("user")
                        && row["role"].as_str() != Some("user")
                        && let Some(meta) = Self::extract_message_meta(row)
                    {
                        self.record_message_meta(id, meta);
                    }
                }
            }
        }
        history::decode_target(value, &target)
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
        let url = format!(
            "{}workspaces/{}/instance/api/session/{}/prompt",
            self.base, self.workspace, self.session
        );
        #[cfg(not(target_arch = "wasm32"))]
        let (response, idle_timeout) = {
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
            (response, Some(idle_timeout))
        };
        #[cfg(target_arch = "wasm32")]
        let (response, idle_timeout) = {
            let mut request = self
                .client
                .post_prompt(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
            if let Some(directory) = &self.session_directory {
                request = request.query(&[("directory", directory.as_str())]).header(
                    "x-codenomad-session-directory",
                    percent_encode_header(directory),
                );
            }
            let response = request
                .send()
                .await
                .map_err(|error| send_transport_error(&error))?;
            (response, None)
        };
        if !response.status().is_success() {
            return Err(classify_http_error(response).await.into());
        }
        let response = crate::prompt_receipt::read_with_idle_timeout(response, idle_timeout)
            .await
            .map_err(|_| crate::prompt::PromptError::Unconfirmed)?;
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
            None | Some(Value::Null) => attempted_id,
            Some(Value::String(id)) if id.is_empty() => attempted_id,
            Some(id) => id.as_str(),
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
    async fn read_running(&self, page: &mut Page) -> Result<()> {
        let state = read_json(
            self.client
                .get(format!(
                    "{}workspaces/{}/instance/api/session/{}",
                    self.base, self.workspace, self.session
                ))
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        let native = state.get("data").unwrap_or(&state);
        if let Some(busy) = native["time"]["busy"].as_f64() {
            page.running = busy > native["time"]["idle"].as_f64().unwrap_or(0.0);
        }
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
    ) -> Result<Page> {
        use crate::recovery::demand::Target;
        let request = match target {
            Target::Latest => json!({"kind":"latest"}),
            Target::Around(id) => json!({"kind":"around", "messageID":id}),
        };
        let mut page = match (target, self.page(request).await) {
            (Target::Around(_), Err(error)) if error.is::<history::AnchorMissing>() => {
                self.page(json!({"kind":"latest"})).await?
            }
            (Target::Around(id), Ok(page)) if !page.rows.iter().any(|row| &row.id == id) => {
                return Err("resident anchor missing".into());
            }
            (_, result) => result?,
        };
        self.read_running(&mut page).await?;
        Ok(page)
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
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(OversizedResponse.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
