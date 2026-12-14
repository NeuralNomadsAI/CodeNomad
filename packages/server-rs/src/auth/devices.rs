//! Paired remote devices: one-time pairing links, the device registry under the data
//! folder and the HTTPS pairing exchange that binds a device cookie.
use crate::{
    Shared,
    auth::tls::{self, Channel},
    shared::panic_guard::Lock,
};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Path as RoutePath, Request, State},
    http::{StatusCode as Status, header},
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) mod approval;
pub(crate) mod invitations;
use invitations::{Attribution, Invitation};

pub const COOKIE: &str = crate::auth_types::DEVICE_COOKIE;
pub fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}
const INVALID: &str = "This pairing link is invalid, already used or expired";
const INVALID_CODE_FORMAT: &str = "invalid code format";
const TOUCH_INTERVAL: Duration = Duration::from_secs(600);
const DISK_SYNC_INTERVAL: Duration = Duration::from_secs(1);
const INVITATION_FULL: &str = "Device limit reached; revoke a paired device before using this invitation";
const PAIRING_RATE_LIMITED: &str = "Pairing rate limited";
const INVITATION_LOOKUP_LIMIT: usize = 2;
const MAX_DEVICES: usize = 32;
const MAX_REGISTRY_BYTES: usize = 65536;
type Fail = Box<dyn std::error::Error>;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: Uuid,
    name: String,
    token_hash: String,
    created_at: String,
    last_seen_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    push_epoch: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    server: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    approved_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invitation: Option<Attribution>,
}
impl Device {
    fn public(&self) -> Value {
        let mut r = json!({"id":self.id,"name":self.name,"createdAt":self.created_at,"lastSeenAt":self.last_seen_at});
        if let Some(origin) = &self.origin {
            r["origin"] = json!(origin);
        }
        if let Some(name) = &self.approved_by {
            r["approvedBy"] = json!(name);
        }
        if let Some(invitation) = &self.invitation {
            r["invitationName"] = json!(invitation.name);
        }
        r
    }
    fn live(&self) -> bool {
        self.last_seen().is_some_and(|t| t.timestamp_millis() + 30 * 86400000 > Utc::now().timestamp_millis())
    }

    fn last_seen(&self) -> Option<DateTime<chrono::FixedOffset>> {
        DateTime::parse_from_rfc3339(&self.last_seen_at).ok()
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    version: u8,
    route: String,
    devices: Vec<Device>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tunnel_push_epoch: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previews: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    invitations: Vec<Invitation>,
}
impl Document {
    /// Disk owns membership and liveness. Newer touches only update live credentials still on disk.
    fn merge_activity(&mut self, live: &Self) {
        for device in &mut self.devices {
            if !device.live() {
                continue;
            }
            if let Some(current) = live.devices.iter().find(|current| {
                current.id == device.id && current.token_hash == device.token_hash && current.origin == device.origin
            }) && current.last_seen() > device.last_seen()
            {
                device.last_seen_at.clone_from(&current.last_seen_at);
            }
        }
    }

