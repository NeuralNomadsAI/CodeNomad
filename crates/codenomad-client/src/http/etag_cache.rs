//! Bounded native conditional-GET (`ETag` / `If-None-Match` / `304 Not Modified`) cache
//! and singleflight coalescing strictly scoped to OpenCode JSON catalog routes.
use hyper::body::Bytes;
use reqwest::{
    Method, Request, StatusCode,
    header::{
        AUTHORIZATION, CACHE_CONTROL, ETAG, HeaderMap, HeaderValue, IF_MODIFIED_SINCE,
        IF_NONE_MATCH, RANGE,
    },
};
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::watch;

pub(crate) const MAX_ENTRIES: usize = 64;
pub(crate) const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_ENTRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_ETAG_BYTES: usize = 512;

const CATALOG_ROUTES: &[&str] = &[
    "api/config",
    "api/config/shell",
    "api/model",
    "api/provider",
    "api/agent",
    "api/skill",
    "api/project",
    "api/location",
];

const SCOPE_HEADERS: &[&str] = &[
    "accept",
    "x-codenomad-backend-authority",
    "x-codenomad-location",
    "x-codenomad-session-directory",
    "x-opencode-directory",
    "x-opencode-workspace",
];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey(String, Vec<(&'static str, Vec<u8>)>);

#[derive(Clone)]
pub(crate) struct CachedResponse {
    pub(crate) etag: HeaderValue,
    pub(crate) body: Bytes,
    pub(crate) content_type: Option<HeaderValue>,
    pub(crate) cache_control: Option<HeaderValue>,
    pub(crate) vary: Option<HeaderValue>,
}

#[derive(Clone)]
pub(crate) struct SharedResponse {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
}

pub(crate) enum FlightRole {
    Leader {
        id: u64,
        epoch: u64,
        cached: Option<CachedResponse>,
    },
    Follower {
        rx: watch::Receiver<Option<SharedResponse>>,
    },
    Bypass {
        epoch: u64,
        cached: Option<CachedResponse>,
    },
}

struct FlightSlot {
    id: u64,
    timeout: Option<Duration>,
    tx: watch::Sender<Option<SharedResponse>>,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<CacheKey, (CachedResponse, u64)>,
    in_flight: HashMap<CacheKey, FlightSlot>,
    total_bytes: usize,
    tick: u64,
    epoch: u64,
    next_flight_id: u64,
}

impl Inner {
    fn lookup_cached(&mut self, key: &CacheKey) -> Option<CachedResponse> {
        let tick = self.tick.wrapping_add(1);
        let hit = self.entries.get_mut(key).map(|(resp, last)| {
            *last = tick;
            resp.clone()
        });
        if hit.is_some() {
            self.tick = tick;
        }
        hit
    }
}

#[derive(Default)]
pub(crate) struct EtagCache(Mutex<Inner>);

impl EtagCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.lock().epoch
    }
    pub(crate) fn get(&self, key: &CacheKey) -> (u64, Option<CachedResponse>) {
        let mut inner = self.lock();
        let epoch = inner.epoch;
        let hit = inner.lookup_cached(key);
        (epoch, hit)
    }
    pub(crate) fn acquire_flight(
        &self,
        key: &CacheKey,
        req_timeout: Option<Duration>,
    ) -> FlightRole {
        let mut inner = self.lock();
        let epoch = inner.epoch;
        if let Some(slot) = inner.in_flight.get(key) {
            let compatible = match (slot.timeout, req_timeout) {
                (_, None) => true,
                (Some(leader), Some(follower)) => leader <= follower,
                (None, Some(_)) => false,
            };
            if compatible {
                return FlightRole::Follower {
                    rx: slot.tx.subscribe(),
                };
            }
            let cached = inner.lookup_cached(key);
            return FlightRole::Bypass { epoch, cached };
        }
        let cached = inner.lookup_cached(key);
        inner.next_flight_id = inner.next_flight_id.wrapping_add(1);
        let id = inner.next_flight_id;
        let (tx, _rx) = watch::channel(None);
        inner.in_flight.insert(
            key.clone(),
            FlightSlot {
                id,
                timeout: req_timeout,
                tx,
            },
        );
        FlightRole::Leader { id, epoch, cached }
    }
    pub(crate) fn has_waiters(&self, key: &CacheKey, flight_id: u64) -> bool {
        let inner = self.lock();
        inner
            .in_flight
            .get(key)
            .is_some_and(|slot| slot.id == flight_id && slot.tx.receiver_count() > 0)
    }
    pub(crate) fn finish_flight_with(
        &self,
        key: &CacheKey,
        flight_id: u64,
        build: impl FnOnce() -> SharedResponse,
    ) {
        let slot = {
            let mut inner = self.lock();
            if inner.in_flight.get(key).is_some_and(|s| s.id == flight_id) {
                inner.in_flight.remove(key)
            } else {
                None
            }
        };
        if let Some(slot) = slot
            && slot.tx.receiver_count() > 0
        {
            let _ = slot.tx.send(Some(build()));
        }
    }
    pub(crate) fn abandon_flight(&self, key: &CacheKey, flight_id: u64) {
        let slot = {
            let mut inner = self.lock();
            if inner.in_flight.get(key).is_some_and(|s| s.id == flight_id) {
                inner.in_flight.remove(key)
            } else {
                None
            }
        };
        drop(slot);
    }
    pub(crate) fn insert(&self, expected_epoch: u64, key: CacheKey, response: CachedResponse) {
        let size = response.body.len();
        let mut inner = self.lock();
        if inner.epoch != expected_epoch {
            return;
        }
        if let Some((old, _)) = inner.entries.remove(&key) {
            inner.total_bytes = inner.total_bytes.saturating_sub(old.body.len());
        }
        if size > MAX_ENTRY_BYTES || size > MAX_TOTAL_BYTES {
            return;
        }
        while inner.entries.len() >= MAX_ENTRIES
            || inner.total_bytes.saturating_add(size) > MAX_TOTAL_BYTES
        {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, (_, last))| *last)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((removed, _)) = inner.entries.remove(&victim) {
                inner.total_bytes = inner.total_bytes.saturating_sub(removed.body.len());
            }
        }
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        inner.total_bytes = inner.total_bytes.saturating_add(size);
        inner.entries.insert(key, (response, tick));
    }
    pub(crate) fn refresh_on_304(
        &self,
        expected_epoch: u64,
        key: &CacheKey,
        expected_etag: &HeaderValue,
        etag: Option<HeaderValue>,
        cache_control: Option<HeaderValue>,
        vary: Option<HeaderValue>,
    ) {
        let mut inner = self.lock();
        if inner.epoch != expected_epoch {
            return;
        }
        let tick = inner.tick.wrapping_add(1);
        let Some((resp, last)) = inner.entries.get_mut(key) else {
            return;
        };
        if resp.etag != *expected_etag {
            return;
        }
        *last = tick;
        if let Some(etag) = etag {
            resp.etag = etag;
        }
        if let Some(cc) = cache_control {
            resp.cache_control = Some(cc);
        }
        if let Some(vary) = vary {
            resp.vary = Some(vary);
        }
        inner.tick = tick;
    }
    pub(crate) fn remove(&self, key: &CacheKey) {
        let mut inner = self.lock();
        if let Some((old, _)) = inner.entries.remove(key) {
            inner.total_bytes = inner.total_bytes.saturating_sub(old.body.len());
        }
    }
    pub(crate) fn clear(&self) {
        let abandoned = {
            let mut inner = self.lock();
            inner.epoch = inner.epoch.wrapping_add(1);
            inner.entries.clear();
            inner.total_bytes = 0;
            std::mem::take(&mut inner.in_flight)
        };
        drop(abandoned);
    }
    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize) {
        let inner = self.lock();
        (inner.entries.len(), inner.total_bytes)
    }
    #[cfg(test)]
    pub(crate) fn in_flight_waiters(&self, key: &CacheKey) -> usize {
        let inner = self.lock();
        inner
            .in_flight
            .get(key)
            .map_or(0, |slot| slot.tx.receiver_count())
    }
}

