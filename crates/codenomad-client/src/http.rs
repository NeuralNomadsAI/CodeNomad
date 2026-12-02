//! Interchangeable native HTTP and browser fetch adapters; cookies stay in their owner.
use crate::history::Result;
use reqwest::{Client, RequestBuilder};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(target_arch = "wasm32"))]
pub const PROMPT_CONNECT_TIMEOUT: Duration = REQUEST_TIMEOUT;
pub const PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(330);
const MAX_TRACKED_DROPS: usize = 64;
const MAX_TRACKED_TIMESTAMPS: usize = 4096;
const MAX_CHILD_SESSIONS: usize = 65_536;

#[derive(Default)]
struct MessageTimestamps {
    values: std::collections::HashMap<(String, String), u64>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageTimestamps {
    fn record(&mut self, session: &str, message_id: &str, created_ms: u64, overwrite: bool) {
        if created_ms == 0 || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = created_ms;
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), created_ms);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<u64> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageAgentMeta {
    pub agent: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
}

impl MessageAgentMeta {
    pub fn is_empty(&self) -> bool {
        self.agent.is_none() && self.model_id.is_none()
    }
}

#[derive(Default)]
struct MessageMetaTable {
    values: std::collections::HashMap<(String, String), MessageAgentMeta>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageMetaTable {
    fn record(&mut self, session: &str, message_id: &str, meta: MessageAgentMeta, overwrite: bool) {
        if meta.is_empty() || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = meta;
            } else {
                if existing.agent.is_none() {
                    existing.agent = meta.agent;
                }
                if existing.provider_id.is_none() {
                    existing.provider_id = meta.provider_id;
                }
                if existing.model_id.is_none() {
                    existing.model_id = meta.model_id;
                }
                if existing.variant.is_none() {
                    existing.variant = meta.variant;
                }
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), meta);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .cloned()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct PromptTransport {
    client: Client,
    idle_timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildSession {
    pub id: String,
    pub title: String,
    pub parent_id: String,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionMeta {
    pub directory: String,
    pub updated: u64,
}

type ChildSessionMap =
    std::collections::HashMap<String, std::collections::HashMap<String, Vec<ChildSession>>>;
type SessionMetaMap = std::collections::HashMap<(String, String), SessionMeta>;

#[derive(Default)]
struct ArchivedSessions {
    flags: HashSet<(String, String)>,
    version: u64,
    readers: BTreeSet<u64>,
    // Keep an observation only while an older read could overwrite it.
    observed: HashMap<(String, String), u64>,
}

impl ArchivedSessions {
    fn next_version(&mut self) -> u64 {
        self.version += 1;
        self.version
    }

    fn update(&mut self, version: u64, project_id: &str, session_id: String, archived: bool) {
        const MAX_ARCHIVED_FLAGS: usize = 65_536;
        let key = (project_id.to_owned(), session_id);
        if self.observed.get(&key).is_some_and(|&seen| seen > version) {
            return;
        }
        if self.readers.first().is_some_and(|&oldest| oldest < version) {
            self.observed.insert(key.clone(), version);
        }
        if archived {
            if self.flags.len() < MAX_ARCHIVED_FLAGS {
                self.flags.insert(key);
            }
        } else {
            self.flags.remove(&key);
        }
    }
}

pub struct SessionArchiveRead {
    cache: Arc<Mutex<ArchivedSessions>>,
    version: u64,
}

impl Drop for SessionArchiveRead {
    fn drop(&mut self) {
        let mut archive = self.cache.lock().unwrap();
        let oldest = archive.readers.first() == Some(&self.version);
        archive.readers.remove(&self.version);
        if oldest {
            match archive.readers.first().copied() {
                Some(next) => archive.observed.retain(|_, version| *version > next),
                None => archive.observed.clear(),
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct PendingScanState {
    pub(crate) cursor: usize,
    pub(crate) pending_splits: Vec<Vec<String>>,
    pub(crate) max_batch_size: Option<usize>,
}

type DropTable = Arc<Mutex<Vec<(String, u64, usize, bool, bool)>>>;
struct CapabilityState {
    drop_generation: Arc<AtomicU64>,
    observed: Mutex<(u64, u64, bool, bool)>,
    required: AtomicBool,
    identity_mismatch: AtomicBool,
    open_streams: Arc<AtomicUsize>,
    probe_seq: AtomicU64,
    stream_drop_epoch: AtomicU64,
    attested_drop_epoch: AtomicU64,
    archived_sessions: Arc<Mutex<ArchivedSessions>>,
    interrupted_sessions: Mutex<std::collections::HashMap<(String, String), u64>>,
    session_children: Mutex<ChildSessionMap>,
    session_meta: Mutex<SessionMetaMap>,
    workspace_names: Mutex<std::collections::HashMap<String, String>>,
    pending_scan_states: Mutex<std::collections::HashMap<String, PendingScanState>>,
    message_timestamps: Mutex<MessageTimestamps>,
    message_meta: Mutex<MessageMetaTable>,
    paired_device: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    prompt: PromptTransport,
    #[cfg(not(target_arch = "wasm32"))]
    cookies: Arc<dyn reqwest::cookie::CookieStore>,
}

struct GuardState {
    opened: bool,
    closed: bool,
    recorded: bool,
    counted: bool,
}

pub(crate) struct StreamDropGuard {
    drops: DropTable,
    client_id: String,
    open_streams: Arc<AtomicUsize>,
    drop_generation: Arc<AtomicU64>,
    state: Mutex<GuardState>,
}

impl StreamDropGuard {
    pub(crate) fn try_mark_open(&self, client: &Http, count_open_stream: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.closed || state.opened {
            return false;
        }
        state.opened = true;
        state.counted = count_open_stream;
        if count_open_stream {
            self.open_streams.fetch_add(1, Ordering::SeqCst);
        }
        client.mark_stream_opened(&self.client_id);
        true
    }

    pub(crate) fn close_and_revoke(
        &self,
        client: &Http,
        _count_open_stream: bool,
        record_drop: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        let was_open = std::mem::replace(&mut state.opened, false);
        if std::mem::replace(&mut state.counted, false)
            && self.open_streams.fetch_sub(1, Ordering::SeqCst) == 1
        {
            self.drop_generation.fetch_add(1, Ordering::SeqCst);
        }
        if record_drop && !state.recorded {
            state.recorded = true;
            client.record_transport_drop(&self.client_id, was_open);
        }
    }
}

impl Drop for StreamDropGuard {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            state.opened = false;
            if std::mem::replace(&mut state.counted, false)
                && self.open_streams.fetch_sub(1, Ordering::SeqCst) == 1
            {
                self.drop_generation.fetch_add(1, Ordering::SeqCst);
            }
        }
        let mut drops = self.drops.lock().unwrap();
        if let Some((_, _, active, _, _)) = drops
            .iter_mut()
            .find(|(id, _, _, _, _)| id == &self.client_id)
        {
            *active = active.saturating_sub(1);
        }
    }
}

pub struct ClientDropWatch {
    drops: DropTable,
    client_ids: Vec<String>,
}

impl Drop for ClientDropWatch {
    fn drop(&mut self) {
        let mut drops = self.drops.lock().unwrap();
        for client_id in &self.client_ids {
            if let Some((_, _, active, _, _)) =
                drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
            {
                *active = active.saturating_sub(1);
            }
        }
    }
}

#[derive(Clone)]
pub struct Http(
    Client,
    Arc<OnceLock<Identity>>,
    Arc<crate::stream::Children>,
    Arc<AtomicBool>,
    Arc<[AtomicU64; 3]>,
    DropTable,
    Arc<CapabilityState>,
    Arc<crate::stream::Hub>,
    Option<Arc<RelayAuthority>>,
);
struct RelayAuthority {
    base: String,
    proof: reqwest::header::HeaderValue,
}
struct Identity {
    server: String,
    capabilities: Vec<String>,
}
#[cfg(not(target_arch = "wasm32"))]
struct OriginCookieJar {
    origin: (String, Option<String>, Option<u16>),
    inner: reqwest::cookie::Jar,
}

#[cfg(not(target_arch = "wasm32"))]
impl OriginCookieJar {
    fn new(url: &reqwest::Url) -> Self {
        Self {
            origin: (
                url.scheme().to_owned(),
                url.host_str().map(str::to_owned),
                url.port_or_known_default(),
            ),
            inner: reqwest::cookie::Jar::default(),
        }
    }

    fn matches(&self, url: &reqwest::Url) -> bool {
        url.scheme() == self.origin.0
            && url.host_str() == self.origin.1.as_deref()
            && url.port_or_known_default() == self.origin.2
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl reqwest::cookie::CookieStore for OriginCookieJar {
    fn set_cookies(
        &self,
        cookie_headers: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>,
        url: &reqwest::Url,
    ) {
        if self.matches(url) {
            self.inner.set_cookies(cookie_headers, url);
        }
    }

    fn cookies(&self, url: &reqwest::Url) -> Option<reqwest::header::HeaderValue> {
        self.matches(url).then(|| self.inner.cookies(url)).flatten()
    }
}

impl Http {
    #[cfg(not(target_arch = "wasm32"))]
    fn build_prompt_transport<C: reqwest::cookie::CookieStore + 'static>(
        cookies: Arc<C>,
        connect_timeout: Duration,
        idle_timeout: Duration,
        default_headers: Option<reqwest::header::HeaderMap>,
    ) -> Result<PromptTransport> {
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .cookie_provider(cookies)
            .connect_timeout(connect_timeout);
        if let Some(headers) = default_headers {
            builder = builder.default_headers(headers);
        }
        let client = builder.build()?;
        Ok(PromptTransport {
            client,
            idle_timeout,
        })
    }
    fn from_parts(
        client: Client,
        #[cfg(not(target_arch = "wasm32"))] prompt: PromptTransport,
        #[cfg(not(target_arch = "wasm32"))] cookies: Arc<dyn reqwest::cookie::CookieStore>,
    ) -> Self {
        Self(
            client,
            Arc::new(OnceLock::new()),
            Arc::default(),
            Arc::new(AtomicBool::new(true)),
            Arc::new(std::array::from_fn(|_| AtomicU64::new(0))),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(CapabilityState {
                drop_generation: Arc::new(AtomicU64::new(0)),
                observed: Mutex::new((0, 0, false, false)),
                required: AtomicBool::new(false),
                identity_mismatch: AtomicBool::new(false),
                open_streams: Arc::new(AtomicUsize::new(0)),
                probe_seq: AtomicU64::new(0),
                stream_drop_epoch: AtomicU64::new(0),
                attested_drop_epoch: AtomicU64::new(0),
                archived_sessions: Arc::default(),
                interrupted_sessions: Mutex::new(std::collections::HashMap::new()),
                session_children: Mutex::new(std::collections::HashMap::new()),
                session_meta: Mutex::new(std::collections::HashMap::new()),
                workspace_names: Mutex::new(std::collections::HashMap::new()),
                pending_scan_states: Mutex::new(std::collections::HashMap::new()),
                message_timestamps: Mutex::new(MessageTimestamps::default()),
                message_meta: Mutex::new(MessageMetaTable::default()),
                paired_device: AtomicBool::new(false),
                #[cfg(not(target_arch = "wasm32"))]
                prompt,
                #[cfg(not(target_arch = "wasm32"))]
                cookies,
            }),
            Arc::default(),
            None,
        )
    }
    pub(crate) fn record_message_created(&self, session: &str, message_id: &str, created_ms: u64) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, true);
        }
    }

    pub(crate) fn record_message_created_if_absent(
        &self,
        session: &str,
        message_id: &str,
        created_ms: u64,
    ) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, false);
        }
    }

