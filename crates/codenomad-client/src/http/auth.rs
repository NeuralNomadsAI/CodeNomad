#[cfg(not(target_arch = "wasm32"))]
use super::url::{endpoint, https_endpoint, loopback_endpoint, strict_loopback_origin};
use super::{
    CapabilityState, Http,
    session_cache::{MessageMetaTable, MessageTimestamps},
};
#[cfg(not(target_arch = "wasm32"))]
use super::{PROMPT_CONNECT_TIMEOUT, PROMPT_IDLE_TIMEOUT, PromptTransport};
use crate::history::Result;
use reqwest::Client;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_tls_pin(
    builder: reqwest::ClientBuilder,
    pin: Option<&crate::pairing::TlsPin>,
) -> reqwest::ClientBuilder {
    match pin {
        Some(pin) => builder
            .https_only(true)
            .use_preconfigured_tls(pin.client_config()),
        None => builder,
    }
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
        tls_pin: Option<&crate::pairing::TlsPin>,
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
        let client = with_tls_pin(builder, tls_pin).build()?;
        Ok(PromptTransport {
            client,
            idle_timeout,
        })
    }
    pub(super) fn from_parts(
        client: Client,
        #[cfg(not(target_arch = "wasm32"))] prompt: PromptTransport,
        #[cfg(not(target_arch = "wasm32"))] cookies: Arc<dyn reqwest::cookie::CookieStore>,
        #[cfg(not(target_arch = "wasm32"))] tls_pin: Option<crate::pairing::TlsPin>,
        #[cfg(not(target_arch = "wasm32"))] local_endpoint: bool,
        window_filter: Arc<Mutex<Option<String>>>,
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
                observed: Mutex::default(),
                required: AtomicBool::new(false),
                identity_mismatch: AtomicBool::new(false),
                open_streams: Arc::new(AtomicUsize::new(0)),
                probe_seq: AtomicU64::new(0),
                stream_drop_epoch: AtomicU64::new(0),
                attested_drop_epoch: AtomicU64::new(0),
                archived_sessions: Arc::default(),
                archived_sessions_version: AtomicU64::new(0),
                interrupted_sessions: Mutex::default(),
                interrupted_sessions_version: AtomicU64::new(0),
                session_children: Mutex::default(),
                session_children_version: AtomicU64::new(0),
                session_meta: Mutex::default(),
                session_meta_version: AtomicU64::new(0),
                workspace_names: Mutex::new(std::collections::HashMap::new()),
                pending_scan_states: Mutex::new(std::collections::HashMap::new()),
                message_timestamps: Mutex::new(MessageTimestamps::default()),
                message_meta: Mutex::new(MessageMetaTable::default()),
                session_errors: Mutex::default(),
                window_filter,
                history_unreadable: Mutex::default(),
                paired_device: AtomicBool::new(false),
                tls_pin_mismatch: AtomicBool::new(false),
                #[cfg(not(target_arch = "wasm32"))]
                prompt,
                #[cfg(not(target_arch = "wasm32"))]
                cookies,
                #[cfg(not(target_arch = "wasm32"))]
                tls_pin,
                #[cfg(not(target_arch = "wasm32"))]
                local_endpoint,
                #[cfg(not(target_arch = "wasm32"))]
                etag_cache: Arc::new(super::etag_cache::EtagCache::new()),
            }),
            Arc::default(),
            None,
            None,
        )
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
                None,
            )?;
            Ok(Self::from_parts(
                client,
                prompt,
                jar,
                None,
                true,
                Arc::default(),
            ))
        }
        #[cfg(target_arch = "wasm32")]
        Ok(Self::from_parts(Client::new(), Arc::default()))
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
            let local_endpoint = strict_loopback_origin(&base).is_some();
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
                None,
            )?;
            Ok(Self::from_parts(
                client,
                prompt,
                jar,
                None,
                local_endpoint,
                Arc::default(),
            ))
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
            Self::build_prompt_transport(jar.clone(), connect_timeout, idle_timeout, None, None)?;
        Ok(Self::from_parts(
            client,
            prompt,
            jar,
            None,
            true,
            Arc::default(),
        ))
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
            None,
        )?;
        Ok(Self::from_parts(
            client,
            prompt,
            jar,
            None,
            true,
            Arc::default(),
        ))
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
        // A browser/WebView uses its own trust store and cannot enforce our pin.
        if self.6.tls_pin.is_some() {
            return Vec::new();
        }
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
        tls_pin: Option<&crate::pairing::TlsPin>,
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
        let client = with_tls_pin(Client::builder(), tls_pin)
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
            tls_pin,
        )?;
        let http = Self::from_parts(
            client,
            prompt,
            jar,
            tls_pin.cloned(),
            strict_loopback_origin(transport_url.as_str()).is_some(),
            Arc::default(),
        );
        http.6.paired_device.store(true, Ordering::Relaxed);
        Ok(http)
    }
    /// Pre-seed a paired Remote Control device cookie scoped strictly to one HTTPS origin.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn with_device_cookie(
        address: &str,
        token: &str,
        tls_pin: Option<&crate::pairing::TlsPin>,
    ) -> Result<Self> {
        let base = https_endpoint(address)?;
        let url = reqwest::Url::parse(&base)?;
        let origin = url.origin().ascii_serialization();
        Self::build_paired_client(&url, &origin, token, true, tls_pin)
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
        Self::build_paired_client(&transport_url, &origin_header, token, false, None)
    }
    pub fn is_paired_device(&self) -> bool {
        self.6.paired_device.load(Ordering::Relaxed)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn tls_pin(&self) -> Option<&crate::pairing::TlsPin> {
        self.6.tls_pin.as_ref()
    }
    pub fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.1, &other.1)
    }
}
