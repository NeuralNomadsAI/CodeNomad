use super::*;
use crate::auth::devices::lock_registry_file;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "action", deny_unknown_fields)]
pub(super) enum Decision {
    Approve { id: Uuid, code: String },
    Refuse { id: Uuid },
}

fn pending_for(p: &Pending, id: Uuid, channel: &Channel) -> bool {
    p.details.id == id && p.ticket.origin == channel.origin && p.ticket.until > Instant::now()
}

pub(super) async fn decide(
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
    let file = {
        let mut d = devices.lock().unwrap();
        if principal.live().is_err() || !current_approver(&app, &d, admission) {
            return Refusal::Unauthorized.into_response();
        }
        let Some(pending) = d.approvals.pending.as_mut().filter(|p| pending_for(p, id, &channel) && !p.deciding) else {
            return Refusal::Expired.into_response();
        };
        pending.deciding = true;
        d.file.clone()
    };
    let result = tokio::task::spawn_blocking(move || {
        let result = (|| {
            // Hold the shared lock through the decision, including refusals that write no registry data.
            let _registry = lock_registry_file(&file).map_err(|_| Refusal::Unavailable)?;
            let doc = Devices::read_disk(&file).map_err(|_| Refusal::Unavailable)?.ok_or(Refusal::Unauthorized)?;
            if !live_tunnel(&app, &channel) {
                return Err(Refusal::Unauthorized);
            }
            let mut d = app.devices.as_ref().unwrap().lock().unwrap();
            if principal.live().is_err() || !current_approver(&app, &d, admission) {
                return Err(Refusal::Unauthorized);
            }
            persisted_approver(&doc, admission.id)?;
            let pending = d
                .approvals
                .pending
                .as_mut()
                .filter(|p| pending_for(p, id, &channel) && p.deciding)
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
                d.approvals.finish(id, None);
                return Err(Refusal::Full);
            }
            let name = pending.details.device.clone();
            d.approvals.finish(id, Some(Approval { approver: admission, principal, name }));
            Ok(())
        })();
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
        Ok(()) => Status::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
}
