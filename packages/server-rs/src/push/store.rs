//! Principal-bound Web Push subscription store, opaque route tokens, deduplication,
//! and device revocation state persisted atomically under `<data>/web-push.json`.
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::{
    crypto::{VapidKeyPair, random_token_b64u, validate_subscription_keys},
    transport::validate_endpoint_url,
};
use crate::{fs_util::private_io, shared::panic_guard::Lock};

const STORE_VERSION: u32 = 1;
const STORE_FILENAME: &str = "web-push.json";
pub const MAX_SUBSCRIPTIONS: usize = 64;
pub const MAX_ROUTE_TOKENS: usize = 512;
pub const MAX_SEEN_EVENTS: usize = 1024;
pub const MAX_STORE_BYTES: usize = 256 * 1024;
pub const ROUTE_TOKEN_TTL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushPreferences {
    pub direct_messages: bool,
    pub needs_input: bool,
    pub session_done: bool,
}

impl Default for PushPreferences {
    fn default() -> Self {
        Self { direct_messages: true, needs_input: true, session_done: false }
    }
}

impl PushPreferences {
    fn includes(&self, kind: PushAlertKind) -> bool {
        match kind {
            PushAlertKind::DirectMessage => self.direct_messages,
            PushAlertKind::NeedsInput => self.needs_input,
            PushAlertKind::SessionDone => self.session_done,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushAlertKind {
    DirectMessage,
    NeedsInput,
    SessionDone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushCaller {
    pub owner_key: String,
    pub device_id: Option<Uuid>,
    pub origin: String,
}

impl PushCaller {
    pub fn for_device(device_id: Uuid, origin: String) -> Self {
        let owner_key = hash_hex(&format!("device:{device_id}:{origin}"));
        Self { owner_key, device_id: Some(device_id), origin }
    }

    pub fn for_local(username: &str, origin: String) -> Self {
        let owner_key = hash_hex(&format!("local:{username}:{origin}"));
        Self { owner_key, device_id: None, origin }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSubscription {
    pub owner_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<Uuid>,
    pub origin: String,
    pub endpoint: String,
    pub endpoint_hash: String,
    pub p256dh: String,
    pub auth: String,
    pub preferences: PushPreferences,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTarget {
    pub kind: PushAlertKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The project folder of the conversation, for an app that has no tab of it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRoute {
    token: String,
    owner_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<Uuid>,
    target: RouteTarget,
    expires_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPushStore {
    version: u32,
    vapid_pkcs8: String,
    subscriptions: Vec<StoredSubscription>,
    routes: Vec<StoredRoute>,
}

#[derive(Clone)]
struct StoreInner {
    vapid_pkcs8: String,
    vapid_public_key: String,
    subscriptions: Vec<StoredSubscription>,
    routes: Vec<StoredRoute>,
}

#[derive(Debug)]
pub enum PushStoreError {
    Invalid(&'static str),
    Io(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushStatus {
    pub enabled: bool,
    pub vapid_public_key: String,
    pub subscribed: bool,
    pub preferences: PushPreferences,
}

#[derive(Clone, Debug)]
pub struct DispatchTarget {
    pub subscription: StoredSubscription,
    pub route_token: String,
    pub vapid_pkcs8: String,
}

#[cfg(test)]
pub type TestSender = Arc<
    dyn Fn(&super::transport::ValidatedEndpoint, &str, Vec<u8>, Option<&str>) -> super::transport::PushSendOutcome
        + Send
        + Sync,
>;

pub struct PushState {
    file: PathBuf,
    store: Lock<Option<StoreInner>>,
    /// Bounded `(owner_key, event_key) -> timestamp_ms` dedup cache.
    seen_events: Lock<HashMap<(String, String), u64>>,
    /// Bounded concurrency semaphore for outbound Web Push HTTP requests.
    pub(super) dispatch_slots: Arc<tokio::sync::Semaphore>,
    pub(super) waiting: super::attention::Waiting,
    #[cfg(test)]
    pub(super) test_sender: Lock<Option<TestSender>>,
}

impl PushState {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join(STORE_FILENAME),
            store: Lock::new(None),
            seen_events: Lock::new(HashMap::new()),
            dispatch_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            waiting: Default::default(),
            #[cfg(test)]
            test_sender: Lock::new(None),
        }
    }

    #[cfg(test)]
    pub fn set_test_sender(&self, sender: Option<TestSender>) {
        *self.test_sender.lock().unwrap() = sender;
    }

    fn load_locked<'a>(&self, slot: &'a mut Option<StoreInner>) -> Result<&'a mut StoreInner, PushStoreError> {
        if slot.is_none() {
            let inner = match fs::File::open(&self.file) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    file.take((MAX_STORE_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)
                        .map_err(|e| PushStoreError::Io(e.to_string()))?;
                    if bytes.len() > MAX_STORE_BYTES {
                        return Err(PushStoreError::Io("web push store exceeds size bound".into()));
                    }
                    let parsed: PersistedPushStore =
                        serde_json::from_slice(&bytes).map_err(|e| PushStoreError::Io(e.to_string()))?;
                    if parsed.version != STORE_VERSION {
                        return Err(PushStoreError::Io("unsupported web push store version".into()));
                    }
                    if parsed.subscriptions.len() > MAX_SUBSCRIPTIONS || parsed.routes.len() > MAX_ROUTE_TOKENS {
                        return Err(PushStoreError::Io("web push store exceeds entry bounds".into()));
                    }
                    let kp =
                        VapidKeyPair::from_pkcs8_b64u(&parsed.vapid_pkcs8).map_err(|e| PushStoreError::Io(e.into()))?;
                    StoreInner {
                        vapid_pkcs8: parsed.vapid_pkcs8,
                        vapid_public_key: kp.public_key_b64u(),
                        subscriptions: parsed.subscriptions,
                        routes: parsed.routes,
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let kp = VapidKeyPair::generate().map_err(|e| PushStoreError::Io(e.into()))?;
                    let mut fresh = StoreInner {
                        vapid_pkcs8: kp.pkcs8_b64u(),
                        vapid_public_key: kp.public_key_b64u(),
                        subscriptions: Vec::new(),
                        routes: Vec::new(),
                    };
                    self.persist(&mut fresh)?;
                    fresh
                }
                Err(e) => return Err(PushStoreError::Io(e.to_string())),
            };
            *slot = Some(inner);
        }
        Ok(slot.as_mut().expect("loaded push store"))
    }

    fn persist(&self, inner: &mut StoreInner) -> Result<(), PushStoreError> {
        let bytes = loop {
            let doc = PersistedPushStore {
                version: STORE_VERSION,
                vapid_pkcs8: inner.vapid_pkcs8.clone(),
                subscriptions: inner.subscriptions.clone(),
                routes: inner.routes.clone(),
            };
            let encoded = serde_json::to_vec(&doc).map_err(|e| PushStoreError::Io(e.to_string()))?;
            if encoded.len() <= MAX_STORE_BYTES {
                break encoded;
            }
            if inner.routes.is_empty() {
                return Err(PushStoreError::Io("web push store exceeds size bound".into()));
            }
            let drop_count = (inner.routes.len() / 4).max(1);
            inner.routes.drain(..drop_count);
        };
        if let Some(parent) = self.file.parent() {
            private_io::private_directory(parent).map_err(|e| PushStoreError::Io(e.to_string()))?;
        }
        private_io::write_private(&self.file, &bytes).map_err(|e| PushStoreError::Io(e.to_string()))
    }

    pub fn status(&self, caller: &PushCaller) -> Result<PushStatus, PushStoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let sub = inner.subscriptions.iter().find(|s| s.owner_key == caller.owner_key);
        Ok(PushStatus {
            enabled: true,
            vapid_public_key: inner.vapid_public_key.clone(),
            subscribed: sub.is_some(),
            preferences: sub.map(|s| s.preferences.clone()).unwrap_or_default(),
        })
    }

    pub fn upsert_subscription(
        &self,
        caller: &PushCaller,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        preferences: PushPreferences,
        now_ms: u64,
    ) -> Result<PushStatus, PushStoreError> {
        let validated = validate_endpoint_url(endpoint).map_err(PushStoreError::Invalid)?;
        validate_subscription_keys(p256dh, auth).map_err(PushStoreError::Invalid)?;
        let endpoint_str = validated.url.as_str().to_owned();
        let endpoint_hash = hash_hex(&endpoint_str);

        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut next = inner.clone();

        // Enforce 1 active subscription per owner AND prevent duplicate endpoints across owners.
        let created_at =
            next.subscriptions.iter().find(|s| s.owner_key == caller.owner_key).map(|s| s.created_at).unwrap_or(now_ms);
        next.subscriptions.retain(|s| s.owner_key != caller.owner_key && s.endpoint_hash != endpoint_hash);
        while next.subscriptions.len() >= MAX_SUBSCRIPTIONS {
            if let Some((idx, _)) = next.subscriptions.iter().enumerate().min_by_key(|(_, s)| s.updated_at) {
                next.subscriptions.remove(idx);
            } else {
                break;
            }
        }
        next.subscriptions.push(StoredSubscription {
            owner_key: caller.owner_key.clone(),
            device_id: caller.device_id,
            origin: caller.origin.clone(),
            endpoint: endpoint_str,
            endpoint_hash,
            p256dh: p256dh.trim().to_owned(),
            auth: auth.trim().to_owned(),
            preferences: preferences.clone(),
            created_at,
            updated_at: now_ms,
        });

        self.persist(&mut next)?;
        let vapid_public_key = next.vapid_public_key.clone();
        *inner = next;
        Ok(PushStatus { enabled: true, vapid_public_key, subscribed: true, preferences })
    }

    pub fn unsubscribe(&self, caller: &PushCaller) -> Result<(), PushStoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut next = inner.clone();
        let before_subs = next.subscriptions.len();
        let before_routes = next.routes.len();
        next.subscriptions.retain(|s| s.owner_key != caller.owner_key);
        next.routes.retain(|r| r.owner_key != caller.owner_key);
        if next.subscriptions.len() != before_subs || next.routes.len() != before_routes {
            self.persist(&mut next)?;
            *inner = next;
        }
        Ok(())
    }

    pub fn remove_subscription_by_endpoint(&self, endpoint_hash: &str) {
        let mut slot = self.store.lock().unwrap();
        let Ok(inner) = self.load_locked(&mut slot) else { return };
        let mut next = inner.clone();
        let before = next.subscriptions.len();
        next.subscriptions.retain(|s| s.endpoint_hash != endpoint_hash);
        if next.subscriptions.len() != before {
            if self.persist(&mut next).is_ok() {
                *inner = next;
            } else {
                // Fail-closed in memory even if disk write fails.
                inner.subscriptions.retain(|s| s.endpoint_hash != endpoint_hash);
            }
        }
    }

    /// Immediately removes all subscriptions and route tokens owned by `device_id`.
    /// Clears in-memory state fail-closed even if disk persistence fails.
    pub fn revoke_device(&self, device_id: Uuid) {
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && self.file.exists() {
            let _ = self.load_locked(&mut slot);
        }
        if let Some(inner) = slot.as_mut() {
            let mut next = inner.clone();
            next.subscriptions.retain(|s| s.device_id != Some(device_id));
            next.routes.retain(|r| r.device_id != Some(device_id));
            if let Err(err) = self.persist(&mut next) {
                eprintln!("web push device revocation persist failed: {err:?}");
            }
            *inner = next;
        }
    }

    /// Immediately removes all paired-device subscriptions and route tokens.
    pub fn revoke_all_devices(&self) {
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && self.file.exists() {
            let _ = self.load_locked(&mut slot);
        }
        if let Some(inner) = slot.as_mut() {
            let mut next = inner.clone();
            next.subscriptions.retain(|s| s.device_id.is_none());
            next.routes.retain(|r| r.device_id.is_none());
            if let Err(err) = self.persist(&mut next) {
                eprintln!("web push revoke_all_devices persist failed: {err:?}");
            }
            *inner = next;
        }
    }

    /// Immediately removes all local-origin (`device_id: None`) subscriptions and route tokens
    /// (for example after rotating the local server password).
    pub fn revoke_local(&self) {
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && self.file.exists() {
            let _ = self.load_locked(&mut slot);
        }
        if let Some(inner) = slot.as_mut() {
            let mut next = inner.clone();
            next.subscriptions.retain(|s| s.device_id.is_some());
            next.routes.retain(|r| r.device_id.is_some());
            if let Err(err) = self.persist(&mut next) {
                eprintln!("web push revoke_local persist failed: {err:?}");
            }
            *inner = next;
        }
    }

    pub fn subscription_still_live(&self, owner_key: &str, endpoint_hash: &str) -> bool {
        let slot = self.store.lock().unwrap();
        slot.as_ref().is_some_and(|inner| {
            inner.subscriptions.iter().any(|s| s.owner_key == owner_key && s.endpoint_hash == endpoint_hash)
        })
    }

    /// Whether any subscription asks for `kind`, so nothing is read for an alert nobody wants.
    /// May read the disk: never call it on the event bridge or a runtime thread.
    pub fn wants(&self, kind: PushAlertKind) -> bool {
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && !self.file.exists() {
            return false;
        }
        self.load_locked(&mut slot).is_ok_and(|inner| inner.subscriptions.iter().any(|s| s.preferences.includes(kind)))
    }

    /// Allocates opaque per-principal route tokens for every eligible, non-duplicate subscriber
    /// matching `kind` and persists them atomically before network dispatch.
    pub fn prepare_dispatches(
        &self,
        kind: PushAlertKind,
        event_key: &str,
        target: &RouteTarget,
        now_ms: u64,
    ) -> Result<Vec<DispatchTarget>, PushStoreError> {
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && !self.file.exists() {
            return Ok(Vec::new());
        }
        let inner = self.load_locked(&mut slot)?;
        let eligible: Vec<StoredSubscription> =
            inner.subscriptions.iter().filter(|s| s.preferences.includes(kind)).cloned().collect();
        if eligible.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen = self.seen_events.lock().unwrap();
        if seen.len() > MAX_SEEN_EVENTS {
            let cutoff = now_ms.saturating_sub(24 * 60 * 60 * 1000);
            seen.retain(|_, ts| *ts >= cutoff);
            if seen.len() > MAX_SEEN_EVENTS {
                seen.clear();
            }
        }

        let mut next = inner.clone();
        next.routes.retain(|r| r.expires_at > now_ms);
        let mut out = Vec::new();
        let mut claimed = Vec::new();
        for sub in eligible {
            let dedup_key = (sub.owner_key.clone(), event_key.to_owned());
            if seen.contains_key(&dedup_key) {
                continue;
            }
            let token = random_token_b64u(24).map_err(|e| PushStoreError::Io(e.into()))?;
            while next.routes.len() >= MAX_ROUTE_TOKENS {
                next.routes.remove(0);
            }
            next.routes.push(StoredRoute {
                token: token.clone(),
                owner_key: sub.owner_key.clone(),
                device_id: sub.device_id,
                target: target.clone(),
                expires_at: now_ms.saturating_add(ROUTE_TOKEN_TTL_MS),
            });
            claimed.push(dedup_key);
            out.push(DispatchTarget { subscription: sub, route_token: token, vapid_pkcs8: next.vapid_pkcs8.clone() });
        }

        if !out.is_empty() {
            self.persist(&mut next)?;
            *inner = next;
            for key in claimed {
                seen.insert(key, now_ms);
            }
        }
        Ok(out)
    }

    /// Resolves an opaque route token strictly for its owning principal if unexpired.
    pub fn resolve_route(
        &self,
        caller: &PushCaller,
        token: &str,
        now_ms: u64,
    ) -> Result<Option<RouteTarget>, PushStoreError> {
        if !valid_route_token(token) {
            return Ok(None);
        }
        let mut slot = self.store.lock().unwrap();
        if slot.is_none() && !self.file.exists() {
            return Ok(None);
        }
        let inner = self.load_locked(&mut slot)?;
        Ok(inner
            .routes
            .iter()
            .find(|r| {
                r.owner_key == caller.owner_key
                    && r.expires_at > now_ms
                    && bool::from(r.token.as_bytes().ct_eq(token.as_bytes()))
            })
            .map(|r| r.target.clone()))
    }
}

pub(crate) use crate::auth_types::valid_push_route_token as valid_route_token;

fn hash_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
