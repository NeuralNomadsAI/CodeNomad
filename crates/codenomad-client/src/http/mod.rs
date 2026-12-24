//! Interchangeable native HTTP and browser fetch adapters; cookies stay in their owner.
use reqwest::Client;
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize},
    },
    time::Duration,
};

mod attestation;
mod auth;
#[cfg(not(target_arch = "wasm32"))]
mod etag_cache;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod etag_cache_tests;
#[cfg(not(target_arch = "wasm32"))]
mod request;
mod session_cache;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod singleflight_tests;
mod url;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use auth::with_tls_pin;
#[cfg(not(target_arch = "wasm32"))]
pub use request::RequestBuilder;
#[cfg(target_arch = "wasm32")]
pub use reqwest::RequestBuilder;

#[cfg(test)]
mod tests;

pub use attestation::ClientDropWatch;
pub(crate) use attestation::StreamDropGuard;
pub(crate) use session_cache::PendingScanState;
pub use session_cache::{ChildSession, MessageAgentMeta, SessionArchiveRead, SessionMeta};
#[cfg(target_arch = "wasm32")]
pub use url::pairing_required;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use url::strict_loopback_origin;
pub use url::{
    authentication_expired, client_id, endpoint, external_http_url, file_url_parts,
    is_loopback_http_url, is_unauthorized, random_uuid_v4,
};
#[cfg(not(target_arch = "wasm32"))]
pub use url::{https_endpoint, loopback_endpoint};

use session_cache::{
    ArchivedSessions, ChildSessionMap, InterruptedSessions, MessageMetaTable, MessageTimestamps,
    SessionMetaStore,
};

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(target_arch = "wasm32"))]
pub const PROMPT_CONNECT_TIMEOUT: Duration = REQUEST_TIMEOUT;
pub const PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(330);
const MAX_TRACKED_DROPS: usize = 64;
const MAX_TRACKED_TIMESTAMPS: usize = 4096;
const MAX_CHILD_SESSIONS: usize = 65_536;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct PromptTransport {
    client: Client,
    idle_timeout: Duration,
}

type DropTable = Arc<Mutex<Vec<(String, u64, usize, bool, bool)>>>;
struct CapabilityState {
    drop_generation: Arc<AtomicU64>,
    observed: Mutex<attestation::ObservedCapabilities>,
    required: AtomicBool,
    identity_mismatch: AtomicBool,
    open_streams: Arc<AtomicUsize>,
    probe_seq: AtomicU64,
    stream_drop_epoch: AtomicU64,
    attested_drop_epoch: AtomicU64,
    archived_sessions: Arc<Mutex<ArchivedSessions>>,
    archived_sessions_version: AtomicU64,
    interrupted_sessions: Mutex<InterruptedSessions>,
    interrupted_sessions_version: AtomicU64,
    session_children: Mutex<ChildSessionMap>,
    session_children_version: AtomicU64,
    session_meta: Mutex<SessionMetaStore>,
    session_meta_version: AtomicU64,
    workspace_names: Mutex<std::collections::HashMap<String, String>>,
    pending_scan_states: Mutex<std::collections::HashMap<String, PendingScanState>>,
    message_timestamps: Mutex<MessageTimestamps>,
    message_meta: Mutex<MessageMetaTable>,
    session_errors: Mutex<crate::backend::SessionErrorTable>,
    window_filter: Arc<Mutex<Option<String>>>,
    /// Workspaces whose last window said why their history can never be read.
    history_unreadable: Mutex<std::collections::HashMap<String, crate::history::Unreadable>>,
    paired_device: AtomicBool,
    tls_pin_mismatch: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    prompt: PromptTransport,
    #[cfg(not(target_arch = "wasm32"))]
    cookies: Arc<dyn reqwest::cookie::CookieStore>,
    #[cfg(not(target_arch = "wasm32"))]
    tls_pin: Option<crate::pairing::TlsPin>,
    #[cfg(not(target_arch = "wasm32"))]
    local_endpoint: bool,
    #[cfg(not(target_arch = "wasm32"))]
    etag_cache: Arc<etag_cache::EtagCache>,
}

