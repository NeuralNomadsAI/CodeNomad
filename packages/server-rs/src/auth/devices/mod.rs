//! Paired remote devices: one-time pairing links, the device registry under the data
//! folder and the HTTPS pairing exchange that binds a device cookie.
use crate::{Shared, auth::tls, shared::panic_guard::Lock};
use axum::http::StatusCode as Status;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jiff::{SignedDuration, Timestamp};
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
mod routes;
mod storage;
#[cfg(test)]
mod tests;

use invitations::{Attribution, Invitation};
pub(super) use routes::pairing_page;
use routes::{device_cookie, device_name, log_pairing_refusal, sanitize_device_name};
pub use routes::{exchange, issue, list, page, rename, revoke, set_previews, status};
use storage::{
    DiskRead, access_persisted_async, lock_registry_file, make_device, mutate_persisted_async, persist_doc_with,
};
pub use storage::{authenticate_async, route_async, set_starts_on_launch_async, sweep};
#[cfg(test)]
use storage::{persist_doc, register_device};

pub const COOKIE: &str = crate::auth_types::DEVICE_COOKIE;
pub fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}
const TOUCH_INTERVAL: Duration = Duration::from_secs(600);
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
        self.last_seen().is_some_and(|t| t.as_millisecond() + 30 * 86400000 > Timestamp::now().as_millisecond())
    }

    fn last_seen(&self) -> Option<Timestamp> {
        self.last_seen_at.parse().ok()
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
    pairing_pin: Option<(codenomad_tls_pin::TlsPin, Vec<String>)>,
    tokens: HashMap<Uuid, (bool, CancellationToken)>,
    written: HashMap<Uuid, Instant>,
    failures: u32,
    reset: Instant,
    persist_gate: Arc<tokio::sync::Mutex<()>>,
    preview_flush_gate: Arc<tokio::sync::Mutex<()>>,
    invitation_lookups: Arc<Semaphore>,
    sweep_wake: Arc<tokio::sync::Notify>,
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

pub(super) fn is_reserved_server_prefix(name: &str) -> bool {
    name.starts_with("CodeNomad ·")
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
    pub(crate) fn direct_origins(&self) -> Vec<String> {
        if self.ingress { Vec::new() } else { self.origins.iter().filter(|o| direct_origin(o)).cloned().collect() }
    }
    pub fn issue_tunnel(&mut self, base_url: &str) -> Result<Value, Fail> {
        self.issue_with_base(None, base_url)
    }
    pub fn issue_direct(&mut self, origin: &str) -> Result<Value, Fail> {
        self.issue_with_base(Some(origin.to_owned()), origin)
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
            sweep_wake: Arc::new(tokio::sync::Notify::new()),
        }
    }
    pub(super) fn sweep_wake(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.sweep_wake)
    }
    pub(super) fn notify_sweep(&self) {
        self.sweep_wake.notify_one();
    }
    pub(super) fn needs_fast_sweep(&self) -> bool {
        self.pairing.is_some()
            || !self.approvals.is_empty()
            || !self.pending_preview_revocations.is_empty()
            || self.has_pending_revoke_all_previews()
            || !self.doc.devices.is_empty()
            || !self.tokens.is_empty()
    }
    pub(super) fn has_pending_preview_revocations(&self) -> bool {
        self.has_pending_revoke_all_previews() || !self.pending_preview_revocations.is_empty()
    }
    pub(super) fn has_remote_surface(&self) -> bool {
        !self.origin.is_empty()
            || !self.origins.is_empty()
            || self.ingress
            || self.persisted
            || !self.doc.devices.is_empty()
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
                    && d.last_seen_at.parse::<Timestamp>().is_ok()
                    && d.created_at.parse::<Timestamp>().is_ok()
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
        let was_remote = self.has_remote_surface();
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
        if self.needs_fast_sweep() || (!was_remote && self.has_remote_surface()) {
            self.notify_sweep();
        }
    }
    fn apply_disk_sync(&mut self, doc: Document, digest: Option<[u8; 32]>, persisted: bool) {
        let was_remote = self.has_remote_surface();
        self.persisted = persisted;
        self.apply_persisted_doc(doc, &HashSet::new(), false, false);
        self.disk_digest = digest;
        if !was_remote && self.has_remote_surface() {
            self.notify_sweep();
        }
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
        self.doc.devices.iter().any(|d| d.id == id && (d.server || is_reserved_server_prefix(&d.name)))
    }

    fn issue_with_base(&mut self, origin: Option<String>, base: &str) -> Result<Value, Fail> {
        let code = URL_SAFE_NO_PAD.encode(entropy::<24>()?);
        let pin = match (&origin, &self.pairing_pin) {
            (Some(origin), Some((pin, origins))) if origins.contains(origin) => Some(pin),
            _ => None,
        };
        let fragment = match pin {
            Some(pin) => format!("{code}{}{}", codenomad_tls_pin::PAIRING_PIN_SEPARATOR, pin.as_str()),
            None => code.clone(),
        };
        let expires_at = crate::shared::time::rfc3339_millis(Timestamp::now() + SignedDuration::from_mins(5));
        let id = Uuid::new_v4();
        self.pairing =
            Some(Pairing { hash: hash(&code), until: Instant::now() + Duration::from_secs(300), origin, id: Some(id) });
        self.notify_sweep();
        let mut reply = pairing_link(base, &fragment, expires_at);
        reply["id"] = json!(id);
        // Beside the link, which older applications read strictly: newer ones add it themselves.
        if let Some(key) = pin.and_then(codenomad_tls_pin::TlsPin::key) {
            reply["tlsKey"] = json!(key);
        }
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