    fn add_device(&mut self, device: Device) -> Option<Uuid> {
        let evicted = if self.devices.len() >= MAX_DEVICES {
            // Choose among the existing devices before publishing the new pairing.
            self.devices
                .iter()
                .enumerate()
                .min_by_key(|(_, paired)| paired.last_seen())
                .map(|(index, _)| index)
                .map(|index| self.devices.remove(index).id)
        } else {
            None
        };
        self.devices.push(device);
        evicted
    }
}
struct Pairing {
    hash: [u8; 32],
    until: Instant,
    origin: Option<String>,
    id: Option<Uuid>,
}
struct PreparedDevice {
    device: Device,
    token: String,
    invitation_lookup: Option<(String, &'static str)>,
}
pub struct Devices {
    file: PathBuf,
    doc: Document,
    persisted: bool,
    disk_digest: Option<[u8; 32]>,
    pairing: Option<Pairing>,
    approvals: approval::Requests,
    pub origin: String,
    pub origins: Vec<String>,
    pub ingress: bool,
    pub disabled_by_admin: bool,
    pub revocation_locked: bool,
    pending_revocations: HashMap<Uuid, Value>,
    pending_preview_revocations: HashSet<Uuid>,
    preview_revoke_wanted: u64,
    preview_revoke_done: u64,
    pairing_pin: Option<(String, Vec<String>)>,
    tokens: HashMap<Uuid, (bool, CancellationToken)>,
    written: HashMap<Uuid, Instant>,
    failures: u32,
    reset: Instant,
    persist_gate: Arc<tokio::sync::Mutex<()>>,
    preview_flush_gate: Arc<tokio::sync::Mutex<()>>,
    invitation_lookups: Arc<Semaphore>,
}
fn entropy<const N: usize>() -> Result<[u8; N], Fail> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|_| "Random source unavailable")?;
    Ok(b)
}
fn hash(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn pairing_link(base: &str, code: &str, expires_at: String) -> Value {
    json!({"url": format!("{base}/remote-pair#{code}"), "expiresAt": expires_at})
}
fn valid_code_format(code: &str) -> bool {
    code.len() == 32 && code.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub fn direct_origin(origin: &str) -> bool {
    reqwest::Url::parse(origin).is_ok_and(|url|url.scheme()=="https" && url.host_str().is_some_and(|host| {
            let host=host.trim_matches(['[',']']).trim_end_matches('.').to_ascii_lowercase();
            !host.starts_with("0.") && host.parse::<std::net::IpAddr>().map_or_else(|_|host!="localhost"&&!host.ends_with(".localhost"),
                |ip| !ip.is_unspecified()&&!ip.is_loopback()&&!matches!(ip,std::net::IpAddr::V6(v) if v.to_ipv4_mapped().is_some_and(|v|v.is_loopback()||v.is_unspecified())))
        }))
}
/// The reference's `remote-control-devices.json` in the private data folder, shared with it: a device
/// paired by either server is admitted, and revoked, by both. An earlier `devices/` copy moves there once.
pub fn open(data: &Path, tls: Option<&tls::Listener>) -> Result<Arc<Lock<Devices>>, Fail> {
    let file = data.join("remote-control-devices.json");
    let earlier = data.join("devices").join("remote-control-devices.json");
    if !file.exists() && earlier.is_file() {
        fs::rename(&earlier, &file)?;
    }
    let (origin, origins, ingress) = match tls {
        Some(tls) => (tls.origin.clone(), tls.direct_origins.clone(), tls.ingress),
        None => (String::new(), Vec::new(), false),
    };
    let mut devices = Devices::open(file, origin, origins, ingress)?;
    devices.pairing_pin = tls.and_then(tls::Listener::pairing_pin);
    Ok(Arc::new(Lock::new(devices)))
}

#[cfg(test)]
pub(crate) fn open_for_test(data: &Path, origin: String, origins: Vec<String>) -> Arc<Lock<Devices>> {
    Arc::new(Lock::new(
        Devices::open_with_policy(data.join("remote-control-devices.json"), origin, origins, false, false).unwrap(),
    ))
}

#[cfg(test)]
pub(crate) fn open_for_test_with_policy(
    data: &Path,
    origin: String,
    origins: Vec<String>,
    disabled_by_admin: bool,
) -> Arc<Lock<Devices>> {
    Arc::new(Lock::new(
        Devices::open_with_policy(data.join("remote-control-devices.json"), origin, origins, false, disabled_by_admin)
            .unwrap(),
    ))
}
#[cfg(test)]
pub(crate) fn open_ingress_for_test(data: &Path, origin: String) -> Arc<Lock<Devices>> {
    Arc::new(Lock::new(
        Devices::open(data.join("remote-control-devices.json"), origin.clone(), vec![origin], true).unwrap(),
    ))
}
/// Expired pairings and sessions leave the registry within 250 ms; changes written by other
/// processes sharing the same data folder are picked up within ~1 s.
pub async fn sweep(app: Shared, stop: CancellationToken) {
    let mut last_sync = Instant::now();
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
        if last_sync.elapsed() >= DISK_SYNC_INTERVAL {
            sync_from_disk(&app, SyncMode::Sweep).await;
            last_sync = Instant::now();
        }
        if let Some(devices) = &app.devices {
            let expired_approvals = {
                let mut d = devices.lock().unwrap();
                d.prune();
                d.approvals.prune(Instant::now())
            };
            flush_preview_revocations(&app, devices).await;
            if expired_approvals {
                approval::changed(&app);
            }
        }
    }
}

enum DiskRead {
    Unchanged,
    Missing,
    Updated(Document, [u8; 32]),
}

enum SyncMode {
    Sweep,
    LocalRead,
}

async fn flush_preview_revocations(app: &Shared, devices: &Arc<Lock<Devices>>) {
    let gate = devices.lock().unwrap().preview_flush_gate.clone();
    let _flush = gate.lock().await;
    loop {
        let (wanted, need_all, revoked_devices) = {
            let mut d = devices.lock().unwrap();
            let wanted = d.preview_revoke_wanted;
            let need_all = d.has_pending_revoke_all_previews();
            let revoked_devices: Vec<Uuid> = d.pending_preview_revocations.drain().collect();
            (wanted, need_all, revoked_devices)
        };
        if !need_all && revoked_devices.is_empty() {
            break;
        }
        if need_all {
            app.previews.revoke_devices();
            let mut d = devices.lock().unwrap();
            if d.preview_revoke_done < wanted {
                d.preview_revoke_done = wanted;
            }
        }
        for id in revoked_devices {
            app.previews.revoke_device(id);
        }
    }
}

/// Synchronizes the in-memory device registry with changes persisted by other processes on the
/// same configuration folder, cancelling live streams and previews for revoked/expired devices
/// and applying preview policy changes.
async fn sync_from_disk(app: &Shared, mode: SyncMode) {
    let Some(devices) = app.devices.clone() else { return };
    let gate = devices.lock().unwrap().persist_gate.clone();
    // Local reads wait for publication; the sweep can retry on its next tick.
    let io = match mode {
        SyncMode::Sweep => match gate.try_lock_owned() {
            Ok(io) => io,
            Err(_) => return,
        },
        SyncMode::LocalRead => gate.lock_owned().await,
    };
    let (file, persisted, known_digest, route) = {
        let d = devices.lock().unwrap();
        (d.file.clone(), d.persisted, d.disk_digest, d.doc.route.clone())
    };
    let read = tokio::task::spawn_blocking(move || match Devices::read_disk_if_changed(&file, known_digest) {
        Ok(DiskRead::Missing) if persisted => {
            let _lock = lock_registry_file(&file).ok()?;
            match Devices::read_disk_if_changed(&file, known_digest) {
                Ok(DiskRead::Missing) => Some((Document { version: 1, route, ..Default::default() }, None, false)),
                Ok(DiskRead::Updated(doc, digest)) => Some((doc, Some(digest), true)),
                _ => None,
            }
        }
        Ok(DiskRead::Updated(doc, digest)) => Some((doc, Some(digest), true)),
        _ => None,
    })
    .await
    .ok()
    .flatten();
    if let Some((doc, digest, next_persisted)) = read {
        let mut d = devices.lock().unwrap();
        d.apply_disk_sync(doc, digest, next_persisted);
    }
    drop(io);
    flush_preview_revocations(app, &devices).await;
}
impl Devices {
    pub(crate) fn paired_name(&self, id: Uuid) -> Option<&str> {
        if self.disabled_by_admin || self.revocation_locked {
            return None;
        }
        self.doc.devices.iter().find(|d| d.id == id && !d.server && d.live()).map(|d| d.name.as_str())
    }

    pub fn is_paired(&self, id: Uuid, origin: Option<&str>) -> bool {
        !self.disabled_by_admin
            && !self.revocation_locked
            && self.doc.devices.iter().any(|d| d.id == id && d.origin.as_deref() == origin && d.live())
    }
    pub(crate) fn is_authorized(&self, id: Uuid, tunnel_active: bool) -> bool {
        if self.disabled_by_admin || self.revocation_locked {
            return false;
        }
        self.doc.devices.iter().any(|d| {
            d.id == id
                && d.live()
                && match d.origin.as_deref() {
                    None => tunnel_active || self.ingress,
                    Some(origin) => self.origins.iter().any(|o| o == origin) && direct_origin(origin),
                }
        })
    }
    /// Registry setting: previews are enabled by default unless explicitly turned off.
    pub fn previews_allowed(&self) -> bool {
        self.doc.previews != Some(false)
    }
    /// Effective remote preview admission, respecting administrator disable, revocation lock and
    /// any queued global preview revocation still waiting to tear down prior remote previews.
    pub fn previews_allowed_for_remote(&self) -> bool {
        !self.disabled_by_admin
            && !self.revocation_locked
            && !self.has_pending_revoke_all_previews()
            && self.previews_allowed()
    }
    fn has_pending_revoke_all_previews(&self) -> bool {
        self.preview_revoke_wanted != self.preview_revoke_done
    }
    fn request_revoke_all_previews(&mut self) {
        self.preview_revoke_wanted = self.preview_revoke_wanted.wrapping_add(1);
    }
    pub fn starts_on_launch(&self) -> bool {
        self.doc.enabled == Some(true)
    }
    pub fn is_persisted(&self) -> bool {
        self.persisted && self.pending_revocations.is_empty()
    }
    pub fn paired_count(&self) -> usize {
        self.doc.devices.iter().filter(|d| d.live()).count()
    }
    /// Cancels an unused tunnel code; a direct HTTPS code is independent of the tunnel.
    pub fn cancel_tunnel_pairing(&mut self) {
        self.approvals.clear_tunnel();
        if self.pairing.as_ref().is_some_and(|p| p.origin.is_none()) {
            self.pairing = None;
        }
    }
    pub fn issue_tunnel(&mut self, base_url: &str) -> Result<Value, Fail> {
        self.issue_with_base(None, base_url)
    }
    fn active_pairing(&self) -> Option<&Pairing> {
        self.pairing.as_ref().filter(|p| p.until > Instant::now())
    }
    pub(crate) fn tunnel_pairing_id(&self) -> Option<Uuid> {
        self.active_pairing().filter(|p| p.origin.is_none())?.id
    }
    pub(crate) fn direct_pairing_id(&self) -> Option<Uuid> {
        self.active_pairing().filter(|p| p.origin.is_some())?.id
    }
    fn open(file: PathBuf, origin: String, origins: Vec<String>, ingress: bool) -> Result<Self, Fail> {
        let disabled_by_admin = match crate::config::remote_control().trim().to_ascii_lowercase().as_str() {
            "" => false,
            "disabled" => true,
            _ => return Err("Unknown remote control policy".into()),
        };
        Self::open_with_policy(file, origin, origins, ingress, disabled_by_admin)
    }
    fn open_with_policy(
        file: PathBuf,
        origin: String,
        origins: Vec<String>,
        ingress: bool,
        disabled_by_admin: bool,
    ) -> Result<Self, Fail> {
        let (doc, persisted, disk_digest) = match Self::read_disk_if_changed(&file, None)? {
            DiskRead::Updated(doc, digest) => (doc, true, Some(digest)),
            DiskRead::Missing | DiskRead::Unchanged => (
                Document { version: 1, route: format!("codenomad-{}", hex(&entropy::<6>()?)), ..Default::default() },
                false,
                None,
            ),
        };
        let mut devices = Self::new(file, doc, persisted, origin, origins, ingress, disabled_by_admin);
        devices.disk_digest = disk_digest;
        Ok(devices)
    }
    fn new(
        file: PathBuf,
        mut doc: Document,
        persisted: bool,
        origin: String,
        origins: Vec<String>,
        ingress: bool,
        disabled_by_admin: bool,
    ) -> Self {
        // Invitation decisions use the registry file, including after a lease handoff.
        doc.invitations.clear();
        let (tokens, written, reset) = (HashMap::new(), HashMap::new(), Instant::now());
        Self {
            file,
            doc,
            persisted,
            disk_digest: None,
            pairing: None,
            approvals: approval::Requests::default(),
            origin,
            origins,
            ingress,
            disabled_by_admin,
            revocation_locked: false,
            pending_revocations: HashMap::new(),
            pending_preview_revocations: HashSet::new(),
            preview_revoke_wanted: 0,
            preview_revoke_done: 0,
            pairing_pin: None,
            tokens,
            written,
            failures: 0,
            reset,
            persist_gate: Arc::new(tokio::sync::Mutex::new(())),
            preview_flush_gate: Arc::new(tokio::sync::Mutex::new(())),
            invitation_lookups: Arc::new(Semaphore::new(INVITATION_LOOKUP_LIMIT)),
        }
    }
    fn valid_doc(doc: &Document) -> bool {
        doc.version == 1
            && doc.devices.len() <= MAX_DEVICES
            && !doc.route.is_empty()
            && doc.route.len() <= 63
            && doc.route.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && doc.devices.iter().all(|d| {
                d.token_hash.len() == 64
                    && d.token_hash.bytes().all(|b| b.is_ascii_hexdigit())
                    && DateTime::parse_from_rfc3339(&d.last_seen_at).is_ok()
                    && DateTime::parse_from_rfc3339(&d.created_at).is_ok()
                    && !d.name.is_empty()
                    && d.name.encode_utf16().count() <= 80
                    && d.invitation.as_ref().is_none_or(|i| invitations::valid_name(&i.name))
            })
            && invitations::valid_registry(&doc.invitations)
    }
    fn read_disk_if_changed(file: &Path, known: Option<[u8; 32]>) -> Result<DiskRead, Fail> {
        match fs::File::open(file) {
            Ok(f) => {
                let mut data = Vec::new();
                f.take((MAX_REGISTRY_BYTES + 1) as u64).read_to_end(&mut data)?;
                if data.len() > MAX_REGISTRY_BYTES {
                    return Err("Device registry exceeds limit".into());
                }
                let digest: [u8; 32] = Sha256::digest(&data).into();
                if known == Some(digest) {
                    return Ok(DiskRead::Unchanged);
                }
                let doc: Document = serde_json::from_slice(&data)?;
                if !Self::valid_doc(&doc) {
                    return Err("Invalid device registry; left unchanged".into());
                }
                Ok(DiskRead::Updated(doc, digest))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(DiskRead::Missing),
            Err(e) => Err(e.into()),
        }
    }
    fn read_disk(file: &Path) -> Result<Option<Document>, Fail> {
        match Self::read_disk_if_changed(file, None)? {
            DiskRead::Updated(doc, _) => Ok(Some(doc)),
            DiskRead::Missing | DiskRead::Unchanged => Ok(None),
        }
    }
    fn apply_persisted_doc(
        &mut self,
        mut doc: Document,
        flushed_revocations: &HashSet<Uuid>,
        mark_persisted: bool,
        force_revoke_all_previews: bool,
    ) {
        let prev_previews_allowed = self.previews_allowed();
        let prev_devices: HashMap<Uuid, (String, Option<String>)> =
            self.doc.devices.iter().map(|d| (d.id, (d.token_hash.clone(), d.origin.clone()))).collect();
        let active_tokens: Vec<Uuid> = self.tokens.keys().copied().collect();
        // A request can touch the live registry while a previous snapshot is being written.
        doc.merge_activity(&self.doc);
        // Any non-sync doc replacement invalidates the cached disk digest so a concurrent
        // revert to an older file content is never mistaken for unchanged.
        self.disk_digest = None;
        if mark_persisted {
            self.persisted = true;
            if !flushed_revocations.is_empty() {
                self.pending_revocations.retain(|id, _| !flushed_revocations.contains(id));
            }
            if self.pending_revocations.is_empty() {
                self.revocation_locked = false;
            }
        }
        if !self.pending_revocations.is_empty() {
            doc.devices.retain(|d| !self.pending_revocations.contains_key(&d.id));
        }
        doc.invitations.clear();
        self.doc = doc;
        for (id, (token_hash, origin)) in prev_devices {
            let kept = self
                .doc
                .devices
                .iter()
                .any(|d| d.id == id && d.token_hash == token_hash && d.origin == origin && d.live());
            if !kept {
                self.drop_principal(id);
                self.pending_preview_revocations.insert(id);
            }
        }
        for id in active_tokens {
            let kept = self.doc.devices.iter().any(|d| d.id == id && d.live());
            if !kept {
                self.drop_principal(id);
                self.pending_preview_revocations.insert(id);
            }
        }
        if force_revoke_all_previews || (prev_previews_allowed && !self.previews_allowed()) {
            self.request_revoke_all_previews();
        }
    }
    fn apply_disk_sync(&mut self, doc: Document, digest: Option<[u8; 32]>, persisted: bool) {
        self.persisted = persisted;
        self.apply_persisted_doc(doc, &HashSet::new(), false, false);
        self.disk_digest = digest;
    }
    #[cfg(test)]
    fn mutate_persisted<R>(&mut self, update: impl FnOnce(&mut Document) -> R) -> Result<R, Fail> {
        let _lock = lock_registry_file(&self.file)?;
        let mut doc = match Self::read_disk(&self.file)? {
            Some(disk) => disk,
            None => self.doc.clone(),
        };
        doc.merge_activity(&self.doc);
        if !self.pending_revocations.is_empty() {
            doc.devices.retain(|d| !self.pending_revocations.contains_key(&d.id));
        }
        let result = update(&mut doc);
        persist_doc(&self.file, &doc)?;
        self.doc = doc;
        self.persisted = true;
        self.disk_digest = None;
        self.pending_revocations.clear();
        self.revocation_locked = false;
        Ok(result)
    }
    fn drop_principal(&mut self, id: Uuid) {
        if let Some((_, token)) = self.tokens.remove(&id) {
            token.cancel();
        }
        self.written.remove(&id);
    }
    /// Cancels all tunnel device principals without affecting verified direct HTTPS devices.
    pub fn drop_tunnel_principals(&mut self) {
        let ids: Vec<Uuid> = self.tokens.iter().filter(|(_, (is_tunnel, _))| *is_tunnel).map(|(id, _)| *id).collect();
        for id in ids {
            self.drop_principal(id);
        }
    }
    /// Cancels all device principals (both tunnel and direct HTTPS) on server shutdown.
    pub fn drop_all_principals(&mut self) {
        for (_, (_, token)) in self.tokens.drain() {
            token.cancel();
        }
        self.written.clear();
    }
    pub fn prune(&mut self) {
        let mut expired = Vec::new();
        self.doc.devices.retain(|d| {
            if d.live() {
                true
            } else {
                expired.push(d.id);
                false
            }
        });
        for id in expired {
            self.drop_principal(id);
            self.pending_preview_revocations.insert(id);
        }
    }
    fn match_token(&mut self, token: &str, origin: Option<&str>, tunnel_active: bool) -> Option<(Uuid, bool, bool)> {
        if self.disabled_by_admin || self.revocation_locked || token.len() != 43 {
            return None;
        }
        match origin {
            None if !(tunnel_active || self.ingress) => return None,
            Some(origin) if !self.origins.iter().any(|o| o == origin) || !direct_origin(origin) => return None,
            _ => {}
        }
        let hashed = hex(&hash(token));
        let d = self.doc.devices.iter_mut().find(|d| {
            bool::from(d.token_hash.as_bytes().ct_eq(hashed.as_bytes())) && d.origin.as_deref() == origin && d.live()
        })?;
        let id = d.id;
        let is_tunnel = d.origin.is_none();
        d.last_seen_at = crate::now();
        let needs_persist = self.written.get(&id).is_none_or(|t| t.elapsed() >= TOUCH_INTERVAL);
        Some((id, is_tunnel, needs_persist))
    }
    fn principal_token(&mut self, id: Uuid, is_tunnel: bool) -> CancellationToken {
        let entry = self.tokens.entry(id).or_insert_with(|| (is_tunnel, CancellationToken::new()));
        if entry.1.is_cancelled() {
            *entry = (is_tunnel, CancellationToken::new());
        }
        entry.1.clone()
    }
    #[cfg(test)]
    pub fn authenticate(
        &mut self,
        token: &str,
        origin: Option<&str>,
        tunnel_active: bool,
    ) -> Option<(Uuid, CancellationToken)> {
        let (id, is_tunnel, needs_persist) = self.match_token(token, origin, tunnel_active)?;
        if needs_persist {
            let hashed = hex(&hash(token));
            let still_present = self
                .mutate_persisted(|doc| {
                    doc.devices.iter().any(|d| {
                        d.id == id
                            && bool::from(d.token_hash.as_bytes().ct_eq(hashed.as_bytes()))
                            && d.origin.as_deref() == origin
                            && d.live()
                    })
                })
                .ok()?;
            if !still_present {
                self.drop_principal(id);
                return None;
            }
            self.written.insert(id, Instant::now());
        }
        Some((id, self.principal_token(id, is_tunnel)))
    }
    pub fn is_server_device(&self, id: Uuid) -> bool {
        self.doc.devices.iter().any(|d| d.id == id && (d.server || d.name.starts_with("CodeNomad ·")))
    }

    fn issue_with_base(&mut self, origin: Option<String>, base: &str) -> Result<Value, Fail> {
        let code = URL_SAFE_NO_PAD.encode(entropy::<24>()?);
        let fragment = match (&origin, &self.pairing_pin) {
            (Some(origin), Some((pin, origins))) if origins.contains(origin) => {
                format!("{code}{}{pin}", codenomad_tls_pin::PAIRING_PIN_SEPARATOR)
            }
            _ => code.clone(),
        };
        let expires_at =
            (Utc::now() + chrono::Duration::minutes(5)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let id = Uuid::new_v4();
        self.pairing =
            Some(Pairing { hash: hash(&code), until: Instant::now() + Duration::from_secs(300), origin, id: Some(id) });
        let mut reply = pairing_link(base, &fragment, expires_at);
        reply["id"] = json!(id);
        Ok(reply)
    }
    fn prepare_exchange(
        &mut self,
        code: &str,
        name: String,
        origin: Option<&str>,
        tunnel_active: bool,
        server: bool,
    ) -> Result<Result<PreparedDevice, &'static str>, Fail> {
        // Administrator policy or a pending revocation write: pairing is unavailable, not a bad code.
        if self.disabled_by_admin || self.revocation_locked {
            return Err("pairing unavailable".into());
        }
        match origin {
            None if !(tunnel_active || self.ingress) => return Ok(Err("channel not active")),
            Some(origin) if !self.origins.iter().any(|o| o == origin) || !direct_origin(origin) => {
                return Ok(Err("channel not active"));
            }
            _ => {}
        }
        let hashed = hash(code);
        let refusal = match &self.pairing {
            Some(p) if !bool::from(p.hash.ct_eq(&hashed)) => Some("code mismatch"),
            Some(p) if p.origin.as_deref() != origin => Some("other channel"),
            Some(p) if p.until <= Instant::now() => Some("expired"),
            Some(_) => None,
            None => Some("no pending link"),
        };
        let invitation_lookup = match refusal {
            None => {
                self.pairing = None;
                None
            }
            // An unrecognized invitation code is indistinguishable from a failed link.
            Some(reason) if origin.is_none() && valid_code_format(code) => Some((hex(&hashed), reason)),
            Some(reason) => return Ok(Err(reason)),
        };
        self.prune();
        let (device, token) = make_device(name, origin, server, None)?;
        Ok(Ok(PreparedDevice { device, token, invitation_lookup }))
    }

    #[cfg(test)]
    fn exchange(
        &mut self,
        code: &str,
        name: String,
        origin: Option<&str>,
        tunnel_active: bool,
        server: bool,
    ) -> Result<Option<(Value, String, Option<Uuid>)>, Fail> {
        let Ok(prepared) = self.prepare_exchange(code, name, origin, tunnel_active, server)? else {
            return Ok(None);
        };
        let token = prepared.token.clone();
        let (public, evicted) = self.mutate_persisted(|doc| register_device(doc, prepared))??;
        if let Some(id) = evicted {
            self.drop_principal(id);
        }
        Ok(Some((public, token, evicted)))
    }
    fn failure(&mut self) -> Option<u64> {
        let now = Instant::now();
        if now >= self.reset {
            self.failures = 0;
            self.reset = now + Duration::from_secs(60);
        }
        self.failures = self.failures.saturating_add(1);
        (self.failures > 10).then(|| self.reset.saturating_duration_since(now).as_millis().div_ceil(1000).max(1) as u64)
    }
}

fn make_device(
    name: String,
    origin: Option<&str>,
    server: bool,
    approved_by: Option<String>,
) -> Result<(Device, String), Fail> {
    let token = URL_SAFE_NO_PAD.encode(entropy::<32>()?);
    let now = crate::now();
    let visible: String = name.chars().filter(|c| !c.is_ascii_control()).collect();
    let name = String::from_utf16_lossy(&visible.trim().encode_utf16().take(80).collect::<Vec<_>>());
    let d = Device {
        id: Uuid::new_v4(),
        name: if name.is_empty() { "Device".into() } else { name },
        token_hash: hex(&hash(&token)),
        created_at: now.clone(),
        last_seen_at: now,
        origin: origin.map(str::to_owned),
        push_epoch: None,
        server,
        approved_by,
        invitation: None,
    };
    Ok((d, token))
}

fn register_device(doc: &mut Document, prepared: PreparedDevice) -> Result<(Value, Option<Uuid>), &'static str> {
    let PreparedDevice { mut device, invitation_lookup, .. } = prepared;
    doc.devices.retain(Device::live);
    if let Some((hashed, mut refusal)) = invitation_lookup {
        let invite = doc.invitations.iter_mut().find(|invite| {
            if !invite.matches_hash(&hashed) {
                return false;
            }
            if let Some(reason) = invite.unusable_reason() {
                refusal = reason;
                return false;
            }
            true
        });
        let invite = invite.ok_or(refusal)?;
        if doc.devices.len() >= MAX_DEVICES {
            return Err(INVITATION_FULL);
        }
        device.invitation = Some(invite.consume());
    }
    let public = device.public();
    let evicted = doc.add_device(device);
    Ok((public, evicted))
}

fn lock_registry_file(file: &Path) -> Result<fs::File, Fail> {
    if let Some(parent) = file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let lock_path = file.with_extension("json.lock");
    let mut opts = fs::OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock_file = opts.open(lock_path)?;
    lock_file.lock()?;
    Ok(lock_file)
}

fn persist_doc(file: &Path, doc: &Document) -> Result<(), Fail> {
    persist_doc_with(file, doc, |temporary, target| fs::rename(temporary, target))
}

fn persist_doc_with(
    file: &Path,
    doc: &Document,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), Fail> {
    let mut bytes = serde_json::to_vec_pretty(doc)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REGISTRY_BYTES {
        return Err("Device registry exceeds limit".into());
    }
    Ok(super::tls::write_private_with(file, &bytes, publish)?)
}

async fn mutate_persisted_async<R, F>(
    devices: &Arc<Lock<Devices>>,
    update: F,
) -> Result<Result<R, &'static str>, String>
where
    R: Send + 'static,
    F: FnOnce(&mut Document) -> Result<R, &'static str> + Send + 'static,
{
    access_persisted_async(devices, true, |file, doc| match update(doc) {
        Ok(result) => {
            persist_doc(file, doc).map_err(|e| e.to_string())?;
            Ok(Ok((result, true)))
        }
        Err(reason) => Ok(Err(reason)),
    })
    .await
}

/// Serializes registry access across backends and offloads the blocking file lock and disk I/O
/// inside a detached task. Caller cancellation cannot release the gate before publication.
async fn access_persisted_async<R, E, F>(
    devices: &Arc<Lock<Devices>>,
    allow_missing: bool,
    update: F,
) -> Result<Result<R, E>, String>
where
    R: Send + 'static,
    E: Send + 'static,
    F: FnOnce(&Path, &mut Document) -> Result<Result<(R, bool), E>, String> + Send + 'static,
{
    let devices = devices.clone();
    tokio::spawn(async move {
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        let (file, fallback, persisted, pending_ids) = {
            let d = devices.lock().unwrap();
            (d.file.clone(), d.doc.clone(), d.persisted, d.pending_revocations.keys().copied().collect::<HashSet<_>>())
        };
        let pending_for_task = pending_ids.clone();
        let live = devices.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<Result<(Option<(Document, bool)>, R), E>, String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let mut doc = match Devices::read_disk(&file).map_err(|e| e.to_string())? {
                    Some(disk) => disk,
                    None if !allow_missing => return Err("Missing device registry".into()),
                    None if persisted => Document { version: 1, route: fallback.route, ..Default::default() },
                    None => fallback,
                };
                let disk_previews_disabled = doc.previews == Some(false);
                doc.merge_activity(&live.lock().unwrap().doc);
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                let (result, written) = match update(&file, &mut doc)? {
                    Ok(result) => result,
                    Err(reason) => return Ok(Err(reason)),
                };
                let force_revoke = disk_previews_disabled && doc.previews != Some(false);
                Ok(Ok((written.then_some((doc, force_revoke)), result)))
            })();
            (io, res)
        })
        .await
        .map_err(|e| format!("Device registry task failed: {e}"))?;
        let (saved, result) = match outcome? {
            Ok(saved) => saved,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Some((doc, force_revoke)) = saved {
            let mut d = devices.lock().unwrap();
            d.apply_persisted_doc(doc, &pending_ids, true, force_revoke);
        }
        drop(io);
        Ok(Ok(result))
    })
    .await
    .map_err(|e| format!("Device registry task failed: {e}"))?
}

