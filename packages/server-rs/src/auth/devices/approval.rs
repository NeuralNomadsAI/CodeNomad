//! Short-lived tunnel pairing requests. Only the requester gets the code and claim proof.
use super::{
    Device, Devices, Duration, Instant, Status, Uuid, device_cookie, device_name, entropy, hash, make_device,
    try_mutate_persisted_async,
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

mod saved;
pub(super) use saved::exchange as exchange_saved_grant;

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
        .route(DECISION, post(decide))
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
    saving: bool,
}

struct Receipt {
    ticket: Ticket,
    approved: Option<Approved>,
}

#[derive(Clone)]
enum Approved {
    Device(Uuid, String),
    SavedServer { approver: DeviceAdmission, name: String },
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
        let expired = self.pending.as_ref().is_some_and(|p| !p.saving && p.ticket.until <= now);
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
            saving: false,
        });
        self.next_creation = Some(now + COOLDOWN);
        Ok(json!({"proof":proof, "code":code, "expiresIn":LIFETIME.as_secs()}))
    }

    fn finish(&mut self, id: Uuid, approved: Option<Approved>) {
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
        } else if d.paired_count() >= 32 {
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
    if let Some(Approved::SavedServer { approver, .. }) = &d.approvals.receipts[index].approved {
        return json_response(if current_approver(&app, &d, *approver) {
            json!({"state":"approvedForServer"})
        } else {
            json!({"state":"refused"})
        });
    }
    if d.approvals.receipts[index].approved.is_none() {
        return json_response(json!({"state":"refused"}));
    }
    match d.approvals.receipts.remove(index).and_then(|r| r.approved) {
        Some(Approved::Device(id, token)) if d.is_paired(id, None) => {
            // The browser may have used this socket before signing out of a different device.
            (
                [
                    (header::CACHE_CONTROL, "no-store".to_owned()),
                    (header::SET_COOKIE, device_cookie(&token)),
                    (header::CONNECTION, "close".to_owned()),
                ],
                Json(json!({"state":"approved"})),
            )
                .into_response()
        }
        _ => json_response(json!({"state":"refused"})),
    }
}

fn current_approver(app: &Shared, d: &Devices, admission: DeviceAdmission) -> bool {
    d.is_paired(admission.id, None) && app.previews.logout_epoch(admission.id) == admission.logout_epoch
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
        .filter(|p| p.ticket.until > Instant::now() && p.ticket.origin == channel.origin && !p.saving)
        .map(|p| &p.details);
    let devices: Vec<_> =
        d.doc.devices.iter().filter(|device| device.origin.is_none() && device.live()).map(Device::public).collect();
    json_response(json!({"pending":pending, "devices":devices}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "action", deny_unknown_fields)]
enum Decision {
    Approve { id: Uuid, code: String },
    Refuse { id: Uuid },
}

fn check_code(d: &mut Devices, id: Uuid, code: &str) -> Result<String, Refusal> {
    let pending = d.approvals.pending.as_mut().unwrap();
    let code = code.trim();
    if code.len() == 6 && bool::from(hash(&code.to_ascii_uppercase()).ct_eq(&pending.code)) {
        pending.saving = true;
        return Ok(pending.details.device.clone());
    }
    pending.failures += 1;
    let exhausted = pending.failures >= 5;
    let limit = d.failure();
    if exhausted {
        d.approvals.finish(id, None);
    }
    match limit.or(exhausted.then_some(60)) {
        Some(seconds) => Err(Refusal::Limited(seconds)),
        None => Err(Refusal::Incorrect),
    }
}

fn pending_for(p: &Pending, id: Uuid, channel: &Channel) -> bool {
    p.details.id == id && p.ticket.origin == channel.origin && p.ticket.until > Instant::now()
}

async fn decide(
    State(app): State<Shared>,
    Extension(channel): Extension<Channel>,
    Extension(admission): Extension<DeviceAdmission>,
    Extension(principal): Extension<Principal>,
    Json(input): Json<Decision>,
) -> Response {
    let Some(devices) = app.devices.as_ref().filter(|_| enabled(&app, &channel)) else {
        return Refusal::Unavailable.into_response();
    };
    let (id, code) = match input {
        Decision::Approve { id, code } => (id, Some(code)),
        Decision::Refuse { id } => (id, None),
    };
    let checked = {
        let mut d = devices.lock().unwrap();
        if principal.live().is_err() || !current_approver(&app, &d, admission) {
            return Refusal::Unauthorized.into_response();
        }
        if !d.approvals.pending.as_ref().is_some_and(|p| pending_for(p, id, &channel) && !p.saving) {
            return Refusal::Expired.into_response();
        }
        if let Some(code) = code {
            match check_code(&mut d, id, &code) {
                Ok(name) if d.approvals.pending.as_ref().is_some_and(|p| p.ticket.saved_server) => {
                    if d.paired_count() >= 32 {
                        d.approvals.finish(id, None);
                        Err(Refusal::Full)
                    } else {
                        d.approvals.finish(id, Some(Approved::SavedServer { approver: admission, name }));
                        Ok(None)
                    }
                }
                checked => checked.map(Some),
            }
        } else {
            d.approvals.finish(id, None);
            Ok(None)
        }
    };
    let name = match checked {
        Ok(Some(name)) => name,
        Ok(None) => {
            changed(&app);
            return Status::NO_CONTENT.into_response();
        }
        Err(error) => {
            if matches!(error, Refusal::Limited(_) | Refusal::Full) {
                changed(&app);
            }
            return error.into_response();
        }
    };
    // Let an admitted registry write settle even if the deciding client disconnects.
    let result = tokio::spawn(async move {
        let devices = app.devices.as_ref().unwrap();
        let app_at_write = app.clone();
        let result = try_mutate_persisted_async(devices, move |doc| {
            if !live_tunnel(&app_at_write, &channel) {
                return Err(Refusal::Unauthorized);
            }
            let d = app_at_write.devices.as_ref().unwrap().lock().unwrap();
            if principal.live().is_err() || !current_approver(&app_at_write, &d, admission) {
                return Err(Refusal::Unauthorized);
            }
            if !d.approvals.pending.as_ref().is_some_and(|p| pending_for(p, id, &channel) && p.saving) {
                return Err(Refusal::Expired);
            }
            let approver = doc
                .devices
                .iter()
                .find(|d| d.id == admission.id && d.origin.is_none() && d.live())
                .ok_or(Refusal::Unauthorized)?;
            let (device, token) =
                make_device(name, None, false, Some(approver.name.clone())).map_err(|_| Refusal::Unavailable)?;
            doc.devices.retain(Device::live);
            if doc.devices.len() >= 32 {
                return Err(Refusal::Full);
            }
            let id = device.id;
            doc.devices.push(device);
            Ok((id, token))
        })
        .await
        .unwrap_or(Err(Refusal::Unavailable));
        {
            let mut d = devices.lock().unwrap();
            match &result {
                Ok((device, token)) => d.approvals.finish(id, Some(Approved::Device(*device, token.clone()))),
                Err(Refusal::Full) => d.approvals.finish(id, None),
                Err(_) => {
                    if let Some(p) = d.approvals.pending.as_mut().filter(|p| p.details.id == id) {
                        p.saving = false;
                    }
                }
            }
        }
        changed(&app);
        result.map(|_| ())
    })
    .await
    .unwrap_or(Err(Refusal::Unavailable));
    match result {
        Ok(()) => Status::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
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