    pub(crate) fn message_created(&self, session: &str, message_id: &str) -> Option<u64> {
        self.6
            .message_timestamps
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }

    pub(crate) fn record_message_meta(
        &self,
        session: &str,
        message_id: &str,
        meta: MessageAgentMeta,
        overwrite: bool,
    ) {
        if let Ok(mut table) = self.6.message_meta.lock() {
            table.record(session, message_id, meta, overwrite);
        }
    }

    pub(crate) fn message_meta(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.6
            .message_meta
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }

    pub fn new() -> Result<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let jar = Arc::new(reqwest::cookie::Jar::default());
            let client = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .cookie_provider(jar.clone())
                .build()?;
            let prompt = Self::build_prompt_transport(
                jar.clone(),
                PROMPT_CONNECT_TIMEOUT,
                PROMPT_IDLE_TIMEOUT,
                None,
            )?;
            Ok(Self::from_parts(client, prompt, jar))
        }
        #[cfg(target_arch = "wasm32")]
        Ok(Self::from_parts(Client::new()))
    }
    /// Build an HTTP client scoped to a server root endpoint. Non-loopback endpoints bind their
    /// cookie jar to that origin and send a matching `Origin` header so direct-listener mutations
    /// pass the server's origin policy; loopback keeps origin-less native semantics.
    pub fn for_endpoint(address: &str) -> Result<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let base = endpoint(address)?;
            let url = reqwest::Url::parse(&base)?;
            if url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
                return Self::new();
            }
            let origin = url.origin().ascii_serialization();
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                reqwest::header::ORIGIN,
                reqwest::header::HeaderValue::from_str(&origin)?,
            );
            headers.insert(
                reqwest::header::USER_AGENT,
                reqwest::header::HeaderValue::from_static(crate::pairing::native_user_agent()),
            );
            let jar = Arc::new(OriginCookieJar::new(&url));
            let client = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .cookie_provider(jar.clone())
                .default_headers(headers.clone())
                .build()?;
            let prompt = Self::build_prompt_transport(
                jar.clone(),
                PROMPT_CONNECT_TIMEOUT,
                PROMPT_IDLE_TIMEOUT,
                Some(headers),
            )?;
            Ok(Self::from_parts(client, prompt, jar))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = address;
            Self::new()
        }
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn with_prompt_timeouts(
        connect_timeout: Duration,
        idle_timeout: Duration,
    ) -> Result<Self> {
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .cookie_provider(jar.clone())
            .build()?;
        let prompt =
            Self::build_prompt_transport(jar.clone(), connect_timeout, idle_timeout, None)?;
        Ok(Self::from_parts(client, prompt, jar))
    }
    /// Pre-seed a loopback session cookie issued over the owned child host's stdio channel.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_session_cookie(address: &str, name: &str, value: &str) -> Result<Self> {
        let valid_token = |token: &str| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        if !valid_token(name) || !valid_token(value) {
            return Err("invalid session cookie".into());
        }
        let base = loopback_endpoint(address)?;
        let url = reqwest::Url::parse(&base)?;
        let jar = Arc::new(OriginCookieJar::new(&url));
        jar.inner
            .add_cookie_str(&format!("{name}={value}; Path=/"), &url);
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .cookie_provider(jar.clone())
            .build()?;
        let prompt = Self::build_prompt_transport(
            jar.clone(),
            PROMPT_CONNECT_TIMEOUT,
            PROMPT_IDLE_TIMEOUT,
            None,
        )?;
        Ok(Self::from_parts(client, prompt, jar))
    }

    /// Extract a loopback session cookie value for local desktop second-window handoff.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn session_cookie(&self, address: &str, name: &str) -> Option<String> {
        let valid_token = |token: &str| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        if !valid_token(name) {
            return None;
        }
        let base = endpoint(address).ok()?;
        let url = reqwest::Url::parse(&base).ok()?;
        if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") || url.port().is_none() {
            return None;
        }
        let header = self.6.cookies.cookies(&url)?;
        let text = header.to_str().ok()?;
        for pair in text.split(';') {
            let Some((k, v)) = pair.trim().split_once('=') else {
                continue;
            };
            if k.trim() == name {
                let value = v.trim();
                return valid_token(value).then(|| value.to_owned());
            }
        }
        None
    }

    /// Return the session cookies stored for `url`'s origin so native child views (e.g. SideCars)
    /// can authenticate against the exact owning CodeNomad server without leaking to other origins.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cookies_for(&self, url: &str) -> Vec<(String, String)> {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return Vec::new();
        };
        let Some(header) = self.6.cookies.cookies(&parsed) else {
            return Vec::new();
        };
        let Ok(raw) = header.to_str() else {
            return Vec::new();
        };
        raw.split(';')
            .filter_map(|pair| {
                let (name, value) = pair.trim().split_once('=')?;
                let name = name.trim();
                let value = value.trim();
                (!name.is_empty()).then(|| (name.to_owned(), value.to_owned()))
            })
            .collect()
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn build_paired_client(
        transport_url: &reqwest::Url,
        origin_header: &str,
        token: &str,
        secure_cookie: bool,
    ) -> Result<Self> {
        if !crate::pairing::is_valid_device_credential(token) {
            return Err("invalid device credential".into());
        }
        let jar = Arc::new(OriginCookieJar::new(transport_url));
        let cookie = if secure_cookie {
            format!(
                "{}={token}; Path=/; Secure",
                crate::pairing::DEVICE_COOKIE_NAME
            )
        } else {
            format!("{}={token}; Path=/", crate::pairing::DEVICE_COOKIE_NAME)
        };
        jar.inner.add_cookie_str(&cookie, transport_url);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ORIGIN,
            reqwest::header::HeaderValue::from_str(origin_header)?,
        );
        headers.insert(
            reqwest::header::USER_AGENT,
            reqwest::header::HeaderValue::from_static(crate::pairing::native_user_agent()),
        );
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .cookie_provider(jar.clone())
            .default_headers(headers.clone())
            .build()?;
        let prompt = Self::build_prompt_transport(
            jar.clone(),
            PROMPT_CONNECT_TIMEOUT,
            PROMPT_IDLE_TIMEOUT,
            Some(headers),
        )?;
        let http = Self::from_parts(client, prompt, jar);
        http.6.paired_device.store(true, Ordering::Relaxed);
        Ok(http)
    }
    /// Pre-seed a paired Remote Control device cookie scoped strictly to one HTTPS origin.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_device_cookie(address: &str, token: &str) -> Result<Self> {
        let base = https_endpoint(address)?;
        let url = reqwest::Url::parse(&base)?;
        let origin = url.origin().ascii_serialization();
        Self::build_paired_client(&url, &origin, token, true)
    }
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub fn with_device_cookie_for_loopback_test(
        loopback_base: &str,
        origin: &str,
        token: &str,
    ) -> Result<Self> {
        let base = loopback_endpoint(loopback_base)?;
        let transport_url = reqwest::Url::parse(&base)?;
        let origin_base = https_endpoint(origin)?;
        let origin_url = reqwest::Url::parse(&origin_base)?;
        let origin_header = origin_url.origin().ascii_serialization();
        Self::build_paired_client(&transport_url, &origin_header, token, false)
    }
    pub fn is_paired_device(&self) -> bool {
        self.6.paired_device.load(Ordering::Relaxed)
    }
    pub fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.1, &other.1)
    }

    /// Record authoritative native `time.archived` flags observed while decoding session pages.
    /// Only archived sessions (`archived == true`) occupy capacity; unarchived sessions clear any
    /// stale entry so thousands of active subsessions never evict or block archived root flags.
    pub(crate) fn record_archived_flags(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        entries: impl IntoIterator<Item = (String, bool)>,
    ) {
        if !Arc::ptr_eq(&self.6.archived_sessions, &read.cache) {
            return;
        }
        let mut archive = self.6.archived_sessions.lock().unwrap();
        for (session_id, archived) in entries {
            archive.update(read.version, project_id, session_id, archived);
        }
    }

    pub fn begin_session_archive_read(&self) -> SessionArchiveRead {
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        archive.readers.insert(version);
        SessionArchiveRead {
            cache: self.6.archived_sessions.clone(),
            version,
        }
    }

    pub fn is_session_archived(&self, project_id: &str, session_id: &str) -> bool {
        self.6
            .archived_sessions
            .lock()
            .unwrap()
            .flags
            .contains(&(project_id.to_owned(), session_id.to_owned()))
    }

    pub fn set_session_archived_flag(&self, project_id: &str, session_id: &str, archived: bool) {
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        archive.update(version, project_id, session_id.to_owned(), archived);
    }

    pub fn remove_session_archived_flag(&self, project_id: &str, session_id: &str) {
        self.set_session_archived_flag(project_id, session_id, false);
    }

    /// Record authoritative native `outcome == "interrupted"` idle boundaries observed while
    /// decoding session pages (`BA30`). Only interrupted sessions occupy capacity; non-interrupted
    /// sessions remove stale entries so settled/succeeded runs never keep a stale badge.
    pub(crate) fn record_interrupted_outcomes(
        &self,
        project_id: &str,
        entries: impl IntoIterator<Item = (String, Option<u64>)>,
    ) {
        const MAX_INTERRUPTED: usize = 65_536;
        let mut map = self.6.interrupted_sessions.lock().unwrap();
        for (session_id, boundary) in entries {
            let key = (project_id.to_owned(), session_id);
            if let Some(idle_boundary) = boundary {
                if map.len() < MAX_INTERRUPTED || map.contains_key(&key) {
                    map.insert(key, idle_boundary);
                }
            } else {
                map.remove(&key);
            }
        }
    }

    pub fn session_interrupted_boundary(&self, project_id: &str, session_id: &str) -> Option<u64> {
        self.6
            .interrupted_sessions
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .copied()
    }

    pub fn set_session_interrupted_boundary(
        &self,
        project_id: &str,
        session_id: &str,
        boundary: Option<u64>,
    ) {
        const MAX_INTERRUPTED: usize = 65_536;
        let mut map = self.6.interrupted_sessions.lock().unwrap();
        let key = (project_id.to_owned(), session_id.to_owned());
        if let Some(idle_boundary) = boundary {
            if map.len() < MAX_INTERRUPTED || map.contains_key(&key) {
                map.insert(key, idle_boundary);
            }
        } else {
            map.remove(&key);
        }
    }

    /// Record child sessions (`parentID != null`) observed while decoding session pages.
    pub fn record_session_children(
        &self,
        project_id: &str,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        let mut all = self.6.session_children.lock().unwrap();
        let mut total: usize = all
            .values()
            .flat_map(|by_parent| by_parent.values())
            .map(Vec::len)
            .sum();
        let by_parent = all.entry(project_id.to_owned()).or_default();
        let mut touched = std::collections::HashSet::new();
        for child in children {
            let parent_id = child.parent_id.clone();
            let siblings = by_parent.entry(parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                existing.title = child.title;
                existing.updated = existing.updated.max(child.updated);
                touched.insert(parent_id);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                siblings.push(child);
                total += 1;
                touched.insert(parent_id);
            }
        }
        for parent_id in touched {
            if let Some(siblings) = by_parent.get_mut(&parent_id) {
                siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
            }
        }
        by_parent.retain(|_, siblings| !siblings.is_empty());
    }

    /// Replace all child sessions recorded for `project_id` with an authoritative workspace projection.
    pub fn replace_session_children(
        &self,
        project_id: &str,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        let mut all = self.6.session_children.lock().unwrap();
        let other_total: usize = all
            .iter()
            .filter(|(pid, _)| pid.as_str() != project_id)
            .flat_map(|(_, by_parent)| by_parent.values())
            .map(Vec::len)
            .sum();
        let mut total = other_total;
        let mut next: std::collections::HashMap<String, Vec<ChildSession>> =
            std::collections::HashMap::new();
        for child in children {
            let siblings = next.entry(child.parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                existing.title = child.title;
                existing.updated = existing.updated.max(child.updated);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                siblings.push(child);
                total += 1;
            }
        }
        for siblings in next.values_mut() {
            siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        }
        next.retain(|_, siblings| !siblings.is_empty());
        if next.is_empty() {
            all.remove(project_id);
        } else {
            all.insert(project_id.to_owned(), next);
        }
    }

    pub fn session_parent_id(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| {
                by_parent.iter().find_map(|(parent_id, siblings)| {
                    siblings
                        .iter()
                        .any(|row| row.id == session_id)
                        .then(|| parent_id.clone())
                })
            })
    }

    pub fn session_children(&self, project_id: &str, parent_id: &str) -> Vec<ChildSession> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| by_parent.get(parent_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn has_session_children(&self, project_id: &str, parent_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| by_parent.get(parent_id))
            .is_some_and(|rows| !rows.is_empty())
    }

    pub fn session_child_title(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| {
                by_parent.values().find_map(|siblings| {
                    siblings
                        .iter()
                        .find(|row| row.id == session_id)
                        .map(|row| row.title.clone())
                })
            })
    }

    pub fn has_session_node(&self, project_id: &str, session_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .is_some_and(|by_parent| {
                by_parent.contains_key(session_id)
                    || by_parent
                        .values()
                        .any(|siblings| siblings.iter().any(|row| row.id == session_id))
            })
    }

    pub fn rename_session_node(&self, project_id: &str, session_id: &str, title: &str) {
        if let Some(by_parent) = self.6.session_children.lock().unwrap().get_mut(project_id) {
            for siblings in by_parent.values_mut() {
                for row in siblings.iter_mut() {
                    if row.id == session_id {
                        row.title = title.to_owned();
                    }
                }
            }
        }
    }

    pub fn remove_session_node(&self, project_id: &str, session_id: &str) {
        let mut removed = std::collections::HashSet::from([session_id.to_owned()]);
        if let Some(by_parent) = self.6.session_children.lock().unwrap().get_mut(project_id) {
            let mut queue = std::collections::VecDeque::from([session_id.to_owned()]);
            let mut visited = std::collections::HashSet::new();
            while let Some(id) = queue.pop_front() {
                if !visited.insert(id.clone()) {
                    continue;
                }
                if let Some(children) = by_parent.remove(&id) {
                    for child in children {
                        queue.push_back(child.id);
                    }
                }
            }
            for siblings in by_parent.values_mut() {
                siblings.retain(|row| !visited.contains(&row.id));
            }
            by_parent.retain(|_, siblings| !siblings.is_empty());
            removed.extend(visited);
        }
        let mut meta = self.6.session_meta.lock().unwrap();
        let mut interrupted = self.6.interrupted_sessions.lock().unwrap();
        for id in removed {
            let key = (project_id.to_owned(), id);
            meta.remove(&key);
            interrupted.remove(&key);
        }
    }

    /// Record session directory and updated timestamp observed while decoding session pages.
    pub fn record_session_meta(
        &self,
        project_id: &str,
        entries: impl IntoIterator<Item = (String, String, u64)>,
    ) {
        const MAX_SESSION_META: usize = 65_536;
        let mut map = self.6.session_meta.lock().unwrap();
        for (session_id, directory, updated) in entries {
            let key = (project_id.to_owned(), session_id);
            if let Some(existing) = map.get_mut(&key) {
                if !directory.is_empty() {
                    existing.directory = directory;
                }
                if updated > 0 {
                    existing.updated = existing.updated.max(updated);
                }
            } else if map.len() < MAX_SESSION_META {
                map.insert(key, SessionMeta { directory, updated });
            }
        }
    }

    pub fn session_directory(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .filter(|m| !m.directory.is_empty())
            .map(|m| m.directory.clone())
    }

    pub fn session_updated(&self, project_id: &str, session_id: &str) -> u64 {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .map_or(0, |m| m.updated)
    }

    /// Snapshot effective family activity (`latestUpdated` over unarchived descendants, matching
    /// Solid `projectUnarchivedSessionThreads`) for every known session in `project_id` with one
    /// lock per map instead of per-row locking.
    pub fn session_activity_map(&self, project_id: &str) -> std::collections::HashMap<String, u64> {
        let mut activity: std::collections::HashMap<String, u64> = {
            let meta = self.6.session_meta.lock().unwrap();
            meta.iter()
                .filter_map(|((pid, sid), m)| {
                    (pid == project_id && m.updated > 0).then(|| (sid.clone(), m.updated))
                })
                .collect()
        };
        let archived: std::collections::HashSet<String> = {
            let set = self.6.archived_sessions.lock().unwrap();
            set.flags
                .iter()
                .filter_map(|(pid, sid)| (pid == project_id).then(|| sid.clone()))
                .collect()
        };
        let parent_of: std::collections::HashMap<String, (String, u64)> = {
            let all = self.6.session_children.lock().unwrap();
            let Some(by_parent) = all.get(project_id) else {
                return activity;
            };
            by_parent
                .iter()
                .flat_map(|(parent_id, siblings)| {
                    siblings
                        .iter()
                        .map(move |child| (child.id.clone(), (parent_id.clone(), child.updated)))
                })
                .collect()
        };
        for (child_id, (_, child_updated)) in &parent_of {
            if archived.contains(child_id) {
                continue;
            }
            let effective = activity
                .get(child_id)
                .copied()
                .unwrap_or(0)
                .max(*child_updated);
            if effective == 0 {
                continue;
            }
            let mut cursor = child_id.as_str();
            let mut hops = 0usize;
            while let Some((parent_id, _)) = parent_of.get(cursor) {
                if hops >= 64 || parent_id == cursor {
                    break;
                }
                hops += 1;
                if archived.contains(parent_id) {
                    break;
                }
                let entry = activity.entry(parent_id.clone()).or_insert(0);
                if effective > *entry {
                    *entry = effective;
                }
                cursor = parent_id.as_str();
            }
        }
        activity
    }

    pub fn record_workspace_name(&self, workspace_id: &str, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut names = self.6.workspace_names.lock().unwrap();
        if names.len() >= 256 && !names.contains_key(workspace_id) {
            return;
        }
        names.insert(workspace_id.to_owned(), trimmed.to_owned());
    }

    pub fn workspace_name(&self, workspace_id: &str) -> Option<String> {
        self.6
            .workspace_names
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
    }
    pub(crate) fn pending_scan_cursor(&self, workspace_id: &str) -> usize {
        self.pending_scan_state(workspace_id).cursor
    }
    pub(crate) fn set_pending_scan_cursor(&self, workspace_id: &str, cursor: usize) {
        let mut state = self.pending_scan_state(workspace_id);
        state.cursor = cursor;
        if cursor == 0 {
            state.pending_splits.clear();
            state.max_batch_size = None;
        }
        self.set_pending_scan_state(workspace_id, state);
    }
    pub(crate) fn clear_pending_splits(&self, workspace_id: &str) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if let Some(state) = states.get_mut(workspace_id) {
            state.pending_splits.clear();
            state.max_batch_size = None;
            if state.cursor == 0 {
                states.remove(workspace_id);
            }
        }
    }
    pub(crate) fn pending_scan_state(&self, workspace_id: &str) -> PendingScanState {
        self.6
            .pending_scan_states
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }
    pub(crate) fn set_pending_scan_state(&self, workspace_id: &str, mut state: PendingScanState) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if state.cursor == 0 && state.pending_splits.is_empty() && state.max_batch_size.is_none() {
            states.remove(workspace_id);
            return;
        }
        const MAX_PENDING_SPLIT_DIRS: usize = 4096;
        let mut kept_dirs = 0usize;
        state.pending_splits.retain(|batch| {
            if batch.is_empty() || kept_dirs >= MAX_PENDING_SPLIT_DIRS {
                return false;
            }
            kept_dirs += batch.len();
            true
        });
        if states.len() >= 256 && !states.contains_key(workspace_id) {
            states.clear();
        }
        states.insert(workspace_id.to_owned(), state);
    }
    pub(crate) fn sse_hub(&self) -> &Arc<crate::stream::Hub> {
        &self.7
    }
    pub fn location_revision(&self, workspace: &str, session: Option<&str>) -> u64 {
        self.7.location_revision(workspace, session)
    }
    pub fn workspace_upstream_healthy(&self, workspace: &str) -> bool {
        self.7.workspace_upstream_healthy(workspace)
    }
    pub fn location_state(&self, workspace: &str, session: Option<&str>) -> (u64, bool) {
        self.7.location_state(workspace, session)
    }
    pub(crate) fn preferences_notices(&self) -> Arc<[AtomicU64; 3]> {
        self.4.clone()
    }
    pub fn preferences_revision(&self, owner: crate::settings::Owner) -> u64 {
        self.4[owner.index()].load(Ordering::SeqCst)
    }
    #[cfg(test)]
    pub(crate) fn open_streams_counter(&self) -> Arc<AtomicUsize> {
        self.6.open_streams.clone()
    }
    fn evict_inactive(drops: &mut Vec<(String, u64, usize, bool, bool)>) {
        while drops.len() >= MAX_TRACKED_DROPS {
            if let Some(index) = drops
                .iter()
                .position(|(_, count, active, _, _)| *active == 0 && *count == 0)
                .or_else(|| drops.iter().position(|(_, _, active, _, _)| *active == 0))
            {
                drops.remove(index);
            } else {
                break;
            }
        }
    }
    pub(crate) fn track_stream(&self, client_id: &str) -> StreamDropGuard {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, _, active, _, _)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            *active += 1;
        } else {
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 0, 1, false, false));
        }
        StreamDropGuard {
            drops: self.5.clone(),
            client_id: client_id.to_owned(),
            open_streams: self.6.open_streams.clone(),
            drop_generation: self.6.drop_generation.clone(),
            state: Mutex::new(GuardState {
                opened: false,
                closed: false,
                recorded: false,
                counted: false,
            }),
        }
    }
    pub fn watch_drops(&self, client_ids: &[String]) -> ClientDropWatch {
        let mut pinned = Vec::new();
        let mut drops = self.5.lock().unwrap();
        for client_id in client_ids {
            if pinned.iter().any(|existing| existing == client_id) {
                continue;
            }
            if let Some((_, _, active, _, _)) =
                drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
            {
                *active += 1;
            } else {
                Self::evict_inactive(&mut drops);
                drops.push((client_id.clone(), 0, 1, false, false));
            }
            pinned.push(client_id.clone());
        }
        ClientDropWatch {
            drops: self.5.clone(),
            client_ids: pinned,
        }
    }
    pub(crate) fn mark_stream_opened(&self, client_id: &str) {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, _, _, in_outage, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            *in_outage = false;
            *reconnect_noted = false;
        }
    }
    pub(crate) fn record_transport_drop(&self, client_id: &str, was_open: bool) {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, count, _, in_outage, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            if was_open || !*in_outage {
                self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
                *count += 1;
                *in_outage = true;
                *reconnect_noted = false;
            }
        } else {
            self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 1, 0, true, false));
        }
    }
    pub(crate) fn note_reconnect_attempt(&self, client_id: &str) {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, _, _, _, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            if !*reconnect_noted {
                *reconnect_noted = true;
                self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
            }
        } else {
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 0, 0, false, true));
            self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }
    pub(crate) fn observed_capability_stamp(&self) -> (u64, u64) {
        let state = self.6.observed.lock().unwrap();
        (state.0, state.1)
    }
    pub fn stream_drop_epoch(&self) -> u64 {
        self.6.stream_drop_epoch.load(Ordering::SeqCst)
    }
    pub fn has_unattested_stream_drop(&self) -> bool {
        self.6.attested_drop_epoch.load(Ordering::SeqCst)
            < self.6.stream_drop_epoch.load(Ordering::SeqCst)
    }
    pub(crate) fn mark_drop_epoch_attested(&self, drop_epoch: u64) {
        self.6
            .attested_drop_epoch
            .fetch_max(drop_epoch, Ordering::SeqCst);
    }
    pub fn transport_drops(&self, client_id: &str) -> u64 {
        self.5
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _, _, _, _)| id == client_id)
            .map_or(0, |(_, count, _, _, _)| *count)
    }
    pub fn is_in_outage(&self, client_id: &str) -> bool {
        self.5
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _, _, _, _)| id == client_id)
            .is_some_and(|(_, _, _, in_outage, _)| *in_outage)
    }
    pub fn transport_drops_sum(&self, client_ids: &[String]) -> u64 {
        let drops = self.5.lock().unwrap();
        client_ids
            .iter()
            .map(|client_id| {
                drops
                    .iter()
                    .find(|(id, _, _, _, _)| id == client_id)
                    .map_or(0, |(_, count, _, _, _)| *count)
            })
            .sum()
    }
    pub(crate) fn children(&self) -> &crate::stream::Children {
        &self.2
    }
    pub fn server_identity(&self) -> Option<&str> {
        self.1.get().map(|identity| identity.server.as_str())
    }
    pub fn supports(&self, capability: &str) -> bool {
        self.1
            .get()
            .is_some_and(|identity| identity.capabilities.iter().any(|item| item == capability))
    }
    pub fn require_attestation(&self) {
        self.6.required.store(true, Ordering::SeqCst);
    }
    pub(crate) fn revoke_server_attestation_at(&self, generation: u64, seq: u64) -> bool {
        let state = self.6.observed.lock().unwrap();
        seq >= state.1
            && self
                .6
                .drop_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
    }
    #[cfg(test)]
    pub(crate) fn attest(&self, id: &str, capabilities: Vec<String>) -> bool {
        let matched = self
            .1
            .get_or_init(|| Identity {
                server: id.to_owned(),
                capabilities,
            })
            .server
            == id;
        if !matched {
            self.6.identity_mismatch.store(true, Ordering::SeqCst);
            self.6.drop_generation.fetch_add(1, Ordering::SeqCst);
        }
        matched
    }
    pub(crate) fn record_server_identity_mismatch(&self, generation: u64, seq: u64) -> bool {
        let state = self.6.observed.lock().unwrap();
        if seq >= state.1
            && self
                .6
                .drop_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
        {
            self.6.identity_mismatch.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }
    pub(crate) fn verify_server_identity_at(
        &self,
        id: &str,
        capabilities: Vec<String>,
        generation: u64,
        seq: u64,
    ) -> bool {
        let matched = self
            .1
            .get_or_init(|| Identity {
                server: id.to_owned(),
                capabilities,
            })
            .server
            == id;
        if !matched {
            self.record_server_identity_mismatch(generation, seq);
        }
        matched
    }
    pub fn server_identity_mismatch(&self) -> bool {
        self.6.identity_mismatch.load(Ordering::SeqCst)
    }
    pub fn supports_service_usage(&self) -> bool {
        self.3.load(Ordering::Relaxed)
    }
    pub fn drop_generation(&self) -> u64 {
        self.6.drop_generation.load(Ordering::SeqCst)
    }
    pub(crate) fn begin_meta_probe(&self) -> (u64, u64, u64) {
        let generation = self.6.drop_generation.load(Ordering::SeqCst);
        let seq = self.6.probe_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let drop_epoch = self.6.stream_drop_epoch.load(Ordering::SeqCst);
        (generation, seq, drop_epoch)
    }
    pub fn supports_atomic_settings_patches(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        state.2 && state.0 == current
    }
    pub fn needs_capability_recheck(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        let required = self.6.required.load(Ordering::SeqCst);
        (required && self.server_identity().is_none())
            || ((required || state.3 || self.server_identity().is_some()) && state.0 < current)
    }
    pub fn attestation_revoked(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        let required = self.6.required.load(Ordering::SeqCst);
        (required || state.3 || self.server_identity().is_some()) && state.0 < current
    }
    pub fn tracks_server_attestation(&self) -> bool {
        self.6.required.load(Ordering::SeqCst)
            || self.server_identity().is_some()
            || self.6.observed.lock().unwrap().3
    }
    pub(crate) fn observe_capabilities_at(
        &self,
        generation: u64,
        seq: u64,
        service_usage: bool,
        atomic_settings: bool,
    ) -> bool {
        let mut state = self.6.observed.lock().unwrap();
        if generation == self.6.drop_generation.load(Ordering::SeqCst) && seq >= state.1 {
            self.3.store(service_usage, Ordering::Relaxed);
            *state = (generation, seq, atomic_settings, true);
            true
        } else {
            false
        }
    }
    pub fn observe_atomic_settings_patches(&self, advertised: bool) {
        let mut state = self.6.observed.lock().unwrap();
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let seq = self.6.probe_seq.fetch_add(1, Ordering::SeqCst) + 1;
        *state = (current, seq, advertised, true);
    }
    pub(crate) fn for_relay(&self, base: String, proof: reqwest::header::HeaderValue) -> Self {
        let mut relay = Self::from_parts(
            self.0.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.prompt.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.6.cookies.clone(),
        );
        relay.8 = Some(Arc::new(RelayAuthority { base, proof }));
        relay
    }

    pub fn relayed(&self) -> bool {
        self.8.is_some()
    }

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
    ) -> RequestBuilder {
        let Some(relay) = &self.8 else {
            return client.request(method, url);
        };
        let Ok(url) = url.into_url() else {
            return client.request(method, "about:blank");
        };
        if url.as_str().starts_with(&relay.base) {
            client
                .request(method, url)
                .header("x-codenomad-backend-authority", relay.proof.clone())
        } else {
            client.request(method, url)
        }
    }

    fn request(&self, method: reqwest::Method, url: impl reqwest::IntoUrl) -> RequestBuilder {
        let request = self
            .scoped_request(&self.0, method, url)
            .timeout(REQUEST_TIMEOUT);
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_credentials_same_origin();
        request
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::GET, url)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn stream_get(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.scoped_request(&self.0, reqwest::Method::GET, url)
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.request(reqwest::Method::POST, url)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn post_prompt(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.scoped_request(&self.6.prompt.client, reqwest::Method::POST, url)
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

#[cfg(target_arch = "wasm32")]
pub async fn pairing_required() -> Result<Option<bool>> {
    let base = endpoint("/")?;
    let response = Http::new()?
        .get(format!("{base}api/auth/status"))
        .fetch_cache_no_store()
        .timeout(Duration::from_secs(15))
        .send()
        .await?
        .error_for_status()?;
    let status = crate::backend::read_json_limited(response, 4096).await?;
    Ok(match status["authenticated"].as_bool() {
        Some(true) => Some(false),
        Some(false) if status["pairingRequired"].as_bool() == Some(true) => Some(true),
        _ => None,
    })
}

pub fn is_unauthorized(error: &crate::history::Error) -> bool {
    error.downcast_ref::<crate::files::FileError>() == Some(&crate::files::FileError::Unauthorized)
        || error
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            == Some(reqwest::StatusCode::UNAUTHORIZED)
}

pub fn authentication_expired(error: &crate::history::Error) -> bool {
    cfg!(not(target_arch = "wasm32"))
        && (error.is::<crate::stream::hub::AuthenticationExpired>()
            || error.downcast_ref::<crate::files::FileError>()
                == Some(&crate::files::FileError::Unauthorized)
            || error
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(reqwest::StatusCode::UNAUTHORIZED))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_native_root_url(address: &str) -> Result<reqwest::Url> {
    let trimmed = address.trim();
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return Err("server root endpoint required".into());
    }
    if crate::pairing::carries_credentials(trimmed) {
        return Err("server root endpoint required".into());
    }
    let url = reqwest::Url::parse(trimmed)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(str::is_empty)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("server root endpoint required".into());
    }
    Ok(url)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn loopback_endpoint(address: &str) -> Result<String> {
    let url = parse_native_root_url(address)?;
    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
        return Err("explicit loopback endpoint required".into());
    }
    Ok(url.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn https_endpoint(address: &str) -> Result<String> {
    let url = parse_native_root_url(address)?;
    if url.scheme() != "https" {
        return Err("HTTPS endpoint required".into());
    }
    Ok(url.to_string())
}

pub fn endpoint(address: &str) -> Result<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .ok_or("browser window required")?
            .location()
            .origin()
            .map_err(|_| "browser origin unavailable")?;
        let url = reqwest::Url::parse(&origin)?.join(address.trim())?;
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("server root endpoint required".into());
        }
        if url.origin().ascii_serialization() != origin
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        {
            return Err("same-origin HTTPS endpoint required".into());
        }
        Ok(url.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(parse_native_root_url(address)?.to_string())
    }
}

pub fn client_id() -> Result<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Ok(format!(
            "rune-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut bytes = [0u8; 16];
        web_sys::window()
            .ok_or("browser window required")?
            .crypto()
            .map_err(|_| "browser crypto unavailable")?
            .get_random_values_with_u8_array(&mut bytes)
            .map_err(|_| "browser entropy unavailable")?;
        Ok(format!(
            "rune-{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ))
    }
}

/// Cryptographic lowercase RFC 4122 v4 UUID for native control correlation and recovered drafts.
pub fn random_uuid_v4() -> Result<String> {
    let mut bytes = [0u8; 16];
    #[cfg(not(target_arch = "wasm32"))]
    {
        getrandom::fill(&mut bytes).map_err(|_| "random source unavailable")?;
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .ok_or("browser window required")?
            .crypto()
            .map_err(|_| "browser crypto unavailable")?
            .get_random_values_with_u8_array(&mut bytes)
            .map_err(|_| "browser entropy unavailable")?;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}
/// Parse a `file:` URL with the WHATWG URL parser, returning any non-localhost host and raw path.
pub fn file_url_parts(raw: &str) -> Option<(Option<String>, String)> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty() && !host.eq_ignore_ascii_case("localhost"))
        .map(str::to_owned);
    Some((host, url.path().to_owned()))
}

/// Parse an external link without accepting credentials or active schemes.
pub fn external_http_url(raw: &str) -> Option<(String, String)> {
    let url = credential_free_http_url(raw)?;
    let mut host = url.host_str()?.to_owned();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    Some((url.into(), host))
}

fn credential_free_http_url(raw: &str) -> Option<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if rest.split(['/', '?', '#']).next()?.contains('@') {
        return None;
    }
    let url = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

/// Match Solid's explicit HTTP(S) conversation links, using the parsed host.
pub fn is_loopback_http_url(raw: &str) -> bool {
    credential_free_http_url(raw).is_some_and(|url| {
        url.host_str().is_some_and(|host| {
            matches!(host, "localhost" | "0.0.0.0" | "[::1]")
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    })
}

#[cfg(test)]
#[test]
fn loopback_requires_an_explicit_http_scheme_and_literal_host() {
    for host in ["localhost", "127.0.0.1", "[::1]", "127.1", "0.0.0.0"] {
        assert!(is_loopback_http_url(&format!(
            "http://{host}:9200/a%2Fb?mode=1#target"
        )));
    }
    assert!(is_loopback_http_url(" http://127.0.0.1:8123/view "));
    for raw in [
        "https://127.0.0.1.example.org/",
        "//localhost:8080/",
        "http:localhost:8123/",
        "mailto:local@example.org",
        "http://alice:demo@localhost:8123/",
        "http://alice@127.0.0.1:8123/",
        "https://:demo@[::1]:8123/",
        "http://@localhost:8123/",
        "http://:@localhost:8123/",
        "http://127.0.0.1:8123/ok\ncmd",
        "http://127.0.0.1:8123/ok\tcmd",
        "http://127.0.0.1:8123\\@evil.example/",
    ] {
        assert!(!is_loopback_http_url(raw), "{raw:?}");
    }
    for rejected in [
        "http:localhost:8123/",
        "http://alice:demo@localhost:8123/",
        "http://@localhost:8123/",
        "http://127.0.0.1:8123/ok\ncmd",
        "http://127.0.0.1:8123\\@evil.example/",
    ] {
        assert!(external_http_url(rejected).is_none(), "{rejected:?}");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn session_cookie_helper_validates_tokens_and_formats_uuid_v4() {
    let id = random_uuid_v4().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(&id[14..15], "4");
    assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    assert!(
        id.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
    );
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "", "abc").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "name;bad", "abc").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "codenomad_session", "a;b").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "codenomad_session", "a\nb").is_err());
    assert!(Http::with_session_cookie("http://example.com/", "codenomad_session", "abc").is_err());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let other_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other_listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            req
        });
        let other_server = std::thread::spawn(move || {
            let (mut stream, _) = other_listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: foreign=1; Path=/\r\nContent-Length: 2\r\n\r\nok",
            );
            req
        });
        let http = Http::with_session_cookie(
            &format!("http://127.0.0.1:{port}"),
            "codenomad_session_42",
            "renewed_cookie_value_1234567890123456789012",
        )
        .unwrap();
        assert_eq!(
            http.cookies_for(&format!("http://127.0.0.1:{port}/sidecars/docs/")),
            vec![(
                "codenomad_session_42".to_owned(),
                "renewed_cookie_value_1234567890123456789012".to_owned()
            )]
        );
        assert!(
            http.cookies_for(&format!("http://127.0.0.1:{other_port}/sidecars/docs/"))
                .is_empty()
        );
        assert_eq!(
            http.session_cookie(&format!("http://127.0.0.1:{port}/"), "codenomad_session_42")
                .as_deref(),
            Some("renewed_cookie_value_1234567890123456789012")
        );
        assert_eq!(
            http.session_cookie(
                &format!("http://127.0.0.1:{other_port}/"),
                "codenomad_session_42"
            ),
            None
        );
        assert_eq!(
            http.session_cookie("http://example.com:3000/", "codenomad_session_42"),
            None
        );
        let res = http
            .get(format!("http://127.0.0.1:{port}/api/meta"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let raw = server.join().unwrap();
        assert!(
            raw.to_ascii_lowercase().contains(
                "cookie: codenomad_session_42=renewed_cookie_value_1234567890123456789012"
            ),
            "missing session cookie in request: {raw}"
        );
        let other_res = http
            .get(format!("http://127.0.0.1:{other_port}/api/meta"))
            .send()
            .await
            .unwrap();
        assert_eq!(other_res.status(), 200);
        let other_raw = other_server.join().unwrap();
        assert!(
            !other_raw.to_ascii_lowercase().contains("cookie:"),
            "cookie leaked to another loopback port: {other_raw}"
        );
    });
}