#[derive(Clone)]
pub struct Http(
    Client,
    Arc<OnceLock<String>>,
    Arc<crate::stream::Children>,
    Arc<AtomicBool>,
    Arc<[AtomicU64; 3]>,
    DropTable,
    Arc<CapabilityState>,
    Arc<crate::stream::Hub>,
    Option<Arc<RelayAuthority>>,
);

/// Origin of an already observed result. A queued event can keep this identity
/// without holding the HTTP client, credentials or its own stream subscription.
#[derive(Clone)]
pub struct ServerSource {
    base: String,
    host_len: usize,
    connection: Arc<OnceLock<String>>,
}

impl From<&crate::backend::Backend> for ServerSource {
    fn from(backend: &crate::backend::Backend) -> Self {
        Self {
            base: backend.base.clone(),
            host_len: backend.host_base().len(),
            connection: backend.client.1.clone(),
        }
    }
}

impl ServerSource {
    /// A closed stream can expire live attestation after a write has succeeded.
    /// Only use this for local reconciliation, never to authorize another request.
    pub fn matches(&self, target: &crate::backend::Backend) -> bool {
        !target.client.server_identity_mismatch()
            && self.matches_connection(&target.base, &target.client.1)
    }

    pub fn same_server(&self, other: &Self) -> bool {
        self.matches_connection(&other.base, &other.connection)
    }

    fn matches_connection(&self, base: &str, connection: &Arc<OnceLock<String>>) -> bool {
        self.base == base
            && (Arc::ptr_eq(&self.connection, connection)
                || self
                    .connection
                    .get()
                    .is_some_and(|id| connection.get() == Some(id)))
    }

    /// Persistent server identity and saved-server route within the host's data store.
    /// The local host can receive a new port at every launch.
    pub fn storage_identity(&self) -> Option<(&str, &str)> {
        Some((self.connection.get()?, &self.base[self.host_len..]))
    }
}

struct RelayAuthority {
    base: String,
    proof: reqwest::header::HeaderValue,
    tls_pin: Option<crate::pairing::TlsPin>,
    #[cfg(not(target_arch = "wasm32"))]
    local_origin: Option<reqwest::header::HeaderValue>,
}

