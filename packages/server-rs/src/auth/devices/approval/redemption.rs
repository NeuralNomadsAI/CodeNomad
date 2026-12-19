use super::*;
use crate::auth::devices::{access_persisted_async, log_pairing_refusal, make_device, persist_doc_with};
use std::{fs, io};

pub(in crate::auth::devices) async fn exchange_saved_grant(
    app: &Shared,
    channel: &Channel,
    code: &str,
) -> Option<Response> {
    let devices = app.devices.as_ref().filter(|_| app.device_approval_enabled)?;
    let proof = hash(code);
    if !devices.lock().unwrap().approvals.receipts.iter().any(|receipt| {
        receipt.ticket.saved_server
            && receipt.approved.is_some()
            && receipt.ticket.matches(&proof, channel, Instant::now())
    }) {
        return None;
    }
    Some(match redeem(app, channel.clone(), proof, true).await {
        Ok(Some((device, credential))) => json_response(json!({"device":device,"credential":credential})),
        Ok(None) => Refusal::Limited(1).into_response(),
        Err(Refusal::Expired) => {
            log_pairing_refusal(channel, "approval no longer active");
            Refusal::Unauthorized.into_response()
        }
        Err(Refusal::Unauthorized) => {
            log_pairing_refusal(channel, "approval unauthorized");
            Refusal::Unauthorized.into_response()
        }
        Err(error) => error.into_response(),
    })
}

pub(super) async fn redeem(
    app: &Shared,
    channel: Channel,
    proof: [u8; 32],
    saved_server: bool,
) -> Result<Option<(Value, String)>, Refusal> {
    let receipt = with_channel(app, &channel, |d| {
        let receipt = d
            .approvals
            .receipts
            .iter_mut()
            .find(|r| r.ticket.saved_server == saved_server && r.ticket.matches(&proof, &channel, Instant::now()))
            .ok_or(Refusal::Expired)?;
        if receipt.reserved {
            return Ok(None);
        }
        let approval = receipt.approved.clone().ok_or(Refusal::Unauthorized)?;
        receipt.reserved = true;
        Ok(Some((receipt.ticket.clone(), approval)))
    })?;
    let Some((ticket, approval)) = receipt else { return Ok(None) };
    let app = app.clone();
    // The reservation belongs to the write, even if the request disconnects.
    tokio::spawn(async move {
        let devices = app.devices.as_ref().unwrap();
        let app_at_write = app.clone();
        let result = access_persisted_async(devices, false, move |file, doc| {
            Ok(write_device(&app_at_write, &channel, &ticket, approval, file, doc).map(|paired| (paired, true)))
        })
        .await
        .unwrap_or(Err(Refusal::Unavailable));
        if result.is_ok() {
            changed(&app);
        } else {
            let mut d = devices.lock().unwrap();
            if let Some(index) = d.approvals.receipts.iter().position(|r| r.ticket.proof == proof) {
                if matches!(result, Err(Refusal::Unavailable | Refusal::Full)) {
                    d.approvals.receipts[index].reserved = false;
                } else {
                    d.approvals.receipts.remove(index);
                }
            }
        }
        result.map(Some)
    })
    .await
    .unwrap_or(Err(Refusal::Unavailable))
}

fn write_device(
    app: &Shared,
    channel: &Channel,
    ticket: &Ticket,
    approval: Approval,
    file: &std::path::Path,
    doc: &mut Document,
) -> Result<(Value, String), Refusal> {
    let Approval { approver, name } = approval;
    let approved_by = match &approver {
        Approver::Host => None,
        Approver::Device { admission, .. } => Some(persisted_approver(doc, admission.id, channel)?.name.clone()),
    };
    doc.devices.retain(Device::live);
    if doc.devices.len() >= MAX_DEVICES {
        return Err(Refusal::Full);
    }
    let (device, token) = make_device(name, device_origin(channel), ticket.saved_server, approved_by)
        .map_err(|_| Refusal::Unavailable)?;
    let visible = device.public();
    doc.devices.push(device);
    let mut refusal = Refusal::Unavailable;
    persist_doc_with(file, doc, |temporary, target| {
        // The disk lock is already held. Hold the live authority locks only across the atomic
        // rename, after writing and syncing the temporary file.
        let finish = |d: &mut Devices| {
            if let Approver::Device { admission, .. } = &approver {
                persisted_approver(doc, admission.id, channel)?;
            }
            let Some(index) = d
                .approvals
                .receipts
                .iter()
                .position(|r| r.reserved && r.ticket.matches(&ticket.proof, channel, Instant::now()))
            else {
                return Err(Refusal::Expired);
            };
            fs::rename(temporary, target).map_err(|_| Refusal::Unavailable)?;
            d.approvals.receipts.remove(index);
            Ok(())
        };
        let outcome = match &approver {
            Approver::Host => with_channel(app, channel, finish),
            Approver::Device { admission, principal } => with_approver(app, channel, *admission, principal, finish),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(error) => {
                refusal = error;
                Err(io::Error::other("Device publication refused"))
            }
        }
    })
    .map_err(|_| refusal)?;
    Ok((visible, token))
}