#[cfg(test)]
#[test]
fn watched_streams_cannot_evict_and_stale_capability_generation_is_discarded() {
    let http = Http::new().unwrap();
    let (gen0, seq0, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen0, seq0, true, true));
    assert!(http.supports_atomic_settings_patches());
    // Out-of-order probe in the same drop generation cannot re-enable atomic patches after downgrade.
    let (gen_same, seq_old, _) = http.begin_meta_probe();
    let (gen_same2, seq_new, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen_same2, seq_new, true, false));
    assert!(!http.supports_atomic_settings_patches());
    assert!(!http.observe_capabilities_at(gen_same, seq_old, true, true));
    assert!(!http.supports_atomic_settings_patches());
    let (gen_re, seq_re, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen_re, seq_re, true, true));
    assert!(http.supports_atomic_settings_patches());
    let guard_a = http.track_stream("stream-a");
    let guard_b = http.track_stream("stream-b");
    let watch_a = http.watch_drops(&["stream-a".to_owned()]);
    let watch_healthy = http.watch_drops(&["stream-healthy".to_owned()]);
    // Closing one of two open streams keeps attestation valid; closing the last open stream
    // (even voluntarily during SSE handoff) bumps drop_generation and revokes attestation.
    assert!(guard_a.try_mark_open(&http, true));
    assert!(guard_b.try_mark_open(&http, true));
    guard_b.close_and_revoke(&http, true, false);
    assert!(http.supports_atomic_settings_patches());
    assert!(!http.needs_capability_recheck());
    // Start a probe with an admissible sequence (>= seq_re) right before the last stream drops.
    let (gen_before_drop, seq_before_drop, _) = http.begin_meta_probe();
    guard_a.close_and_revoke(&http, true, false);
    let gen_after_drop = http.drop_generation();
    assert_ne!(gen_after_drop, gen_before_drop);
    assert!(!http.supports_atomic_settings_patches());
    assert!(http.needs_capability_recheck());
    // A probe started before the generation bump must be rejected by both CAS gates solely on
    // generation mismatch without mutating drop_generation or setting server_identity_mismatch.
    assert!(!http.revoke_server_attestation_at(gen_before_drop, seq_before_drop));
    assert!(!http.record_server_identity_mismatch(gen_before_drop, seq_before_drop));
    assert_eq!(http.drop_generation(), gen_after_drop);
    assert!(!http.server_identity_mismatch());
    http.record_transport_drop("stream-a", false);
    assert_eq!(http.transport_drops("stream-a"), 1);
    // Repeated failed SSE reconnect attempts (was_open=false while already in outage) must not
    // keep incrementing transport_drops and starving slow HTTP revalidation reads during flush().
    http.record_transport_drop("stream-a", false);
    http.record_transport_drop("stream-a", false);
    assert_eq!(http.transport_drops("stream-a"), 1);
    http.mark_stream_opened("stream-a");
    http.record_transport_drop("stream-a", true);
    assert_eq!(http.transport_drops("stream-a"), 2);
    // A delayed /api/meta response started at gen0 cannot re-enable atomic mode or set identity mismatch after the drop.
    assert!(!http.observe_capabilities_at(gen0, seq0, true, true));
    assert!(!http.record_server_identity_mismatch(gen0, seq0));
    assert!(!http.server_identity_mismatch());
    assert!(!http.supports_atomic_settings_patches());
    assert!(http.needs_capability_recheck());
    // A stale mismatch from an older probe sequence cannot revoke a newer confirmed attestation.
    let (gen_cur, seq_stale, _) = http.begin_meta_probe();
    let (gen_cur2, seq_fresh, drop_epoch_fresh) = http.begin_meta_probe();
    assert!(http.has_unattested_stream_drop());
    assert!(http.observe_capabilities_at(gen_cur2, seq_fresh, true, true));
    http.mark_drop_epoch_attested(drop_epoch_fresh);
    assert!(!http.has_unattested_stream_drop());
    assert!(!http.revoke_server_attestation_at(gen_cur, seq_stale));
    assert!(!http.record_server_identity_mismatch(gen_cur, seq_stale));
    assert!(!http.server_identity_mismatch());
    assert!(http.supports_atomic_settings_patches());
    assert!(!http.needs_capability_recheck());
    drop((guard_a, guard_b));
    // Filling past MAX_TRACKED_DROPS never evicts watched stream-a.
    let mut guards = Vec::new();
    for i in 0..MAX_TRACKED_DROPS {
        guards.push(http.track_stream(&format!("stream-other-{i}")));
    }
    assert_eq!(http.transport_drops_sum(&["stream-a".to_owned()]), 2);
    // Once stream-a is unwatched and evicted, healthy streams stay at 0 drops with no false positive.
    drop(watch_a);
    let _extra = http.track_stream("stream-extra");
    assert_eq!(http.transport_drops_sum(&["stream-healthy".to_owned()]), 0);
    drop((guards, watch_healthy));
}