pub async fn set_starts_on_launch_async(devices: &Arc<Lock<Devices>>, enabled: bool) -> Result<(), String> {
    let devices = devices.clone();
    tokio::spawn(async move {
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        let (file, fallback, persisted, starts_on_launch, pending_ids) = {
            let d = devices.lock().unwrap();
            (
                d.file.clone(),
                d.doc.clone(),
                d.persisted,
                d.starts_on_launch(),
                d.pending_revocations.keys().copied().collect::<HashSet<_>>(),
            )
        };
        let pending_for_task = pending_ids.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<Option<(Document, bool, bool)>, String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let disk = Devices::read_disk(&file).map_err(|e| e.to_string())?;
                if !enabled && disk.is_none() && !persisted && !starts_on_launch {
                    return Ok(None);
                }
                let deleted = disk.is_none() && persisted;
                if !enabled && deleted {
                    return Ok(Some((
                        Document { version: 1, route: fallback.route, ..Default::default() },
                        false,
                        false,
                    )));
                }
                let mut doc = match disk {
                    Some(disk) => disk,
                    None if deleted => Document { version: 1, route: fallback.route, ..Default::default() },
                    None => fallback,
                };
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                if enabled && !deleted && doc.enabled == Some(true) && persisted && pending_for_task.is_empty() {
                    return Ok(Some((doc, false, true)));
                }
                doc.enabled = Some(enabled);
                persist_doc(&file, &doc).map_err(|e| e.to_string())?;
                Ok(Some((doc, true, true)))
            })();
            (io, res)
        })
        .await
        .map_err(|e| format!("Device registry task failed: {e}"))?;
        let outcome = outcome?;
        if let Some((doc, wrote, next_persisted)) = outcome {
            let mut d = devices.lock().unwrap();
            if !next_persisted {
                d.persisted = false;
            }
            d.apply_persisted_doc(doc, &pending_ids, wrote, false);
        }
        drop(io);
        Ok(())
    })
    .await
    .map_err(|e| format!("Device registry task failed: {e}"))?
}

