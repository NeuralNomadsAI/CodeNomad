//! Short-lived, channel-bound pairing requests.
use super::{
    Device, Devices, Document, Duration, Instant, MAX_DEVICES, Status, Uuid, device_cookie, device_name, entropy, hash,
    sanitize_device_name,
};
use crate::{
    Shared,
    auth::{Principal, remote::DeviceAdmission, tls::Channel},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Method, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use subtle::ConstantTimeEq;

mod decision;
mod redemption;
pub(super) use redemption::exchange_saved_grant;

const ROOT: &str = crate::auth_types::APPROVAL_ROOT;
const CLAIM: &str = "/api/remote-control/device-requests/claim";
const CANCEL: &str = "/api/remote-control/device-requests/cancel";
const DECISION: &str = crate::auth_types::APPROVAL_DECISION;
const LIFETIME: Duration = Duration::from_secs(180);
const COOLDOWN: Duration = Duration::from_secs(60);
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

pub(in crate::auth) fn routes() -> Router<Shared> {
    Router::new()
        .route(ROOT, get(snapshot).post(create))
        .route(CLAIM, post(claim))
        .route(CANCEL, post(cancel))
        .route(DECISION, post(decision::decide))
        .layer(DefaultBodyLimit::max(1024))
}

pub(in crate::auth) fn public(path: &str, method: &Method) -> bool {
    *method == Method::POST && matches!(path, ROOT | CLAIM | CANCEL)
}

pub(crate) use crate::auth_types::paired_approval_route as paired;

pub(in crate::auth) fn route_path(path: &str) -> bool {
    matches!(path, ROOT | CLAIM | CANCEL | DECISION)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    id: Uuid,
    device: String,
    created_at: String,
}

#[derive(Clone)]
struct Ticket {
    proof: [u8; 32],
    until: Instant,
    origin: String,
    ingress: bool,
    saved_server: bool,
}

impl Ticket {
    fn on_channel(&self, channel: &Channel, now: Instant) -> bool {
        self.until > now && self.ingress == channel.ingress && self.origin == channel.origin
    }

    fn matches(&self, proof: &[u8; 32], channel: &Channel, now: Instant) -> bool {
        self.on_channel(channel, now) && bool::from(self.proof.ct_eq(proof))
    }
}

struct Pending {
    details: Details,
    ticket: Ticket,
    code: [u8; 32],
    failures: u8,
    deciding: bool,
}

#[derive(Clone)]
struct Receipt {
    ticket: Ticket,
    approved: Option<Approval>,
    reserved: bool,
}

#[derive(Clone)]
enum Approver {
    Device { admission: DeviceAdmission, principal: Principal },
    Host,
}

#[derive(Clone)]
struct Approval {
    approver: Approver,
    name: String,
}

#[derive(Default)]
pub(super) struct Requests {
    pending: Option<Pending>,
    receipts: VecDeque<Receipt>,
    next_creation: Option<Instant>,
}

impl Requests {
    pub(super) fn clear_tunnel(&mut self) {
        if self.pending.as_ref().is_some_and(|p| p.ticket.ingress) {
            self.pending = None;
        }
        self.receipts.retain(|r| !r.ticket.ingress);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_none() && self.receipts.is_empty()
    }

    pub(super) fn prune(&mut self, now: Instant) -> bool {
        let expired = self.pending.as_ref().is_some_and(|p| !p.deciding && p.ticket.until <= now);
        if expired {
            self.pending = None;
        }
        self.receipts.retain(|r| r.ticket.until > now);
        expired
    }

    fn create(
        &mut self,
        channel: &Channel,
        device: String,
        saved_server: bool,
        now: Instant,
    ) -> Result<Value, Refusal> {
        self.prune(now);
        if self.pending.is_some() {
            return Err(Refusal::Pending);
        }
        if let Some(wait) = self.next_creation.and_then(|t| t.checked_duration_since(now)).filter(|d| !d.is_zero()) {
            return Err(Refusal::Limited(wait.as_secs().max(1)));
        }
        let secret = entropy::<32>().map_err(|_| Refusal::Unavailable)?;
        // The relay redeems the 192-bit form through the existing server-pair exchange.
        let proof = URL_SAFE_NO_PAD.encode(if saved_server { &secret[..24] } else { &secret[..] });
        let code: String = entropy::<6>()
            .map_err(|_| Refusal::Unavailable)?
            .into_iter()
            .map(|b| char::from(ALPHABET[usize::from(b & 31)]))
            .collect();
        self.pending = Some(Pending {
            details: Details { id: Uuid::new_v4(), device, created_at: crate::now() },
            ticket: Ticket {
                proof: hash(&proof),
                until: now + LIFETIME,
                origin: channel.origin.clone(),
                ingress: channel.ingress,
                saved_server,
            },
            code: hash(&code),
            failures: 0,
            deciding: false,
        });
        self.next_creation = Some(now + COOLDOWN);
        Ok(json!({"proof":proof, "code":code, "expiresIn":LIFETIME.as_secs()}))
    }

    fn finish(&mut self, id: Uuid, approved: Option<Approval>) {
        if self.pending.as_ref().is_some_and(|p| p.details.id == id) {
            let pending = self.pending.take().unwrap();
            if pending.ticket.until > Instant::now() {
                self.receipts.push_front(Receipt { ticket: pending.ticket, approved, reserved: false });
                self.receipts.truncate(3);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Unavailable,
    Unauthorized,
    Pending,
    Full,
    Expired,
    Incorrect,
    Limited(u64),
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Unavailable => (Status::SERVICE_UNAVAILABLE, "approval_unavailable"),
            Self::Unauthorized => (Status::UNAUTHORIZED, "approval_unauthorized"),
            Self::Pending => (Status::CONFLICT, "approval_pending"),
            Self::Full => (Status::CONFLICT, "approval_full"),
            Self::Expired => (Status::GONE, "approval_expired"),
            Self::Incorrect => (Status::UNPROCESSABLE_ENTITY, "approval_bad_code"),
            Self::Limited(_) => (Status::TOO_MANY_REQUESTS, "approval_limited"),
        };
        let mut response = (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"code":code}))).into_response();
        if let Self::Limited(seconds) = self {
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

pub(crate) fn enabled(app: &Shared, channel: &Channel) -> bool {
    with_channel(app, channel, |_| Ok(())).is_ok()
}

pub(crate) fn host_enabled(app: &Shared) -> bool {
    with_host_devices(app, |_| Ok(())).is_ok()
}

pub(in crate::auth) fn can_request(app: &Shared, channel: &Channel) -> bool {
    with_channel(app, channel, |d| {
        Ok(d.doc.devices.iter().any(|d| d.origin.as_deref() == device_origin(channel) && d.live()))
    })
    .unwrap_or(false)
}

#[cfg(test)]
pub(crate) fn deciding_for_test(app: &Shared) -> bool {
    app.devices.as_ref().unwrap().lock().unwrap().approvals.pending.as_ref().is_some_and(|p| p.deciding)
}

fn device_origin(channel: &Channel) -> Option<&str> {
    (!channel.ingress).then_some(channel.origin.as_str())
}

fn with_host_devices<T>(app: &Shared, action: impl FnOnce(&mut Devices) -> Result<T, Refusal>) -> Result<T, Refusal> {
    let Some(devices) = app.devices.as_ref().filter(|_| app.device_approval_enabled) else {
        return Err(Refusal::Unavailable);
    };
    let mut d = devices.lock().unwrap();
    if d.disabled_by_admin || d.revocation_locked {
        return Err(Refusal::Unavailable);
    }
    action(&mut d)
}

fn with_host_channel<T>(
    app: &Shared,
    ingress: bool,
    origin: &str,
    action: impl FnOnce(&mut Devices) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let run = || {
        with_host_devices(app, |d| {
            if !ingress && (!super::direct_origin(origin) || !d.origins.iter().any(|o| o == origin)) {
                return Err(Refusal::Expired);
            }
            action(d)
        })
    };
    // Keep the manager -> devices order used by tunnel lifecycle and CLI pairing.
    if ingress { app.remote_control.with_active_tunnel(origin, run).unwrap_or(Err(Refusal::Expired)) } else { run() }
}

fn with_channel<T>(
    app: &Shared,
    channel: &Channel,
    action: impl FnOnce(&mut Devices) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let Some(devices) = app.devices.as_ref().filter(|_| app.device_approval_enabled) else {
        return Err(Refusal::Unavailable);
    };
    let run = || {
        let mut d = devices.lock().unwrap();
        if d.disabled_by_admin || d.revocation_locked {
            return Err(Refusal::Unavailable);
        }
        if channel.socket.is_cancelled()
            || device_origin(channel)
                .is_some_and(|origin| !super::direct_origin(origin) || !d.origins.iter().any(|o| o == origin))
        {
            return Err(Refusal::Expired);
        }
        action(&mut d)
    };
    // Keep the manager -> devices order used by tunnel lifecycle and CLI pairing.
    if channel.ingress {
        app.remote_control.with_active_tunnel(&channel.origin, run).unwrap_or(Err(Refusal::Expired))
    } else {
        run()
    }
}

fn with_approver<T>(
    app: &Shared,
    channel: &Channel,
    admission: DeviceAdmission,
    principal: &Principal,
    action: impl FnOnce(&mut Devices) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    with_channel(app, channel, |d| {
        if principal.live().is_err() || !d.is_paired(admission.id, device_origin(channel)) {
            return Err(Refusal::Unauthorized);
        }
        app.previews
            .with_logout_epoch(admission.id, admission.logout_epoch, || action(d))
            .unwrap_or(Err(Refusal::Unauthorized))
    })
}

fn json_response(body: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

pub(super) fn changed(app: &Shared) {
    app.emit(json!({"type":"remoteControl.deviceRequestsChanged"}));
}

async fn create(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(Extension(channel)) = channel else {
        return crate::error(Status::NOT_FOUND, "Not found").into_response();
    };
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let explicit_name = (!body.is_empty())
        .then(|| serde_json::from_slice::<Value>(&body).ok())
        .flatten()
        .and_then(|v| sanitize_device_name(v["deviceName"].as_str()))
        .filter(|candidate| !super::is_reserved_server_prefix(candidate));
    let resolved_name = explicit_name.unwrap_or_else(|| device_name(agent));
    let result = with_channel(&app, &channel, |d| {
        if !d.doc.devices.iter().any(|d| d.origin.as_deref() == device_origin(&channel) && d.live()) {
            Err(Refusal::Unavailable)
        } else if d.paired_count() >= MAX_DEVICES {
            Err(Refusal::Full)
        } else {
            let saved_server = headers.get("x-codenomad-device-request").is_some_and(|v| v == "saved-server");
            let created = d.approvals.create(&channel, resolved_name, saved_server, Instant::now());
            if created.is_ok() {
                d.notify_sweep();
            }
            created
        }
    });
    match result {
        Ok(body) => {
            changed(&app);
            json_response(body)
        }
        Err(error) => error.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    proof: String,
}

async fn cancel(State(app): State<Shared>, channel: Option<Extension<Channel>>, Json(input): Json<Claim>) -> Response {
    let Some(Extension(channel)) = channel else {
        return crate::error(Status::NOT_FOUND, "Not found").into_response();
    };
    let proof = hash(&input.proof);
    let result = with_channel(&app, &channel, |d| {
        let now = Instant::now();
        if d.approvals.pending.as_ref().is_some_and(|p| p.ticket.matches(&proof, &channel, now)) {
            d.approvals.pending = None;
        } else if let Some(index) = d.approvals.receipts.iter().position(|r| r.ticket.matches(&proof, &channel, now)) {
            d.approvals.receipts.remove(index);
        } else {
            return Err(Refusal::Expired);
        }
        Ok(())
    });
    match result {
        Ok(()) => {
            changed(&app);
            Status::NO_CONTENT.into_response()
        }
        Err(error) => error.into_response(),
    }
}

async fn claim(State(app): State<Shared>, channel: Option<Extension<Channel>>, Json(input): Json<Claim>) -> Response {
    let Some(Extension(channel)) = channel else {
        return crate::error(Status::NOT_FOUND, "Not found").into_response();
    };
    if !matches!(input.proof.len(), 32 | 43) {
        return Refusal::Expired.into_response();
    }
    let proof = hash(&input.proof);
    let state = with_channel(&app, &channel, |d| {
        let now = Instant::now();
        if d.approvals.pending.as_ref().is_some_and(|p| p.ticket.matches(&proof, &channel, now)) {
            return Ok(Some("pending"));
        }
        let receipt =
            d.approvals.receipts.iter().find(|r| r.ticket.matches(&proof, &channel, now)).ok_or(Refusal::Expired)?;
        let Some(approval) = &receipt.approved else {
            return Ok(Some("refused"));
        };
        Ok(if receipt.ticket.saved_server {
            let valid = match &approval.approver {
                Approver::Host => true,
                Approver::Device { admission, principal } => {
                    principal.live().is_ok()
                        && d.is_paired(admission.id, device_origin(&channel))
                        && app.previews.logout_epoch(admission.id) == admission.logout_epoch
                }
            };
            Some(if valid { "approvedForServer" } else { "refused" })
        } else {
            None
        })
    });
    match state {
        Ok(Some(state)) => return json_response(json!({"state":state})),
        Err(error) => return error.into_response(),
        Ok(None) => {}
    }
    match redemption::redeem(&app, channel, proof, false).await {
        Ok(None) => json_response(json!({"state":"pending"})),
        Ok(Some((_, token))) => (
            [(header::SET_COOKIE, device_cookie(&token)), (header::CONNECTION, "close".to_owned())],
            json_response(json!({"state":"approved"})),
        )
            .into_response(),
        Err(Refusal::Unauthorized) => json_response(json!({"state":"refused"})),
        Err(error) => error.into_response(),
    }
}

fn persisted_approver<'a>(doc: &'a Document, id: Uuid, channel: &Channel) -> Result<&'a Device, Refusal> {
    doc.devices
        .iter()
        .find(|d| d.id == id && d.origin.as_deref() == device_origin(channel) && d.live())
        .ok_or(Refusal::Unauthorized)
}

async fn snapshot(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    admission: Option<Extension<DeviceAdmission>>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let Some(Extension(channel)) = channel else {
        if admission.is_some() {
            return Refusal::Unauthorized.into_response();
        }
        let target = match with_host_devices(&app, |d| {
            let now = Instant::now();
            d.approvals.prune(now);
            Ok(d.approvals
                .pending
                .as_ref()
                .filter(|p| !p.deciding && p.ticket.until > now)
                .map(|p| (p.details.id, p.ticket.ingress, p.ticket.origin.clone())))
        }) {
            Ok(target) => target,
            Err(error) => return error.into_response(),
        };
        let pending = match target {
            None => None,
            Some((id, ingress, origin)) => match with_host_channel(&app, ingress, &origin, |d| {
                let now = Instant::now();
                Ok(d.approvals
                    .pending
                    .as_ref()
                    .filter(|p| {
                        p.details.id == id
                            && p.ticket.ingress == ingress
                            && p.ticket.origin == origin
                            && p.ticket.until > now
                            && !p.deciding
                    })
                    .map(|p| p.details.clone()))
            }) {
                Ok(pending) => pending,
                Err(Refusal::Expired) => None,
                Err(error) => return error.into_response(),
            },
        };
        return json_response(json!({"pending":pending, "devices":[]}));
    };
    let (Some(Extension(admission)), Some(Extension(principal))) = (admission, principal) else {
        return Refusal::Unauthorized.into_response();
    };
    let Some(devices) = app.devices.as_ref().filter(|_| enabled(&app, &channel)).cloned() else {
        return Refusal::Unavailable.into_response();
    };
    let file = devices.lock().unwrap().file.clone();
    let result = decision::read_registry(file, move |doc| {
        persisted_approver(doc, admission.id, &channel)?;
        with_approver(&app, &channel, admission, &principal, |d| {
            let pending = d
                .approvals
                .pending
                .as_ref()
                .filter(|p| p.ticket.on_channel(&channel, Instant::now()) && !p.deciding)
                .map(|p| &p.details);
            let devices: Vec<_> = doc
                .devices
                .iter()
                .filter(|device| {
                    device.origin.as_deref() == device_origin(&channel)
                        && device.live()
                        && !d.pending_revocations.contains_key(&device.id)
                })
                .map(Device::public)
                .collect();
            Ok(json!({"pending":pending, "devices":devices}))
        })
    })
    .await;
    match result {
        Ok(body) => json_response(body),
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
#[test]
fn device_approval_ticket_expires_on_its_own_channel() {
    let mut requests = Requests::default();
    let origin = "https://tunnel.example";
    let now = Instant::now();
    let channel = Channel {
        origin: origin.into(),
        origins: Default::default(),
        ingress: true,
        socket: Default::default(),
        principal: Default::default(),
    };
    let reply = requests.create(&channel, "Test device".into(), false, now).unwrap();
    let proof = hash(reply["proof"].as_str().unwrap());
    let ticket = &requests.pending.as_ref().unwrap().ticket;
    assert!(ticket.matches(&proof, &channel, now + LIFETIME - Duration::from_secs(1)));
    let foreign = Channel { origin: "https://other.example".into(), ..channel.clone() };
    assert!(!ticket.matches(&proof, &foreign, now));
    assert!(!ticket.matches(&proof, &Channel { ingress: false, ..channel.clone() }, now));
    assert!(!ticket.matches(&proof, &channel, now + LIFETIME));
    assert!(requests.prune(now + LIFETIME));
    assert!(requests.create(&channel, "Other device".into(), false, now + LIFETIME).is_ok());
}

#[cfg(test)]
#[test]
fn device_approval_unclaimed_receipt_expires_at_the_request_deadline() {
    let mut requests = Requests::default();
    let now = Instant::now();
    let channel = Channel {
        origin: "https://tunnel.example".into(),
        origins: Default::default(),
        ingress: true,
        socket: Default::default(),
        principal: Default::default(),
    };
    requests.create(&channel, "Test device".into(), false, now).unwrap();
    let id = requests.pending.as_ref().unwrap().details.id;
    requests.finish(
        id,
        Some(Approval {
            approver: Approver::Device {
                admission: DeviceAdmission { id: Uuid::new_v4(), logout_epoch: 0 },
                principal: Principal(Default::default()),
            },
            name: "Test device".into(),
        }),
    );
    assert_eq!(requests.receipts.len(), 1);
    requests.prune(now + LIFETIME);
    assert!(requests.receipts.is_empty());
}
