use super::*;
use crate::auth::devices::{make_device, try_mutate_persisted_async};

pub(in crate::auth::devices) async fn exchange_saved_grant(
    app: &Shared,
    channel: &Channel,
    code: &str,
) -> Option<Response> {
    if !enabled(app, channel) {
        return None;
    }
    let devices = app.devices.as_ref()?;
    let proof = hash(code);
    let receipt = {
        let mut d = devices.lock().unwrap();
        let index = d.approvals.receipts.iter().position(|receipt| {
            receipt.ticket.saved_server
                && receipt.approved.is_some()
                && receipt.ticket.matches(&proof, channel, Instant::now())
        })?;
        if !available(&d) {
            return Some(Refusal::Unavailable.into_response());
        }
        d.approvals.receipts.remove(index)?
    };
    Some(match redeem(app, channel.clone(), receipt).await {
        Ok((device, credential)) => json_response(json!({"device":device,"credential":credential})),
        Err(error) => error.into_response(),
    })
}

pub(super) async fn redeem(app: &Shared, channel: Channel, receipt: Receipt) -> Result<(Value, String), Refusal> {
    let Some(devices) = &app.devices else { return Err(Refusal::Unavailable) };
    let Receipt { ticket, approved } = receipt;
    let Some(Approval { approver, principal, name }) = approved else { return Err(Refusal::Unauthorized) };
    let app_at_write = app.clone();
    let result = try_mutate_persisted_async(devices, false, move |doc| {
        let app = &app_at_write;
        if !live_tunnel(app, &channel) || ticket.until <= Instant::now() || ticket.origin != channel.origin {
            return Err(Refusal::Expired);
        }
        let d = app.devices.as_ref().unwrap().lock().unwrap();
        if !available(&d) {
            return Err(Refusal::Unavailable);
        }
        if principal.live().is_err() || !current_approver(app, &d, approver) {
            return Err(Refusal::Unauthorized);
        }
        let approved_by = persisted_approver(doc, approver.id)?.name.clone();
        doc.devices.retain(Device::live);
        if doc.devices.len() >= MAX_DEVICES {
            return Err(Refusal::Full);
        }
        let (device, token) =
            make_device(name, None, ticket.saved_server, Some(approved_by)).map_err(|_| Refusal::Unavailable)?;
        let visible = device.public();
        doc.devices.push(device);
        Ok((visible, token))
    })
    .await
    .map_err(|_| Refusal::Unavailable)?;
    if result.is_ok() {
        changed(app);
    }
    result
}