/// The stable tunnel route, persisted on first use so hosts that never enable Remote Control write nothing.
pub async fn route_async(devices: &Arc<Lock<Devices>>) -> Result<String, String> {
    {
        let d = devices.lock().unwrap();
        if d.persisted {
            return Ok(d.doc.route.clone());
        }
    }
    Ok(mutate_persisted_async(devices, |doc| Ok(doc.route.clone())).await??)
}

pub async fn authenticate_async(
    devices: &Arc<Lock<Devices>>,
    token: &str,
    origin: Option<&str>,
    tunnel_active: bool,
) -> Option<(Uuid, CancellationToken)> {
    let (id, is_tunnel) = {
        let mut d = devices.lock().unwrap();
        let (id, is_tunnel, needs_persist) = d.match_token(token, origin, tunnel_active)?;
        if !needs_persist {
            return Some((id, d.principal_token(id, is_tunnel)));
        }
        (id, is_tunnel)
    };
    let hashed = hex(&hash(token));
    let expected_origin = origin.map(str::to_owned);
    let devices = devices.clone();
    tokio::spawn(async move {
        let matches = |d: &Device| {
            d.id == id
                && bool::from(d.token_hash.as_bytes().ct_eq(hashed.as_bytes()))
                && d.origin == expected_origin
                && d.live()
        };
        let gate = devices.lock().unwrap().persist_gate.clone();
        let io = gate.lock_owned().await;
        // Re-check `written` under `persist_gate` to collapse concurrent touches into one write.
        let (file, fallback, persisted, pending_ids) = {
            let mut d = devices.lock().unwrap();
            if d.disabled_by_admin || d.revocation_locked || !d.doc.devices.iter().any(&matches) {
                d.drop_principal(id);
                return None;
            }
            if d.written.get(&id).is_some_and(|t| t.elapsed() < TOUCH_INTERVAL) {
                return Some((id, d.principal_token(id, is_tunnel)));
            }
            (d.file.clone(), d.doc.clone(), d.persisted, d.pending_revocations.keys().copied().collect::<HashSet<_>>())
        };
        let pending_for_task = pending_ids.clone();
        let live = devices.clone();
        let hashed_for_task = hashed.clone();
        let origin_for_task = expected_origin.clone();
        let (io, outcome) = tokio::task::spawn_blocking(move || {
            let res = (|| -> Result<(Document, bool, bool), String> {
                let _lock = lock_registry_file(&file).map_err(|e| e.to_string())?;
                let mut doc = match Devices::read_disk(&file).map_err(|e| e.to_string())? {
                    Some(disk) => disk,
                    None if persisted => {
                        return Ok((
                            Document { version: 1, route: fallback.route, ..Default::default() },
                            false,
                            false,
                        ));
                    }
                    None => fallback,
                };
                doc.merge_activity(&live.lock().unwrap().doc);
                if !pending_for_task.is_empty() {
                    doc.devices.retain(|d| !pending_for_task.contains(&d.id));
                }
                let still_present = doc.devices.iter().any(|d| {
                    d.id == id
                        && bool::from(d.token_hash.as_bytes().ct_eq(hashed_for_task.as_bytes()))
                        && d.origin == origin_for_task
                        && d.live()
                });
                persist_doc(&file, &doc).map_err(|e| e.to_string())?;
                Ok((doc, still_present, true))
            })();
            (io, res)
        })
        .await
        .ok()?;
        let (doc, still_present, wrote) = outcome.ok()?;
        let mut d = devices.lock().unwrap();
        if !wrote {
            d.persisted = false;
        }
        d.apply_persisted_doc(doc, &pending_ids, wrote, false);
        drop(io);
        if !still_present || d.disabled_by_admin || d.revocation_locked || !d.doc.devices.iter().any(&matches) {
            d.drop_principal(id);
            return None;
        }
        d.written.insert(id, Instant::now());
        Some((id, d.principal_token(id, is_tunnel)))
    })
    .await
    .ok()?
}