fn strip_segment_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let (seg, tail) = path.strip_prefix(prefix)?.split_once('/')?;
    (!seg.is_empty() && seg != "." && seg != "..").then_some(tail)
}

/// Matches strictly the 8 OpenCode 2.6.4 JSON catalog routes (direct, workspace-proxied, or relayed).
pub(crate) fn is_catalog_route(path: &str) -> bool {
    let trimmed = if path.len() > 1 {
        path.trim_end_matches('/')
    } else {
        path
    };
    let tail = if let Some(after_backend) = strip_segment_prefix(trimmed, "/api/backends/") {
        strip_segment_prefix(after_backend, "workspaces/")
            .map_or(after_backend, |w| w.strip_prefix("instance/").unwrap_or(""))
    } else if let Some(after_ws) = strip_segment_prefix(trimmed, "/workspaces/") {
        after_ws.strip_prefix("instance/").unwrap_or("")
    } else {
        trimmed.strip_prefix('/').unwrap_or("")
    };
    CATALOG_ROUTES.contains(&tail)
}

fn split_cache_control(raw: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            parts.push(&raw[start..idx]);
            start = idx + 1;
        }
    }
    if in_quotes {
        return None;
    }
    parts.push(&raw[start..]);
    Some(parts)
}

pub(crate) fn has_no_store(headers: &HeaderMap) -> bool {
    for value in headers.get_all(CACHE_CONTROL) {
        let Ok(raw) = value.to_str() else {
            return true;
        };
        let Some(directives) = split_cache_control(raw) else {
            return true;
        };
        for directive in directives {
            let token = directive.trim();
            if token.is_empty() {
                continue;
            }
            let name = token.split_once('=').map_or(token, |(k, _)| k.trim());
            if name.eq_ignore_ascii_case("no-store") {
                return true;
            }
        }
    }
    false
}

