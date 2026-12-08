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

pub(super) async fn decide(
    State(app): State<Shared>,
    Extension(channel): Extension<Channel>,
    Extension(admission): Extension<DeviceAdmission>,
    Extension(principal): Extension<Principal>,
    Json(input): Json<Decision>,
) -> Response {
    let (id, code) = match input {
        Decision::Approve { id, code } => (id, Some(code)),
        Decision::Refuse { id } => (id, None),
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
    let file = match file {
        Ok(file) => file,
        Err(error) => return error.into_response(),
    };
    let result = tokio::task::spawn_blocking(move || {
        let result = read_locked(&file, |doc| {
            persisted_approver(doc, admission.id, &channel)?;
            with_approver(&app, &channel, admission, &principal, |d| {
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
                    return Err(Refusal::Full);
                }
                let name = pending.details.device.clone();
                d.approvals.finish(id, Some(Approval { approver: admission, principal: principal.clone(), name }));
                Ok(())
            })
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
        Ok(()) => Status::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
}