async fn exchange_async(
    app: &Shared,
    devices: &Arc<Lock<Devices>>,
    code: &str,
    name: String,
    origin: Option<&str>,
    tunnel_active: bool,
    server: bool,
) -> Result<Result<(Value, String), &'static str>, String> {
    let (prepared, permit) = {
        let mut d = devices.lock().unwrap();
        let prepared = match d.prepare_exchange(code, name, origin, tunnel_active, server).map_err(|e| e.to_string())? {
            Ok(prepared) => prepared,
            Err(reason) => return Ok(Err(reason)),
        };
        let permit = if prepared.invitation_lookup.is_some() {
            match d.invitation_lookups.clone().try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(_) => return Ok(Err(PAIRING_RATE_LIMITED)),
            }
        } else {
            None
        };
        (prepared, permit)
    };
    let app = app.clone();
    let devices = devices.clone();
    tokio::spawn(async move {
        // A dropped request leaves its registry work running; the work owns the slot.
        let _permit = permit;
        let (public, token, evicted) = match mutate_persisted_async(&devices, move |doc| {
            let token = prepared.token.clone();
            let (public, evicted) = register_device(doc, prepared)?;
            Ok((public, token, evicted))
        })
        .await?
        {
            Ok(paired) => paired,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Some(id) = evicted {
            devices.lock().unwrap().drop_principal(id);
            app.previews.revoke_device(id);
        }
        approval::changed(&app);
        Ok(Ok((public, token)))
    })
    .await
    .map_err(|e| format!("Device pairing task failed: {e}"))?
}