pub(crate) fn extract_etag(headers: &HeaderMap) -> Option<HeaderValue> {
    let mut values = headers.get_all(ETAG).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let trimmed = first.as_bytes().trim_ascii();
    if trimmed.is_empty() || trimmed.len() > MAX_ETAG_BYTES {
        return None;
    }
    let quoted = trimmed.strip_prefix(b"W/").unwrap_or(trimmed);
    let valid = quoted.len() >= 2
        && quoted.first() == Some(&b'"')
        && quoted.last() == Some(&b'"')
        && quoted[1..quoted.len() - 1]
            .iter()
            .all(|&b| b == 0x21 || (0x23..=0x7e).contains(&b) || b >= 0x80);
    valid
        .then(|| HeaderValue::from_bytes(trimmed).ok())
        .flatten()
}

pub(crate) fn cache_key(req: &Request) -> Option<CacheKey> {
    let headers = req.headers();
    if *req.method() != Method::GET
        || req.body().is_some()
        || headers.contains_key(IF_NONE_MATCH)
        || headers.contains_key(IF_MODIFIED_SINCE)
        || headers.contains_key(RANGE)
        || headers.contains_key(AUTHORIZATION)
        || has_no_store(headers)
        || !is_catalog_route(req.url().path())
    {
        return None;
    }
    let mut normalized = req.url().clone();
    normalized.set_fragment(None);
    let path = normalized.path().to_owned();
    if path.len() > 1 && path.ends_with('/') {
        normalized.set_path(path.trim_end_matches('/'));
    }
    let scope = SCOPE_HEADERS
        .iter()
        .flat_map(|&name| {
            headers
                .get_all(name)
                .iter()
                .map(move |v| (name, v.as_bytes().to_vec()))
        })
        .collect();
    Some(CacheKey(normalized.into(), scope))
}