impl Http {
    pub(crate) fn for_relay(
        &self,
        base: String,
        proof: reqwest::header::HeaderValue,
        tls_pin: Option<crate::pairing::TlsPin>,
    ) -> Self {
        let mut relay = Self::from_parts(
            self.0.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.prompt.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.cookies.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.tls_pin.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.local_endpoint,
            self.6.window_filter.clone(),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let local_origin = strict_loopback_origin(&base)
            .and_then(|origin| reqwest::header::HeaderValue::from_str(&origin).ok());
        relay.8 = Some(Arc::new(RelayAuthority {
            base,
            proof,
            tls_pin,
            #[cfg(not(target_arch = "wasm32"))]
            local_origin,
        }));
        relay
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_local_endpoint(&self) -> bool {
        !self.relayed() && self.6.local_endpoint
    }

    pub fn relay_tls_pin(&self) -> Option<&crate::pairing::TlsPin> {
        self.8.as_ref()?.tls_pin.as_ref()
    }

    pub fn pinned_transport(&self) -> bool {
        self.relay_tls_pin().is_some() || {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.tls_pin().is_some()
            }
            #[cfg(target_arch = "wasm32")]
            {
                false
            }
        }
    }

    pub fn tls_pin_mismatch(&self) -> bool {
        self.6
            .tls_pin_mismatch
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn record_tls_pin_mismatch(&self) {
        self.6
            .tls_pin_mismatch
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn set_window_filter(&self, filter: Option<String>) {
        *self
            .6
            .window_filter
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = filter;
        self.clear_etag_cache();
    }

    pub(crate) fn clear_etag_cache(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.6.etag_cache.clear();
    }

    pub(crate) fn history_unreadable(&self, workspace: &str) -> Option<crate::history::Unreadable> {
        let known = self.6.history_unreadable.lock();
        known
            .unwrap_or_else(|e| e.into_inner())
            .get(workspace)
            .copied()
    }

    pub(crate) fn set_history_unreadable(
        &self,
        workspace: &str,
        cause: Option<crate::history::Unreadable>,
    ) {
        let known = self.6.history_unreadable.lock();
        let mut known = known.unwrap_or_else(|e| e.into_inner());
        match cause {
            Some(cause) => known.insert(workspace.to_owned(), cause),
            None => known.remove(workspace),
        };
    }

    pub fn window_filter(&self) -> Option<String> {
        self.6
            .window_filter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn relayed(&self) -> bool {
        self.8.is_some()
    }

    /// Reopening a saved destination can create a fresh client for the same live relay.
    pub fn same_relay_generation(&self, other: &Self) -> bool {
        matches!((&self.8, &other.8), (Some(a), Some(b)) if a.base == b.base && a.proof == b.proof)
    }
}

pub(crate) fn filter_hides_tool(filter: Option<&str>, name: &str) -> bool {
    let Some(header) = filter else {
        return false;
    };
    let bucket = match name {
        "shell" => "bash",
        "subagent" => "task",
        "read" | "edit" | "write" | "bash" | "grep" | "glob" | "list" | "patch" | "todowrite"
        | "todoread" | "task" | "webfetch" | "websearch" | "question" | "apply_patch" | "skill" => {
            name
        }
        _ => "other",
    };
    for segment in header.split(';') {
        if let Some(tools) = segment.strip_prefix("tools=") {
            if tools == "all" {
                return true;
            }
            if tools.split(',').any(|entry| entry == bucket) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn filter_hides_task(filter: Option<&str>) -> bool {
    filter_hides_tool(filter, "task")
}

impl Http {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn relay_authority(&self, url: &reqwest::Url) -> Option<&str> {
        let relay = self.8.as_ref()?;
        if !url.as_str().starts_with(&relay.base) {
            return None;
        }
        relay.proof.to_str().ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn event_authority(&self, url: &mut reqwest::Url) {
        if let Some(proof) = self.relay_authority(url) {
            url.query_pairs_mut()
                .append_pair("__codenomad_authority", proof);
        }
    }

    fn scoped_request(
        &self,
        client: &Client,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
    ) -> reqwest::RequestBuilder {
        let Some(relay) = &self.8 else {
            return client.request(method, url);
        };
        let Ok(url) = url.into_url() else {
            return client.request(method, "about:blank");
        };
        if url.as_str().starts_with(&relay.base) {
            let request = client
                .request(method, url)
                .header("x-codenomad-backend-authority", relay.proof.clone());
            #[cfg(not(target_arch = "wasm32"))]
            let request = if let Some(origin) = &relay.local_origin {
                request.header(reqwest::header::ORIGIN, origin.clone())
            } else {
                request
            };
            request
        } else {
            client.request(method, url)
        }
    }

    fn request(&self, method: reqwest::Method, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.wrap(
            self.scoped_request(&self.0, method, url)
                .timeout(REQUEST_TIMEOUT),
        )
    }
    /// A write that lasts as long as OpenCode works: the answer ends it, or the loss of the
    /// connection (natively, TCP keepalive finds a server gone silent).
    pub(crate) fn post_unbounded(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.wrap(self.scoped_request(&self.0, reqwest::Method::POST, url))
    }
    fn wrap(&self, request: reqwest::RequestBuilder) -> RequestBuilder {
        #[cfg(target_arch = "wasm32")]
        {
            request.fetch_credentials_same_origin()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            RequestBuilder::new(request, Arc::clone(&self.6.etag_cache))
        }
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::GET, url)
    }
    pub fn head(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::HEAD, url)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn stream_get(&self, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
        self.scoped_request(&self.0, reqwest::Method::GET, url)
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::POST, url)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn post_prompt(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        RequestBuilder::new(
            self.scoped_request(&self.6.prompt.client, reqwest::Method::POST, url),
            Arc::clone(&self.6.etag_cache),
        )
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prompt_idle_timeout(&self) -> Duration {
        self.6.prompt.idle_timeout
    }
    pub fn put(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::PUT, url)
    }
    pub fn patch(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::PATCH, url)
    }
    pub fn delete(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::DELETE, url)
    }
}