pub async fn set_previews(State(app): State<Shared>, body: Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<Value>(&body) else {
        return crate::error(Status::BAD_REQUEST, "Invalid previews setting").into_response();
    };
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return crate::error(Status::BAD_REQUEST, "Invalid previews setting").into_response();
    };
    let Some(devices) = app.devices.clone() else { return crate::unavailable() };
    let app_task = app.clone();
    let saved = tokio::spawn(async move {
        mutate_persisted_async(&devices, move |doc| {
            doc.previews = (!enabled).then_some(false);
            Ok(())
        })
        .await??;
        flush_preview_revocations(&app_task, &devices).await;
        Ok::<(), String>(())
    })
    .await
    .is_ok_and(|res| res.is_ok());
    if !saved {
        return crate::error(Status::SERVICE_UNAVAILABLE, "Preview policy could not be saved").into_response();
    }
    Json(app.remote_control.status(&app, true)).into_response()
}
fn reply(status: Status, message: &str) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Direct {
    origin: String,
}
pub async fn issue(State(app): State<Shared>, body: Bytes) -> Response {
    let Some(devices) = &app.devices else { return crate::unavailable() };
    let tunnel_url = app.remote_control.tunnel_url();
    let mut d = devices.lock().unwrap();
    if d.disabled_by_admin {
        return (
            Status::FORBIDDEN,
            Json(json!({"error": crate::remote_control::REMOTE_CONTROL_DISABLED, "code": "remote_control_disabled"})),
        )
            .into_response();
    }
    let input = if body.is_empty() { Ok(None) } else { serde_json::from_slice::<Option<Direct>>(&body) };
    let (origin, base) = match input {
        Ok(None) => {
            if let Some(url) = tunnel_url {
                (None, url)
            } else if d.ingress {
                (None, d.origin.clone())
            } else {
                return reply(Status::CONFLICT, "Remote Control is not connected");
            }
        }
        Ok(Some(body)) if body.origin.is_empty() || body.origin.encode_utf16().count() > 2048 => {
            return reply(Status::BAD_REQUEST, "Invalid direct pairing body");
        }
        Ok(Some(body)) if !d.ingress && d.origins.contains(&body.origin) && direct_origin(&body.origin) => {
            let base = body.origin.clone();
            (Some(body.origin), base)
        }
        Ok(Some(_)) => return reply(Status::CONFLICT, "This origin cannot pair devices"),
        Err(_) => return reply(Status::BAD_REQUEST, "Invalid direct pairing body"),
    };
    match d.issue_with_base(origin, &base) {
        Ok(value) => Json(value).into_response(),
        Err(_) => reply(Status::SERVICE_UNAVAILABLE, "Pairing unavailable"),
    }
}
/// `GET /api/remote-control/status`: live state and, for local management, origins and pairing IDs.
pub async fn status(State(app): State<Shared>, channel: Option<Extension<Channel>>) -> Json<Value> {
    if channel.is_none() {
        sync_from_disk(&app, SyncMode::LocalRead).await;
    }
    Json(app.remote_control.status(&app, channel.is_none()))
}
pub async fn list(State(app): State<Shared>) -> Response {
    let Some(d) = &app.devices else { return crate::unavailable() };
    sync_from_disk(&app, SyncMode::LocalRead).await;
    let d = d.lock().unwrap();
    let mut devices: Vec<Value> = d.doc.devices.iter().filter(|d| d.live()).map(Device::public).collect();
    devices.extend(d.pending_revocations.values().cloned());
    Json(json!({"devices": devices})).into_response()
}
pub async fn revoke(State(app): State<Shared>, RoutePath(raw_id): RoutePath<String>) -> Response {
    let Ok(id) = Uuid::parse_str(&raw_id) else {
        return reply(Status::BAD_REQUEST, "Invalid device id");
    };
    let Some(devices) = app.devices.clone() else { return crate::unavailable() };
    {
        let mut d = devices.lock().unwrap();
        let mut doc = d.doc.clone();
        let removed = doc.devices.iter().find(|x| x.id == id).cloned();
        doc.devices.retain(|x| x.id != id);
        d.drop_principal(id);
        if let Some(device) = removed {
            let mut pending = device.public();
            pending["revocationPending"] = json!(true);
            d.pending_revocations.insert(id, pending);
        } else if !d.pending_revocations.contains_key(&id) {
            return reply(Status::NOT_FOUND, "Remote device not found");
        }
        // Refuse the old token immediately even if durable revocation fails.
        d.doc = doc;
    }
    // Cut off any live remote preview streams owned by this device immediately before disk I/O.
    app.previews.revoke_device(id);
    let app_task = app.clone();
    let persisted = tokio::spawn(async move {
        let ok = mutate_persisted_async(&devices, move |disk| {
            disk.devices.retain(|x| x.id != id);
            Ok(())
        })
        .await
        .is_ok_and(|result| result.is_ok());
        if ok {
            approval::changed(&app_task);
        } else {
            {
                let mut d = devices.lock().unwrap();
                d.revocation_locked = true;
                // Drain all active principals rather than leaving cancelled tokens in the map.
                d.drop_all_principals();
            }
            app_task.previews.revoke_devices();
        }
        ok
    })
    .await
    .unwrap_or(false);
    if !persisted {
        return reply(Status::SERVICE_UNAVAILABLE, "Revocation persistence unavailable");
    }
    crate::settings::forget_device_tabs(&app, id);
    Status::NO_CONTENT.into_response()
}
pub async fn exchange(State(app): State<Shared>, Extension(channel): Extension<Channel>, req: Request) -> Response {
    let server = req.uri().path().ends_with("/server-pair");
    let agent = req.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await else {
        return reply(Status::PAYLOAD_TOO_LARGE, "Request body is too large");
    };
    let parsed_json = serde_json::from_slice::<Value>(&bytes);
    let invalid_json = parsed_json.is_err();
    let value = parsed_json.unwrap_or(Value::Null);
    let code = value["code"].as_str().filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256);
    let valid_code = code.is_some_and(valid_code_format);
    let hostname =
        value["hostName"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.encode_utf16().count() <= 255);
    let valid_server =
        !invalid_json && valid_code && hostname.is_some() && value.as_object().is_some_and(|o| o.len() == 2);
    let tunnel_active = app.remote_control.is_tunnel_active();
    let devices = app.devices.as_ref().unwrap();
    let code = code.filter(|_| !invalid_json && (!server || valid_server));
    let reason = if let Some(code) = code {
        if server && let Some(response) = approval::exchange_saved_grant(&app, &channel, code).await {
            return response;
        }
        let name = if server { format!("CodeNomad · {}", hostname.unwrap()) } else { device_name(&agent) };
        match exchange_async(
            &app,
            devices,
            code,
            name,
            (!channel.ingress).then_some(&channel.origin),
            tunnel_active,
            server,
        )
        .await
        {
            Ok(Ok((device, token))) => {
                let no_store = (header::CACHE_CONTROL, "no-store".to_owned());
                if server {
                    return ([no_store], Json(json!({"device": device, "credential": token}))).into_response();
                }
                let cookie = device_cookie(&token);
                return ([no_store, (header::SET_COOKIE, cookie)], Json(json!({"device": device}))).into_response();
            }
            Ok(Err(INVITATION_FULL)) => {
                return (
                    Status::CONFLICT,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({"error":INVITATION_FULL, "code":"invitation_full"})),
                )
                    .into_response();
            }
            Ok(Err(reason)) => reason,
            Err(_) => {
                return (
                    [(header::CACHE_CONTROL, "no-store")],
                    reply(Status::SERVICE_UNAVAILABLE, "Pairing unavailable"),
                )
                    .into_response();
            }
        }
    } else {
        INVALID_CODE_FORMAT
    };
    let rate_limit = devices.lock().unwrap().failure().or((reason == PAIRING_RATE_LIMITED).then_some(1));
    let mut failure = if let Some(seconds) = rate_limit {
        (
            Status::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, seconds.to_string())],
            Json(json!({"error":PAIRING_RATE_LIMITED})),
        )
            .into_response()
    } else {
        let (status, message) = if server && !valid_server {
            (Status::BAD_REQUEST, "Invalid server pairing body")
        } else if invalid_json {
            (Status::BAD_REQUEST, "Invalid pairing body")
        } else {
            (Status::UNAUTHORIZED, INVALID)
        };
        if !invalid_json && (!valid_code || status == Status::UNAUTHORIZED) {
            log_pairing_refusal(&channel, if valid_code { reason } else { INVALID_CODE_FORMAT });
        }
        reply(status, message)
    };
    if server {
        failure.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    failure
}
fn log_pairing_refusal(channel: &Channel, reason: &'static str) {
    let channel = if channel.ingress { "tunnel" } else { &channel.origin };
    crate::host::log_file::info("remote-control", &format!("Pairing refused: channel={channel} reason={reason}"));
}
fn device_cookie(token: &str) -> String {
    format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000")
}
fn device_name(agent: &str) -> String {
    let os = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("Macintosh", "macOS"),
        ("Linux", "Linux"),
    ]
    .into_iter()
    .find(|(s, _)| agent.contains(s))
    .map_or("Device", |(_, n)| n);
    if agent.starts_with("CodeNomad (") {
        return format!("{os} · CodeNomad");
    }
    let browser = [("Edg/", "Edge"), ("Firefox/", "Firefox"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]
        .into_iter()
        .find(|(s, _)| agent.contains(s))
        .map_or("Browser", |(_, n)| n);
    format!("{os} · {browser}")
}
pub async fn page() -> Response {
    pairing_page(Html(include_str!(concat!(env!("OUT_DIR"), "/remote-pair.html"))).into_response())
}
pub(super) fn pairing_page(mut response: Response) -> Response {
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        response.headers_mut().insert(name, axum::http::HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    mod regression;

    #[tokio::test]
    async fn regression_devices_direct_link_expires_before_the_next_sweep() {
        let dir = crate::shared::test_dir("direct-link-expiry");
        let origin = "https://devices.example.test";
        let devices = open_for_test(&dir, origin.into(), vec![origin.into()]);
        let app = test_app(&dir, devices.clone());
        let link = devices.lock().unwrap().issue_with_base(Some(origin.into()), origin).unwrap();
        let active = status(State(app.clone()), None).await.0;
        assert!(link["id"].is_string() && active["directPairingId"] == link["id"]);
        devices.lock().unwrap().pairing.as_mut().unwrap().until = Instant::now();
        let expired = status(State(app), None).await.0;
        assert_eq!(expired.get("directPairingId"), Some(&Value::Null));
        assert!(expired.get("tunnelPairingId").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn diagnostic_read_after_external_write() {
        let dir = crate::shared::test_dir("registry-read");
        let origin = "https://devices.example.test";
        let open = || open_for_test(&dir, origin.into(), vec![origin.into()]);
        let counter = test_app(&dir, open());
        let rows = test_app(&dir, open());
        let writer = open();
        let file = writer.lock().unwrap().file.clone();
        let now = Utc::now().to_rfc3339();
        writer
            .lock()
            .unwrap()
            .mutate_persisted(|doc| {
                doc.devices.push(Device {
                    id: Uuid::new_v4(),
                    name: "Fixture".into(),
                    token_hash: "0".repeat(64),
                    created_at: now.clone(),
                    last_seen_at: now,
                    origin: Some(origin.into()),
                    server: false,
                    approved_by: None,
                    invitation: None,
                    push_epoch: None,
                });
            })
            .unwrap();
        let disk = fs::read(&file).unwrap();
        assert_eq!(Devices::read_disk(&file).unwrap().unwrap().devices.len(), 1);
        async fn read(counter: &Shared, rows: &Shared) -> (u64, usize) {
            let count = status(State(counter.clone()), None).await.0["pairedDevices"].as_u64().unwrap();
            let response = list(State(rows.clone())).await;
            let bytes = axum::body::to_bytes(response.into_body(), 32768).await.unwrap();
            (count, serde_json::from_slice::<Value>(&bytes).unwrap()["devices"].as_array().unwrap().len())
        }
        let before = read(&counter, &rows).await;
        sync_from_disk(&counter, SyncMode::Sweep).await;
        sync_from_disk(&rows, SyncMode::Sweep).await;
        let after = read(&counter, &rows).await;
        assert_eq!(fs::read(&file).unwrap(), disk);
        assert_eq!(after, (1, 1));
        assert_eq!(before, after, "same file, independent status/list readers, before vs after sync");

        fs::write(&file, b"{").unwrap();
        assert_eq!(read(&counter, &rows).await, (1, 1), "keep the last readable inventory");
        let gate = counter.devices.as_ref().unwrap().lock().unwrap().persist_gate.clone();
        let held = gate.lock().await;
        assert!(futures_util::poll!(Box::pin(sync_from_disk(&counter, SyncMode::Sweep))).is_ready());
        let mut pending = Box::pin(read(&counter, &rows));
        assert!(futures_util::poll!(pending.as_mut()).is_pending());
        fs::remove_file(&file).unwrap();
        drop(held);
        assert_eq!(pending.await, (0, 0), "read the deletion after the writer releases the gate");
        fs::write(&file, disk).unwrap();
        assert_eq!(read(&counter, &rows).await, (1, 1), "same bytes restored after deletion");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pairing_evicts_the_oldest_existing_device_even_when_all_are_recent() {
        let make_device = |seconds_ago| {
            let timestamp = (Utc::now() - chrono::Duration::seconds(seconds_ago)).to_rfc3339();
            Device {
                id: Uuid::new_v4(),
                name: "Fixture".into(),
                token_hash: String::new(),
                created_at: timestamp.clone(),
                last_seen_at: timestamp,
                origin: None,
                push_epoch: None,
                server: false,
                approved_by: None,
                invitation: None,
            }
        };
        let mut doc = Document { devices: (1..=32).map(make_device).collect(), ..Default::default() };
        let newest = doc.devices[0].id;
        let oldest = doc.devices.last().unwrap().id;
        let pairing = make_device(60);
        let pairing_id = pairing.id;
        assert_eq!(doc.add_device(pairing), Some(oldest));
        assert_eq!(doc.devices[0].id, newest);
        assert_eq!(doc.devices.last().unwrap().id, pairing_id);
    }

    #[test]
    fn expired_and_wrong_channel_codes_never_persist() {
        let doc = Document { version: 1, route: "test".into(), ..Default::default() };
        let mut devices = Devices::new(
            "not-used".into(),
            doc,
            false,
            "https://localhost:1234".into(),
            vec!["https://localhost:1234".into()],
            true,
            false,
        );
        let until = Instant::now() - Duration::from_secs(1);
        devices.pairing = Some(Pairing { hash: hash("fixture"), until, origin: None, id: None });
        assert!(matches!(devices.prepare_exchange("fixture", "Device".into(), None, true, false), Ok(Err("expired"))));
        devices.pairing.as_mut().unwrap().until = Instant::now() + Duration::from_secs(1);
        assert!(matches!(
            devices.prepare_exchange("fixture", "Device".into(), Some("https://other.invalid"), true, false),
            Ok(Err("channel not active"))
        ));
        assert!(devices.doc.devices.is_empty());
        assert!(devices.pairing.is_some());
        // Administrator policy or a pending revocation fails the exchange (the handler answers
        // 503) instead of reporting an invalid code, and keeps the pending link.
        devices.revocation_locked = true;
        assert!(devices.exchange("fixture", "Device".into(), None, true, false).is_err());
        devices.revocation_locked = false;
        devices.disabled_by_admin = true;
        assert!(devices.exchange("fixture", "Device".into(), None, true, false).is_err());
        assert!(devices.pairing.is_some());
    }

    #[test]
    fn server_paired_device_persists_server_flag_distinct_from_browser() {
        let dir = std::env::temp_dir().join(format!("cn-devices-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("remote-control.json");
        let doc = Document { version: 1, route: "test".into(), ..Default::default() };
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut devices = Devices::new(
            path.clone(),
            doc,
            false,
            "https://localhost:1234".into(),
            vec!["https://localhost:1234".into()],
            true,
            false,
        );

        devices.pairing = Some(Pairing {
            hash: hash("browser-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: None,
            id: None,
        });
        let (browser_pub, _, evicted) =
            devices.exchange("browser-code", "Browser".into(), None, true, false).unwrap().unwrap();
        assert_eq!(evicted, None);
        let browser_id = Uuid::parse_str(browser_pub["id"].as_str().unwrap()).unwrap();
        assert!(!devices.is_server_device(browser_id));

        devices.pairing = Some(Pairing {
            hash: hash("server-code"),
            until: Instant::now() + Duration::from_secs(60),
            origin: None,
            id: None,
        });
        let (server_pub, _, evicted) =
            devices.exchange("server-code", "Host".into(), None, true, true).unwrap().unwrap();
        assert_eq!(evicted, None);
        let server_id = Uuid::parse_str(server_pub["id"].as_str().unwrap()).unwrap();
        assert!(devices.is_server_device(server_id));

        let reloaded: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let reloaded_devices = Devices::new(
            path,
            reloaded,
            false,
            "https://localhost:1234".into(),
            vec!["https://localhost:1234".into()],
            true,
            false,
        );
        assert!(!reloaded_devices.is_server_device(browser_id));
        assert!(reloaded_devices.is_server_device(server_id));
        let _ = fs::remove_dir_all(&dir);
    }

    fn test_app(dir: &Path, devices: Arc<Lock<Devices>>) -> Shared {
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        Arc::new(crate::App::new(
            auth,
            0,
            dir.to_owned(),
            dir.to_owned(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
        ))
    }

    #[tokio::test]
    async fn invitation_lookup_overflow_does_not_wait_on_the_registry() {
        let dir = crate::shared::test_dir("invite-lookup-limit");
        let origin = "https://example.test";
        let devices = open_ingress_for_test(&dir, origin.into());
        let app = test_app(&dir, devices.clone());
        let link = invitations::create(&devices, origin, "Ada".into(), 7).await.unwrap();
        let url = reqwest::Url::parse(link["url"].as_str().unwrap()).unwrap();
        let (gate, lookups) = {
            let d = devices.lock().unwrap();
            (d.persist_gate.clone(), d.invitation_lookups.clone())
        };
        let held = gate.lock_owned().await;
        let attempt = |code: &str| {
            let channel = Channel {
                origin: origin.into(),
                origins: Arc::from(vec![origin.into()]),
                ingress: true,
                socket: CancellationToken::new(),
                principal: Default::default(),
            };
            let req = Request::post("/api/remote-control/pair")
                .body(axum::body::Body::from(json!({"code": code}).to_string()))
                .unwrap();
            exchange(State(app.clone()), Extension(channel), req)
        };
        let wrong = "A".repeat(32);
        for _ in 0..INVITATION_LOOKUP_LIMIT {
            let mut pending = Box::pin(attempt(&wrong));
            assert!(futures_util::poll!(pending.as_mut()).is_pending());
            // Cancel the requester while its detached lookup is waiting for the registry.
        }
        let response = tokio::time::timeout(Duration::from_secs(2), attempt(&wrong)).await.unwrap();
        assert_eq!(response.status(), Status::TOO_MANY_REQUESTS);
        assert!(response.headers().contains_key(header::RETRY_AFTER));

        drop(held);
        drop(
            tokio::time::timeout(Duration::from_secs(2), lookups.acquire_many(INVITATION_LOOKUP_LIMIT as u32))
                .await
                .unwrap()
                .unwrap(),
        );
        {
            let mut d = devices.lock().unwrap();
            for _ in 0..11 {
                d.failure();
            }
        }
        assert_eq!(attempt(url.fragment().unwrap()).await.status(), Status::OK);
        drop(app);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn revoking_and_evicting_devices_revokes_previews() {
        let dir = crate::shared::test_dir("devices-revoke-preview");
        let origin = "https://192.168.1.50:9898".to_owned();
        let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let app = test_app(&dir, devices);

        // 1. Explicit revocation increments the device's preview logout epoch.
        let revoked_id = {
            let mut d = app.devices.as_ref().unwrap().lock().unwrap();
            d.pairing = Some(Pairing {
                hash: hash("revoke-code"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
            let (pub_doc, _, _) =
                d.exchange("revoke-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
            Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap()
        };
        assert_eq!(app.previews.logout_epoch(revoked_id), 0);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/storage/state/ui", listener.local_addr().unwrap());
        let routes = crate::settings::routes()
            .layer(axum::Extension(crate::auth::remote::BrowserDevice(revoked_id)))
            .with_state(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let client = reqwest::Client::new();
        let tabs = json!({"os":"android","open":[{"path":"/project"}]});
        let response = client.patch(&url).json(&json!({"deviceTabs":{"mobile":tabs}})).send().await.unwrap();
        assert_eq!(response.status(), Status::OK);
        let own: Value = client.get(&url).send().await.unwrap().json().await.unwrap();
        assert_eq!(own["deviceTabs"]["mobile"]["deviceName"], "Phone");
        let state = || app.settings.owner(crate::settings::Kind::State, "ui");
        assert_eq!(state()["deviceTabs"][revoked_id.to_string()], tabs);
        let other = client.patch(&url).json(&json!({"deviceTabs":{"computer":tabs}})).send().await.unwrap();
        assert!(!other.status().is_success());
        server.abort();
        let resp = revoke(State(app.clone()), RoutePath(revoked_id.to_string())).await;
        assert_eq!(resp.status(), Status::NO_CONTENT);
        assert_eq!(state()["deviceTabs"], json!({}));
        assert_eq!(app.previews.logout_epoch(revoked_id), 1);

        // 2. At the 32-device cap, an in-memory touch keeps the oldest on disk paired.
        let recently_seen_id = Uuid::new_v4();
        let least_recent_id = Uuid::new_v4();
        let recently_seen_token = "a".repeat(43);
        {
            let mut d = app.devices.as_ref().unwrap().lock().unwrap();
            let base = Utc::now() - chrono::Duration::seconds(60);
            d.mutate_persisted(|doc| {
                doc.devices.clear();
                for i in 0..32usize {
                    let ts = (base + chrono::Duration::seconds(i as i64))
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    doc.devices.push(Device {
                        id: match i {
                            0 => recently_seen_id,
                            1 => least_recent_id,
                            _ => Uuid::new_v4(),
                        },
                        name: format!("Device {i}"),
                        token_hash: if i == 0 {
                            hex(&hash(&recently_seen_token))
                        } else {
                            hex(&hash(&format!("tok-{i}")))
                        },
                        created_at: ts.clone(),
                        last_seen_at: ts,
                        origin: Some(origin.clone()),
                        push_epoch: None,
                        server: false,
                        approved_by: None,
                        invitation: None,
                    });
                }
            })
            .unwrap();
            d.written.insert(recently_seen_id, Instant::now());
            d.pairing = Some(Pairing {
                hash: hash("evict-code"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
        }
        let registry = app.devices.as_ref().unwrap();
        let (id, principal) = authenticate_async(registry, &recently_seen_token, Some(&origin), false).await.unwrap();
        assert_eq!(id, recently_seen_id);
        assert_eq!(app.previews.logout_epoch(least_recent_id), 0);
        let channel = Channel {
            origin: origin.clone(),
            origins: Arc::from(vec![origin.clone()]),
            ingress: false,
            socket: CancellationToken::new(),
            principal: Arc::new(std::sync::Mutex::new(None)),
        };
        let req = Request::builder()
            .method(axum::http::Method::POST)
            .uri("/api/remote-control/pair")
            .header(header::USER_AGENT, "Chrome/")
            .body(axum::body::Body::from(r#"{"code":"evict-code"}"#))
            .unwrap();
        let exchanged = exchange(State(app.clone()), Extension(channel), req).await;
        assert_eq!(exchanged.status(), Status::OK);
        assert_eq!(app.previews.logout_epoch(least_recent_id), 1);
        assert_eq!(app.previews.logout_epoch(recently_seen_id), 0);
        assert!(!principal.is_cancelled());
        assert!(registry.lock().unwrap().is_paired(recently_seen_id, Some(&origin)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn device_registry_lock_does_not_block_reactor_and_preserves_concurrent_revocation() {
        let dir = crate::shared::test_dir("devices-nonblocking");
        let origin = "https://192.168.1.50:9898".to_owned();
        let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let (file, device_id, token) = {
            let mut d = devices.lock().unwrap();
            d.pairing = Some(Pairing {
                hash: hash("concurrent-code"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
            let (pub_doc, token, _) =
                d.exchange("concurrent-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
            let id = Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap();
            (d.file.clone(), id, token)
        };

        // Hold the OS registry lock while launching an async persistence mutation on a
        // current_thread Tokio runtime: if lock_registry_file ran inline, this would deadlock.
        let held = lock_registry_file(&file).unwrap();
        let persist_task = {
            let devices = devices.clone();
            tokio::spawn(async move { set_starts_on_launch_async(&devices, true).await })
        };
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!persist_task.is_finished(), "persistence must wait on spawn_blocking while OS lock is held");

        // Record an in-memory pending revocation while `persist_task` is blocked on the OS lock;
        // committing `persist_task` must never resurrect the revoked device or drop its pending mark.
        {
            let mut d = devices.lock().unwrap();
            d.doc.devices.retain(|x| x.id != device_id);
            d.drop_principal(device_id);
            d.pending_revocations.insert(device_id, json!({"id": device_id, "revocationPending": true}));
        }

        drop(held);
        tokio::time::timeout(Duration::from_secs(5), persist_task).await.unwrap().unwrap().unwrap();

        {
            let d = devices.lock().unwrap();
            assert!(d.starts_on_launch());
            assert!(!d.is_paired(device_id, Some(&origin)), "revoked device must not be resurrected");
            assert!(d.pending_revocations.contains_key(&device_id), "pending revocation must survive");
        }
        assert!(authenticate_async(&devices, &token, Some(&origin), false).await.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn revoke_immediately_revokes_previews_and_cancelled_set_previews_commits_side_effects() {
        let dir = crate::shared::test_dir("devices-cancel-safe");
        let origin = "https://192.168.1.50:9898".to_owned();
        let devices = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        let app = Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            Some(devices.clone()),
            crate::files::watch::Watches::new(tx),
        ));
        let (file, device_id) = {
            let mut d = devices.lock().unwrap();
            d.pairing = Some(Pairing {
                hash: hash("cancel-revoke-code"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
            let (pub_doc, _, _) =
                d.exchange("cancel-revoke-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
            (d.file.clone(), Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap())
        };

        // 1. `revoke` cuts off device previews immediately before awaiting disk persistence.
        let held = lock_registry_file(&file).unwrap();
        let revoke_task = tokio::spawn(revoke(State(app.clone()), RoutePath(device_id.to_string())));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!revoke_task.is_finished(), "revoke must wait on disk persistence while OS lock is held");
        assert_eq!(app.previews.logout_epoch(device_id), 1, "preview revocation must not wait for disk I/O");
        drop(held);
        let resp = tokio::time::timeout(Duration::from_secs(5), revoke_task).await.unwrap().unwrap();
        assert_eq!(resp.status(), Status::NO_CONTENT);

        // 2. Dropping `set_previews(false)` mid-I/O keeps `persist_gate` held until blocking I/O
        //    finishes and still commits `previews: false` to memory.
        let gate = devices.lock().unwrap().persist_gate.clone();
        let held = lock_registry_file(&file).unwrap();
        let previews_task = tokio::spawn(set_previews(State(app.clone()), Bytes::from_static(br#"{"enabled":false}"#)));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(gate.try_lock().is_err(), "detached persistence task must hold persist_gate");
        previews_task.abort();
        let _ = previews_task.await;
        assert!(gate.try_lock().is_err(), "cancelling HTTP handler must not release persist_gate mid-I/O");
        drop(held);
        let _settled = tokio::time::timeout(Duration::from_secs(5), gate.lock()).await.unwrap();
        assert!(!devices.lock().unwrap().previews_allowed(), "memory must reflect persisted previews=false");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sync_from_disk_propagates_revocation_and_preview_policy_across_processes() {
        let dir = crate::shared::test_dir("rc-cross-process-sync");
        let origin = "https://phone.example.test".to_owned();
        let devices_a = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let devices_b = open_for_test(&dir, origin.clone(), vec![origin.clone()]);
        let app_a = test_app(&dir, devices_a.clone());
        let app_b = test_app(&dir, devices_b.clone());

        // Process A pairs a device; Process B picks it up via disk sync and opens a live principal.
        let (device_id, token) = {
            let mut d = devices_a.lock().unwrap();
            d.pairing = Some(Pairing {
                hash: hash("sync-pair-code"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
            let (pub_doc, tok, _) =
                d.exchange("sync-pair-code", "Phone".into(), Some(&origin), false, false).unwrap().unwrap();
            (Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap(), tok)
        };
        sync_from_disk(&app_b, SyncMode::Sweep).await;
        let (auth_id, cancel_b) =
            authenticate_async(&devices_b, &token, Some(&origin), false).await.expect("device admitted in B");
        assert_eq!(auth_id, device_id);
        assert!(!cancel_b.is_cancelled());
        assert_eq!(app_b.previews.logout_epoch(device_id), 0);

        // Process A revokes the device; Process B cancels its live token, previews and admission.
        let resp = revoke(State(app_a.clone()), RoutePath(device_id.to_string())).await;
        assert_eq!(resp.status(), Status::NO_CONTENT);
        sync_from_disk(&app_b, SyncMode::Sweep).await;
        assert!(cancel_b.is_cancelled(), "revoked device stream token must cancel in sibling process");
        assert_eq!(app_b.previews.logout_epoch(device_id), 1, "revoked device previews must revoke in sibling process");
        assert!(!devices_b.lock().unwrap().is_paired(device_id, Some(&origin)));
        assert!(devices_b.lock().unwrap().paired_name(device_id).is_none());

        // Process A pairs a second device and expires it on disk; Process B must not resurrect it.
        let (device2_id, token2) = {
            let mut d = devices_a.lock().unwrap();
            d.pairing = Some(Pairing {
                hash: hash("sync-pair-code-2"),
                until: Instant::now() + Duration::from_secs(60),
                origin: Some(origin.clone()),
                id: None,
            });
            let (pub_doc, tok, _) =
                d.exchange("sync-pair-code-2", "Tablet".into(), Some(&origin), false, false).unwrap().unwrap();
            (Uuid::parse_str(pub_doc["id"].as_str().unwrap()).unwrap(), tok)
        };
        sync_from_disk(&app_b, SyncMode::Sweep).await;
        let (_, cancel_b2) =
            authenticate_async(&devices_b, &token2, Some(&origin), false).await.expect("device 2 admitted in B");
        assert!(!cancel_b2.is_cancelled());
        devices_a
            .lock()
            .unwrap()
            .mutate_persisted(|doc| {
                doc.devices.iter_mut().find(|d| d.id == device2_id).unwrap().last_seen_at =
                    "2020-01-01T00:00:00Z".into();
            })
            .unwrap();
        sync_from_disk(&app_b, SyncMode::Sweep).await;
        assert!(cancel_b2.is_cancelled(), "device expired on disk must not be resurrected by local touch");
        assert_eq!(app_b.previews.logout_epoch(device2_id), 1);
        assert!(!devices_b.lock().unwrap().is_paired(device2_id, Some(&origin)));

        // Process A disables previews; Process B updates previews_allowed via disk sync.
        let resp = set_previews(State(app_a.clone()), Bytes::from_static(br#"{"enabled":false}"#)).await;
        assert_eq!(resp.status(), Status::OK);
        sync_from_disk(&app_b, SyncMode::Sweep).await;
        assert!(!devices_b.lock().unwrap().previews_allowed());

        let _ = fs::remove_dir_all(&dir);
    }
}
