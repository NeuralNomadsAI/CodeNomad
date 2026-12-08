//! Short-lived tunnel pairing requests. Only the requester gets the code and claim proof.
use super::{
    Device, Devices, Document, Duration, Instant, MAX_DEVICES, Status, Uuid, device_cookie, device_name, entropy, hash,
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

const ROOT: &str = "/api/remote-control/device-requests";
const CLAIM: &str = "/api/remote-control/device-requests/claim";
const DECISION: &str = "/api/remote-control/device-requests/decision";
const LIFETIME: Duration = Duration::from_secs(180);
const COOLDOWN: Duration = Duration::from_secs(60);
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

pub(in crate::auth) fn routes() -> Router<Shared> {
    Router::new()
        .route(ROOT, get(snapshot).post(create))
        .route(CLAIM, post(claim))
        .route(DECISION, post(decision::decide))
        .layer(DefaultBodyLimit::max(1024))
}

pub(in crate::auth) fn public(path: &str, method: &Method) -> bool {
    *method == Method::POST && matches!(path, ROOT | CLAIM)
}

pub(crate) fn paired(path: &str, method: &Method) -> bool {
    (path == ROOT && matches!(*method, Method::GET | Method::HEAD)) || (path == DECISION && *method == Method::POST)
}

pub(in crate::auth) fn route_path(path: &str) -> bool {
    matches!(path, ROOT | CLAIM | DECISION)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    id: Uuid,
    device: String,
    created_at: String,
}

struct Ticket {
    proof: [u8; 32],
    until: Instant,
    origin: String,
    saved_server: bool,
}

impl Ticket {
    fn matches(&self, proof: &[u8; 32], channel: &Channel, now: Instant) -> bool {
        self.until > now && self.origin == channel.origin && bool::from(self.proof.ct_eq(proof))
    }
}

struct Pending {
    details: Details,
    ticket: Ticket,
    code: [u8; 32],
    failures: u8,
    deciding: bool,
}

struct Receipt {
    ticket: Ticket,
    approved: Option<Approval>,
}

struct Approval {
    approver: DeviceAdmission,
    principal: Principal,
    name: String,
}

#[derive(Default)]
pub(super) struct Requests {
    pending: Option<Pending>,
    receipts: VecDeque<Receipt>,
    next_creation: Option<Instant>,
}

impl Requests {
    pub(super) fn clear(&mut self) {
        self.pending = None;
        self.receipts.clear();
    }

    pub(super) fn prune(&mut self, now: Instant) -> bool {
        let expired = self.pending.as_ref().is_some_and(|p| !p.deciding && p.ticket.until <= now);
        if expired {
            self.pending = None;
        }
        self.receipts.retain(|r| r.ticket.until > now);
        expired
    }

    fn create(&mut self, origin: String, device: String, saved_server: bool, now: Instant) -> Result<Value, Refusal> {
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
            ticket: Ticket { proof: hash(&proof), until: now + LIFETIME, origin, saved_server },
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
                self.receipts.push_front(Receipt { ticket: pending.ticket, approved });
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
    app.device_approval_enabled && live_tunnel(app, channel)
}

fn live_tunnel(app: &Shared, channel: &Channel) -> bool {
    channel.ingress
        && !channel.socket.is_cancelled()
        && app.remote_control.tunnel_url().as_deref() == Some(channel.origin.as_str())
}

fn available(d: &Devices) -> bool {
    !d.disabled_by_admin && !d.revocation_locked
}

fn json_response(body: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

pub(super) fn changed(app: &Shared) {
    app.emit(json!({"type":"remoteControl.deviceRequestsChanged"}));
}

async fn create(State(app): State<Shared>, Extension(channel): Extension<Channel>, headers: HeaderMap) -> Response {
    let Some(devices) = app.devices.as_ref().filter(|_| enabled(&app, &channel)) else {
        return Refusal::Unavailable.into_response();
    };
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let result = {
        let mut d = devices.lock().unwrap();
        if !available(&d) || !d.doc.devices.iter().any(|d| d.origin.is_none() && d.live()) {
            Err(Refusal::Unavailable)
        } else if d.paired_count() >= MAX_DEVICES {
            Err(Refusal::Full)
        } else {
            let name = device_name(agent);
            let name = if agent.starts_with("CodeNomad (") {
                format!("{} · CodeNomad", name.split_once(" · ").map_or(name.as_str(), |(os, _)| os))
            } else {
                name
            };
            let saved_server = headers.get("x-codenomad-device-request").is_some_and(|v| v == "saved-server");
            d.approvals.create(channel.origin, name, saved_server, Instant::now())
        }
    };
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

async fn claim(
    State(app): State<Shared>,
    Extension(channel): Extension<Channel>,
    Json(input): Json<Claim>,
) -> Response {
    let Some(devices) = app.devices.as_ref().filter(|_| enabled(&app, &channel)) else {
        return Refusal::Unavailable.into_response();
    };
    if !matches!(input.proof.len(), 32 | 43) {
        return Refusal::Expired.into_response();
    }
    let proof = hash(&input.proof);
    let now = Instant::now();
    let receipt = {
        let mut d = devices.lock().unwrap();
        if !available(&d) {
            return Refusal::Unavailable.into_response();
        }
        if d.approvals.pending.as_ref().is_some_and(|p| p.ticket.matches(&proof, &channel, now)) {
            return json_response(json!({"state":"pending"}));
        }
        let Some(index) = d.approvals.receipts.iter().position(|r| r.ticket.matches(&proof, &channel, now)) else {
            return Refusal::Expired.into_response();
        };
        let receipt = &d.approvals.receipts[index];
        let Some(approval) = &receipt.approved else {
            return json_response(json!({"state":"refused"}));
        };
        if receipt.ticket.saved_server {
            return json_response(
                if approval.principal.live().is_ok() && current_approver(&app, &d, approval.approver) {
                    json!({"state":"approvedForServer"})
                } else {
                    json!({"state":"refused"})
                },
            );
        }
        d.approvals.receipts.remove(index).unwrap()
    };
    match redemption::redeem(&app, channel, receipt).await {
        // The browser may have used this socket before signing out of a different device.
        Ok((_, token)) => (
            [(header::SET_COOKIE, device_cookie(&token)), (header::CONNECTION, "close".to_owned())],
            json_response(json!({"state":"approved"})),
        )
            .into_response(),
        Err(Refusal::Unauthorized) => json_response(json!({"state":"refused"})),
        Err(error) => error.into_response(),
    }
}

fn current_approver(app: &Shared, d: &Devices, admission: DeviceAdmission) -> bool {
    d.is_paired(admission.id, None) && app.previews.logout_epoch(admission.id) == admission.logout_epoch
}

fn persisted_approver(doc: &Document, id: Uuid) -> Result<&Device, Refusal> {
    doc.devices.iter().find(|d| d.id == id && d.origin.is_none() && d.live()).ok_or(Refusal::Unauthorized)
}

async fn snapshot(
    State(app): State<Shared>,
    Extension(channel): Extension<Channel>,
    Extension(admission): Extension<DeviceAdmission>,
    Extension(principal): Extension<Principal>,
) -> Response {
    let Some(devices) = app.devices.as_ref().filter(|_| enabled(&app, &channel)) else {
        return Refusal::Unavailable.into_response();
    };
    let d = devices.lock().unwrap();
    if principal.live().is_err() || !current_approver(&app, &d, admission) {
        return Refusal::Unauthorized.into_response();
    }
    let pending = d
        .approvals
        .pending
        .as_ref()
        .filter(|p| p.ticket.until > Instant::now() && p.ticket.origin == channel.origin && !p.deciding)
        .map(|p| &p.details);
    let devices: Vec<_> =
        d.doc.devices.iter().filter(|device| device.origin.is_none() && device.live()).map(Device::public).collect();
    json_response(json!({"pending":pending, "devices":devices}))
}

#[cfg(test)]
#[test]
fn device_approval_ticket_expires_on_its_own_channel() {
    let mut requests = Requests::default();
    let origin = "https://tunnel.example";
    let now = Instant::now();
    let reply = requests.create(origin.into(), "Test device".into(), false, now).unwrap();
    let proof = hash(reply["proof"].as_str().unwrap());
    let channel = Channel {
        origin: origin.into(),
        origins: Default::default(),
        ingress: true,
        socket: Default::default(),
        principal: Default::default(),
    };
    let ticket = &requests.pending.as_ref().unwrap().ticket;
    assert!(ticket.matches(&proof, &channel, now + LIFETIME - Duration::from_secs(1)));
    let foreign = Channel { origin: "https://other.example".into(), ..channel.clone() };
    assert!(!ticket.matches(&proof, &foreign, now));
    assert!(!ticket.matches(&proof, &channel, now + LIFETIME));
    assert!(requests.prune(now + LIFETIME));
    assert!(requests.create(origin.into(), "Other device".into(), false, now + LIFETIME).is_ok());
}

#[cfg(test)]
#[test]
fn device_approval_unclaimed_receipt_expires_at_the_request_deadline() {
    let mut requests = Requests::default();
    let now = Instant::now();
    requests.create("https://tunnel.example".into(), "Test device".into(), false, now).unwrap();
    let id = requests.pending.as_ref().unwrap().details.id;
    requests.finish(
        id,
        Some(Approval {
            approver: DeviceAdmission { id: Uuid::new_v4(), logout_epoch: 0 },
            principal: Principal(Default::default()),
            name: "Test device".into(),
        }),
    );
    assert_eq!(requests.receipts.len(), 1);
    requests.prune(now + LIFETIME);
    assert!(requests.receipts.is_empty());
}
