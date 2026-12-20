//! Native HTTP request wrapper adding 1x stale keep-alive EOF retry for idempotent `GET`/`HEAD`
//! and transparent conditional-`GET` (`ETag` / `If-None-Match` / `304`) caching for OpenCode
//! catalog routes.
use super::etag_cache::{self, CachedResponse, EtagCache, MAX_ENTRY_BYTES};
use futures_lite::StreamExt;
use reqwest::{
    Client, Method, Request, Response, StatusCode,
    header::{
        CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, ETAG, HeaderMap, HeaderName,
        HeaderValue, IF_NONE_MATCH, TRANSFER_ENCODING, VARY,
    },
};
use std::{fmt, sync::Arc, time::Duration};

fn combine_header(headers: &HeaderMap, name: HeaderName) -> Option<HeaderValue> {
    let mut values = headers.get_all(&name).iter();
    let first = values.next()?;
    let Some(second) = values.next() else {
        return Some(first.clone());
    };
    let mut combined = Vec::from(first.as_bytes());
    for value in std::iter::once(second).chain(values) {
        combined.extend_from_slice(b", ");
        combined.extend_from_slice(value.as_bytes());
    }
    HeaderValue::from_bytes(&combined)
        .ok()
        .or_else(|| Some(first.clone()))
}

fn build_synthesized_response(status: StatusCode, headers: &HeaderMap, body: Vec<u8>) -> Response {
    let len = body.len();
    let mut response = hyper::Response::new(body);
    *response.status_mut() = status;
    let out = response.headers_mut();
    for (name, value) in headers {
        if !matches!(*name, TRANSFER_ENCODING | CONTENT_LENGTH | CONTENT_ENCODING) {
            out.append(name.clone(), value.clone());
        }
    }
    out.insert(CONTENT_LENGTH, HeaderValue::from(len));
    Response::from(response)
}

fn build_streaming_response(
    status: StatusCode,
    headers: &HeaderMap,
    body: reqwest::Body,
) -> Response {
    let mut response = hyper::Response::new(body);
    *response.status_mut() = status;
    let out = response.headers_mut();
    for (name, value) in headers {
        if !matches!(*name, TRANSFER_ENCODING | CONTENT_LENGTH | CONTENT_ENCODING) {
            out.append(name.clone(), value.clone());
        }
    }
    Response::from(response)
}

fn build_cached_200_response(
    cached: &CachedResponse,
    response_304: &Response,
    refreshed_etag: Option<&HeaderValue>,
) -> Response {
    let mut headers = HeaderMap::new();
    if let Some(ct) = &cached.content_type {
        headers.insert(CONTENT_TYPE, ct.clone());
    }
    headers.insert(ETAG, refreshed_etag.unwrap_or(&cached.etag).clone());
    if let Some(cc) = combine_header(response_304.headers(), CACHE_CONTROL)
        .or_else(|| cached.cache_control.clone())
    {
        headers.insert(CACHE_CONTROL, cc);
    }
    if let Some(vary) = combine_header(response_304.headers(), VARY).or_else(|| cached.vary.clone())
    {
        headers.insert(VARY, vary);
    }
    build_synthesized_response(StatusCode::OK, &headers, cached.body.clone())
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
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut => {
                    return false;
                }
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

async fn execute_with_stale_retry(
    client: &Client,
    req: Request,
    mut retry: Option<Request>,
) -> reqwest::Result<Response> {
    let mut current = req;
    loop {
        match client.execute(current).await {
            Ok(response) => return Ok(response),
            Err(err) if is_stale_reused_socket_error(&err) => match retry.take() {
                Some(retry_req) => current = retry_req,
                None => return Err(err),
            },
            Err(err) => return Err(err),
        }
    }
}

async fn finalize_cacheable_response(
    cache: &EtagCache,
    expected_epoch: u64,
    key: etag_cache::CacheKey,
    response: Response,
) -> reqwest::Result<Response> {
    if response.status() != StatusCode::OK {
        cache.remove(&key);
        return Ok(response);
    }
    let Some(etag) = etag_cache::extract_etag(response.headers()) else {
        cache.remove(&key);
        return Ok(response);
    };
    if etag_cache::has_no_store(response.headers())
        || response
            .content_length()
            .is_some_and(|len| len > MAX_ENTRY_BYTES as u64)
    {
        cache.remove(&key);
        return Ok(response);
    }
    let status = response.status();
    let headers = response.headers().clone();
    let mut stream = response.bytes_stream();
    let mut prefix = Vec::new();
    let mut total = 0usize;
    let mut overflowed = false;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len());
        prefix.push(chunk);
        if total > MAX_ENTRY_BYTES {
            overflowed = true;
            break;
        }
    }
    if overflowed {
        cache.remove(&key);
        let replay =
            futures_lite::stream::iter(prefix.into_iter().map(reqwest::Result::Ok)).chain(stream);
        return Ok(build_streaming_response(
            status,
            &headers,
            reqwest::Body::wrap_stream(replay),
        ));
    }
    let mut body = Vec::with_capacity(total);
    for chunk in prefix {
        body.extend_from_slice(&chunk);
    }
    cache.insert(
        expected_epoch,
        key,
        CachedResponse {
            etag,
            body: body.clone(),
            content_type: headers.get(CONTENT_TYPE).cloned(),
            cache_control: combine_header(&headers, CACHE_CONTROL),
            vary: combine_header(&headers, VARY),
        },
    );
    Ok(build_synthesized_response(status, &headers, body))
}

