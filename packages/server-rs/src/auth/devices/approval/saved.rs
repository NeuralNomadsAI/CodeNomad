use super::*;
use crate::auth::devices::Document;

pub(in crate::auth::devices) async fn exchange(app: &Shared, channel: &Channel, code: &str) -> Option<Response> {
    if !enabled(app, channel) {
        return None;
    }
    let devices = app.devices.as_ref()?;
    let proof = hash(code);
    let (ticket, approver, name) = {
        let mut d = devices.lock().unwrap();
        let index = d.approvals.receipts.iter().position(|receipt| {
            receipt.ticket.saved_server
                && matches!(receipt.approved, Some(Approved::SavedServer { .. }))
                && receipt.ticket.matches(&proof, channel, Instant::now())
        })?;
        let Receipt { ticket, approved: Some(Approved::SavedServer { approver, name }) } =
            d.approvals.receipts.remove(index)?
        else {
            return None;
        };
        (ticket, approver, name)
    };
    let (app, channel) = (app.clone(), channel.clone());
    let app_at_write = app.clone();
    let result = try_mutate_persisted_async(devices, move |doc| {
        let app = &app_at_write;
        if !live_tunnel(app, &channel) || !ticket.matches(&proof, &channel, Instant::now()) {
            return Err(Refusal::Expired);
        }
        let d = app.devices.as_ref().unwrap().lock().unwrap();
        if !current_approver(app, &d, approver) {
            return Err(Refusal::Unauthorized);
        }
        insert(doc, approver.id, name)
    })
    .await;
    Some(match result {
        Ok(Ok((device, credential))) => {
            changed(&app);
            json_response(json!({"device":device,"credential":credential}))
        }
        Ok(Err(error)) => error.into_response(),
        Err(_) => Refusal::Unavailable.into_response(),
    })
}

fn insert(doc: &mut Document, approver: Uuid, name: String) -> Result<(Value, String), Refusal> {
    doc.devices.retain(Device::live);
    let approved_by =
        doc.devices.iter().find(|d| d.id == approver && d.origin.is_none()).ok_or(Refusal::Unauthorized)?.name.clone();
    if doc.devices.len() >= 32 {
        return Err(Refusal::Full);
    }
    let (device, token) = make_device(name, None, true, Some(approved_by)).map_err(|_| Refusal::Unavailable)?;
    let visible = device.public();
    doc.devices.push(device);
    Ok((visible, token))
}