#[cfg(test)]
#[test]
fn archived_flags_ignore_unarchived_volume_and_preserve_archived_rows() {
    let http = Http::new().unwrap();
    let read = http.begin_session_archive_read();
    let bulk_unarchived = (0..5_000).map(|i| (format!("active-{i}"), false));
    http.record_archived_flags("ws", &read, bulk_unarchived);
    http.record_archived_flags("ws", &read, [("archived-late".into(), true)]);
    assert!(http.is_session_archived("ws", "archived-late"));
    http.record_archived_flags("ws", &read, [("archived-late".into(), false)]);
    assert!(!http.is_session_archived("ws", "archived-late"));
}

#[cfg(test)]
#[test]
fn session_children_cap_update_rename_and_recursive_remove() {
    let http = Http::new().unwrap();
    let initial: Vec<ChildSession> = (0..MAX_CHILD_SESSIONS)
        .map(|i| ChildSession {
            id: format!("c-{i}"),
            title: format!("Child {i}"),
            parent_id: if i == 0 {
                "root".into()
            } else if i == 1 {
                "c-0".into()
            } else {
                "bulk".into()
            },
            updated: i as u64,
        })
        .collect();
    http.record_session_children("ws", initial);
    // At the MAX_CHILD_SESSIONS cap, brand-new children are skipped, but existing known children still update.
    http.record_session_children(
        "ws",
        [
            ChildSession {
                id: "overflow".into(),
                title: "Should Skip".into(),
                parent_id: "root".into(),
                updated: 9999,
            },
            ChildSession {
                id: "c-0".into(),
                title: "Updated Root Child".into(),
                parent_id: "root".into(),
                updated: 5000,
            },
        ],
    );
    let root_kids = http.session_children("ws", "root");
    assert_eq!(root_kids.len(), 1);
    assert_eq!(root_kids[0].id, "c-0");
    assert_eq!(root_kids[0].title, "Updated Root Child");
    assert_eq!(root_kids[0].updated, 5000);

    http.rename_session_node("ws", "c-0", "Renamed Child");
    assert_eq!(
        http.session_children("ws", "root")[0].title,
        "Renamed Child"
    );
    assert_eq!(http.session_children("ws", "c-0").len(), 1);

    // Removing c-0 recursively prunes its grandchild bucket `c-0 -> [c-1]`.
    http.remove_session_node("ws", "c-0");
    assert!(http.session_children("ws", "root").is_empty());
    assert!(http.session_children("ws", "c-0").is_empty());
}