async fn send_cacheable_get(
    client: &Client,
    cache: &EtagCache,
    mut req: Request,
    key: etag_cache::CacheKey,
) -> reqwest::Result<Response> {
    let (start_epoch, cached) = cache.get(&key);
    let unconditional = cached.as_ref().and_then(|_| req.try_clone());
    if let Some(ref entry) = cached {
        req.headers_mut().insert(IF_NONE_MATCH, entry.etag.clone());
    }
    let retry = req.try_clone();
    let response = Box::pin(execute_with_stale_retry(client, req, retry)).await?;
    let (expected_epoch, final_response) = if response.status() == StatusCode::NOT_MODIFIED {
        if let Some(entry) = cached {
            if cache.epoch() != start_epoch
                && let Some(fresh_req) = unconditional
            {
                let fresh_retry = fresh_req.try_clone();
                let fresh_epoch = cache.epoch();
                let fresh_response =
                    Box::pin(execute_with_stale_retry(client, fresh_req, fresh_retry)).await?;
                (fresh_epoch, fresh_response)
            } else {
                let refreshed_etag = etag_cache::extract_etag(response.headers());
                let malformed_etag =
                    response.headers().contains_key(ETAG) && refreshed_etag.is_none();
                if etag_cache::has_no_store(response.headers()) || malformed_etag {
                    cache.remove(&key);
                } else {
                    cache.refresh_on_304(
                        start_epoch,
                        &key,
                        &entry.etag,
                        refreshed_etag.clone(),
                        combine_header(response.headers(), CACHE_CONTROL),
                        combine_header(response.headers(), VARY),
                    );
                }
                return Ok(build_cached_200_response(
                    &entry,
                    &response,
                    refreshed_etag.as_ref(),
                ));
            }
        } else {
            cache.remove(&key);
            return Ok(response);
        }
    } else {
        (start_epoch, response)
    };
    Box::pin(finalize_cacheable_response(
        cache,
        expected_epoch,
        key,
        final_response,
    ))
    .await
}

/// Native request builder wrapping `reqwest::RequestBuilder` with 1x stale keep-alive EOF retry
/// on idempotent `GET`/`HEAD` and conditional-`GET` catalog caching.
pub struct RequestBuilder {
    inner: reqwest::RequestBuilder,
    etag_cache: Arc<EtagCache>,
}

impl RequestBuilder {
    pub(super) fn new(inner: reqwest::RequestBuilder, etag_cache: Arc<EtagCache>) -> Self {
        Self { inner, etag_cache }
    }

    pub fn header<K, V>(self, key: K, value: V) -> Self
    where
        reqwest::header::HeaderName: TryFrom<K>,
        <reqwest::header::HeaderName as TryFrom<K>>::Error: Into<hyper::http::Error>,
        reqwest::header::HeaderValue: TryFrom<V>,
        <reqwest::header::HeaderValue as TryFrom<V>>::Error: Into<hyper::http::Error>,
    {
        Self {
            inner: self.inner.header(key, value),
            etag_cache: self.etag_cache,
        }
    }

    pub fn headers(self, headers: reqwest::header::HeaderMap) -> Self {
        Self {
            inner: self.inner.headers(headers),
            etag_cache: self.etag_cache,
        }
    }

    pub fn basic_auth<U, P>(self, username: U, password: Option<P>) -> Self
    where
        U: fmt::Display,
        P: fmt::Display,
    {
        Self {
            inner: self.inner.basic_auth(username, password),
            etag_cache: self.etag_cache,
        }
    }

    pub fn bearer_auth<T>(self, token: T) -> Self
    where
        T: fmt::Display,
    {
        Self {
            inner: self.inner.bearer_auth(token),
            etag_cache: self.etag_cache,
        }
    }

    pub fn body<T: Into<reqwest::Body>>(self, body: T) -> Self {
        Self {
            inner: self.inner.body(body),
            etag_cache: self.etag_cache,
        }
    }

    pub fn timeout(self, timeout: Duration) -> Self {
        Self {
            inner: self.inner.timeout(timeout),
            etag_cache: self.etag_cache,
        }
    }

    pub fn query<T: serde::Serialize + ?Sized>(self, query: &T) -> Self {
        Self {
            inner: self.inner.query(query),
            etag_cache: self.etag_cache,
        }
    }

    pub fn form<T: serde::Serialize + ?Sized>(self, form: &T) -> Self {
        Self {
            inner: self.inner.form(form),
            etag_cache: self.etag_cache,
        }
    }

    pub fn json<T: serde::Serialize + ?Sized>(self, json: &T) -> Self {
        Self {
            inner: self.inner.json(json),
            etag_cache: self.etag_cache,
        }
    }

    pub fn version(self, version: reqwest::Version) -> Self {
        Self {
            inner: self.inner.version(version),
            etag_cache: self.etag_cache,
        }
    }

    pub fn build(self) -> reqwest::Result<Request> {
        self.inner.build()
    }

    pub fn try_clone(&self) -> Option<Self> {
        Some(Self {
            inner: self.inner.try_clone()?,
            etag_cache: Arc::clone(&self.etag_cache),
        })
    }

    pub fn send(
        self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = reqwest::Result<Response>> + Send>>
    {
        Box::pin(self.send_inner())
    }

    async fn send_inner(self) -> reqwest::Result<Response> {
        let (client, built) = self.inner.build_split();
        let req = built?;
        if matches!(
            *req.method(),
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) {
            self.etag_cache.clear();
            let result = Box::pin(client.execute(req)).await;
            self.etag_cache.clear();
            return result;
        }
        if matches!(*req.method(), Method::GET | Method::HEAD) {
            if *req.method() == Method::GET
                && let Some(key) = etag_cache::cache_key(&req)
            {
                return Box::pin(send_cacheable_get(&client, &self.etag_cache, req, key)).await;
            }
            let retry = req.try_clone();
            return Box::pin(execute_with_stale_retry(&client, req, retry)).await;
        }
        Box::pin(client.execute(req)).await
    }
}
