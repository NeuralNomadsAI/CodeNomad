use super::*;
use crate::auth::devices::lock_registry_file;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "action", deny_unknown_fields)]
pub(super) enum Decision {
    Approve { id: Uuid, code: String },
    Refuse { id: Uuid },
}

fn pending_for(p: &Pending, id: Uuid, channel: &Channel) -> bool {
    p.details.id == id && p.ticket.on_channel(channel, Instant::now())
}

fn read_locked<T>(file: &Path, read: impl FnOnce(&Document) -> Result<T, Refusal>) -> Result<T, Refusal> {
    let _registry = lock_registry_file(file).map_err(|_| Refusal::Unavailable)?;
    let doc = Devices::read_disk(file).map_err(|_| Refusal::Unavailable)?.ok_or(Refusal::Unauthorized)?;
    read(&doc)
}

pub(super) async fn read_registry<T: Send + 'static>(
    file: PathBuf,
    read: impl FnOnce(&Document) -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(move || read_locked(&file, read)).await.unwrap_or(Err(Refusal::Unavailable))
}

fn apply_decision(
    d: &mut Devices,
    doc: &Document,
    id: Uuid,
    code: Option<String>,
    approver: Approver,
    matches: impl FnOnce(&Pending) -> bool,
) -> Result<(), Refusal> {
    let pending = d
        .approvals
        .pending
        .as_mut()
        .filter(|p| p.details.id == id && p.deciding && matches(p))
        .ok_or(Refusal::Expired)?;
    let Some(code) = code else {
        d.approvals.finish(id, None);
        return Ok(());
    };
    let code = code.trim();
    if code.len() != 6 || !bool::from(hash(&code.to_ascii_uppercase()).ct_eq(&pending.code)) {
        pending.failures += 1;
        let exhausted = pending.failures >= 5;
        let limit = d.failure();
        if exhausted {
            d.approvals.finish(id, None);
        }
        return Err(limit.or(exhausted.then_some(60)).map_or(Refusal::Incorrect, Refusal::Limited));
    }
    if doc.devices.iter().filter(|d| d.live()).count() >= MAX_DEVICES {
        return Err(Refusal::Full);
    }
    let name = pending.details.device.clone();
    d.approvals.finish(id, Some(Approval { approver, name }));
    Ok(())
}

pub(super) async fn decide(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    admission: Option<Extension<DeviceAdmission>>,
    principal: Option<Extension<Principal>>,
    Json(input): Json<Decision>,
) -> Response {
    let (id, code) = match input {
        Decision::Approve { id, code } => (id, Some(code)),
        Decision::Refuse { id } => (id, None),
    };
    enum Caller {
        Device { channel: Channel, admission: DeviceAdmission, principal: Principal },
        Host { ingress: bool, origin: String },
    }
    let (caller, file) = match channel {
        Some(Extension(channel)) => {
            let (Some(Extension(admission)), Some(Extension(principal))) = (admission, principal) else {
                return Refusal::Unauthorized.into_response();
            };
            let file = with_approver(&app, &channel, admission, &principal, |d| {
                let pending = d
                    .approvals
                    .pending
                    .as_mut()
                    .filter(|p| pending_for(p, id, &channel) && !p.deciding)
                    .ok_or(Refusal::Expired)?;
                pending.deciding = true;
                Ok(d.file.clone())
            });
            match file {
                Ok(file) => (Caller::Device { channel, admission, principal }, file),
                Err(error) => return error.into_response(),
            }
        }
        None => {
            if admission.is_some() {
                return Refusal::Unauthorized.into_response();
            }
            let (ingress, origin) = match with_host_devices(&app, |d| {
                d.approvals.prune(Instant::now());
                d.approvals
                    .pending
                    .as_ref()
                    .filter(|p| p.details.id == id && p.ticket.until > Instant::now() && !p.deciding)
                    .map(|p| (p.ticket.ingress, p.ticket.origin.clone()))
                    .ok_or(Refusal::Expired)
            }) {
                Ok(target) => target,
                Err(error) => return error.into_response(),
            };
            let file = match with_host_channel(&app, ingress, &origin, |d| {
                let pending = d
                    .approvals
                    .pending
                    .as_mut()
                    .filter(|p| {
                        p.details.id == id
                            && p.ticket.ingress == ingress
                            && p.ticket.origin == origin
                            && p.ticket.until > Instant::now()
                            && !p.deciding
                    })
                    .ok_or(Refusal::Expired)?;
                pending.deciding = true;
                Ok(d.file.clone())
            }) {
                Ok(file) => file,
                Err(error) => return error.into_response(),
            };
            (Caller::Host { ingress, origin }, file)
        }
    };
    let result = tokio::task::spawn_blocking(move || {
        let result = read_locked(&file, |doc| match caller {
            Caller::Device { channel, admission, principal } => {
                persisted_approver(doc, admission.id, &channel)?;
                with_approver(&app, &channel, admission, &principal, |d| {
                    apply_decision(
                        d,
                        doc,
                        id,
                        code,
                        Approver::Device { admission, principal: principal.clone() },
                        |p| p.ticket.on_channel(&channel, Instant::now()),
                    )
                })
            }
            Caller::Host { ingress, origin } => with_host_channel(&app, ingress, &origin, |d| {
                apply_decision(d, doc, id, code, Approver::Host, |p| {
                    p.ticket.ingress == ingress && p.ticket.origin == origin && p.ticket.until > Instant::now()
                })
            }),
        });
        if let Some(p) =
            app.devices.as_ref().unwrap().lock().unwrap().approvals.pending.as_mut().filter(|p| p.details.id == id)
        {
            p.deciding = false;
        }
        changed(&app);
        result
    })
    .await
    .unwrap_or(Err(Refusal::Unavailable));
    match result {
        Ok(()) => ([(header::CACHE_CONTROL, "no-store")], Status::NO_CONTENT).into_response(),
        Err(error) => error.into_response(),
    }
}