#[cfg(test)]
#[test]
fn sh47_archived_flags_do_not_fill_capacity_with_unarchived_sessions() {
    let http = Http::new().unwrap();
    let read = http.begin_session_archive_read();
    // Simulate >11k unarchived subsessions followed by archived roots: unarchived rows must not
    // consume slots or prevent recording archived flags.
    let active_batch: Vec<(String, bool)> = (0..12_000)
        .map(|i| (format!("ses_sub_{i}"), false))
        .collect();
    http.record_archived_flags("ws", &read, active_batch);
    http.record_archived_flags(
        "ws",
        &read,
        [
            ("ses_arch_1".to_owned(), true),
            ("ses_arch_2".to_owned(), true),
        ],
    );
    assert!(http.is_session_archived("ws", "ses_arch_1"));
    assert!(http.is_session_archived("ws", "ses_arch_2"));
    assert!(!http.is_session_archived("ws", "ses_sub_0"));
    // Unarchiving clears the stored flag cleanly.
    http.record_archived_flags("ws", &read, [("ses_arch_1".to_owned(), false)]);
    assert!(!http.is_session_archived("ws", "ses_arch_1"));
    assert!(http.is_session_archived("ws", "ses_arch_2"));
}

#[cfg(test)]
#[test]
fn an_older_archive_read_cannot_revert_a_restore_or_a_new_catalogue_observation() {
    let http = Http::new().unwrap();
    let inventory = http.begin_session_archive_read();
    http.set_session_archived_flag("ws", "id", false);
    http.record_archived_flags(
        "ws",
        &inventory,
        [("id".into(), true), ("unseen".into(), true)],
    );
    assert!(!http.is_session_archived("ws", "id"));
    assert!(http.is_session_archived("ws", "unseen"));

    let search = http.begin_session_archive_read();
    let latest = http.begin_session_archive_read();
    http.record_archived_flags("ws", &latest, [("id".into(), true)]);
    drop(latest);
    http.record_archived_flags("ws", &search, [("id".into(), false)]);
    assert!(http.is_session_archived("ws", "id"));
}

#[cfg(test)]
#[test]
fn sh49_session_meta_records_directory_and_updated_and_clears_on_remove() {
    let http = Http::new().unwrap();
    http.record_session_meta(
        "ws",
        [
            ("root".to_owned(), "D:/repo".to_owned(), 1_000),
            ("child".to_owned(), "D:/repo-wt".to_owned(), 2_000),
        ],
    );
    http.record_session_children(
        "ws",
        [ChildSession {
            id: "child".into(),
            title: "Child".into(),
            parent_id: "root".into(),
            updated: 2_000,
        }],
    );
    assert_eq!(
        http.session_directory("ws", "root").as_deref(),
        Some("D:/repo")
    );
    assert_eq!(http.session_updated("ws", "root"), 1_000);
    assert_eq!(
        http.session_directory("ws", "child").as_deref(),
        Some("D:/repo-wt")
    );
    // Subsequent updates refresh directory and advance updated timestamp.
    http.record_session_meta(
        "ws",
        [("root".to_owned(), "D:/repo-moved".to_owned(), 1_500)],
    );
    assert_eq!(
        http.session_directory("ws", "root").as_deref(),
        Some("D:/repo-moved")
    );
    assert_eq!(http.session_updated("ws", "root"), 1_500);
    // Removing root prunes metadata for root and its child.
    http.remove_session_node("ws", "root");
    assert!(http.session_directory("ws", "root").is_none());
    assert_eq!(http.session_updated("ws", "root"), 0);
    assert!(http.session_directory("ws", "child").is_none());
}
