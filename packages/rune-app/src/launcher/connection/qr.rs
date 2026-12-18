use super::super::{State, Tx};
use super::pairing::start_pairing_job;
use codenomad_client::bounded;

#[cfg(not(all(target_os = "ios", not(test))))]
pub(crate) const ANDROID_QR_SCAN_MIME: &str = "application/vnd.codenomad.qr-pairing";
#[cfg(not(all(target_os = "ios", not(test))))]
const QR_ERROR_CAMERA_PERMISSION_DENIED: &str = "camera_permission_denied";
#[cfg(not(all(target_os = "ios", not(test))))]
const MAX_QR_PAYLOAD_BYTES: usize = 4096;

pub(crate) fn qr_scan_available(address_disabled: bool, mobile_scanner: bool) -> bool {
    mobile_scanner && !address_disabled
}

#[cfg(not(all(target_os = "ios", not(test))))]
pub(crate) fn qr_scan_error_key(message: &str) -> &'static str {
    if message.trim() == QR_ERROR_CAMERA_PERMISSION_DENIED {
        "interruption.permission"
    } else {
        "settings.info.actions.failed"
    }
}

pub(crate) fn apply_qr_scan_payload(s: &mut State, raw: &str) {
    use codenomad_client::pairing::{ConnectInput, classify_connect_input};
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
        return;
    }
    let expected_server = l
        .authentication_required
        .then(|| {
            l.server_id.clone().or_else(|| {
                l.connection
                    .as_ref()
                    .and_then(|backend| backend.client.server_identity().map(str::to_owned))
            })
        })
        .flatten();
    match classify_connect_input(raw) {
        ConnectInput::Pairing(link) => {
            start_pairing_job(l, link, expected_server);
            s.show_launcher();
        }
        ConnectInput::InsecurePairing => {
            l.error = Some("remoteBrowse.secretEntryForbidden");
        }
        ConnectInput::InvalidCredentials => {
            l.error = Some("folderSelection.browseMenu.errorCredentials");
        }
        ConnectInput::InvalidPairing | ConnectInput::Address(_) => {
            l.error = Some("remoteBrowse.pairingExpired");
        }
    }
}

#[cfg(not(all(target_os = "ios", not(test))))]
pub(crate) fn finish_qr_scan_pick(
    s: &mut State,
    generation: u64,
    result: rune::file_dialog::FileHandleResult,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.qr_scan_generation != generation {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
        l.qr_scan_pending = false;
        l.qr_scan_read = None;
        return;
    }
    match result {
        Ok(Some(handle)) => {
            let (out, input) = bounded(1);
            let wake = l.wake.clone();
            l.qr_scan_read = Some((generation, input));
            crate::platform::spawn(async move {
                let outcome = match handle.read().await {
                    Ok(bytes) if bytes.len() > MAX_QR_PAYLOAD_BYTES => {
                        Err("remoteBrowse.pairingExpired")
                    }
                    Ok(bytes) => String::from_utf8(bytes)
                        .map(Some)
                        .map_err(|_| "remoteBrowse.pairingExpired"),
                    Err(_) => Err("settings.info.actions.failed"),
                };
                let _ = out.send(outcome).await;
                wake();
            });
        }
        Ok(None) => {
            l.qr_scan_pending = false;
            l.qr_scan_read = None;
        }
        Err(err) => {
            l.qr_scan_pending = false;
            l.qr_scan_read = None;
            l.error = Some(qr_scan_error_key(&err.0));
        }
    }
}

pub(crate) fn start_qr_scan(s: &mut State, tx: &mut Tx) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() || l.qr_scan_pending {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
        return;
    }
    l.qr_scan_generation = l.qr_scan_generation.wrapping_add(1);
    let generation = l.qr_scan_generation;
    l.qr_scan_pending = true;
    l.qr_scan_read = None;
    l.error = None;
    #[cfg(all(target_os = "ios", not(test)))]
    {
        let _ = tx;
        let (out, input) = bounded(1);
        let wake = l.wake.clone();
        l.qr_scan_read = Some((generation, input));
        let title = crate::strings::t("remoteControl.pairing.qrAlt");
        let cancel = crate::strings::t("alertDialog.actions.cancel");
        crate::platform::ios_qr_scan::start(title, cancel, move |outcome| {
            let _ = out.try_send(outcome);
            wake();
        });
    }
    #[cfg(not(all(target_os = "ios", not(test))))]
    {
        let options = rune::file_dialog::FileDialogOptions {
            title: crate::strings::t("remoteControl.pairing.qrAlt").into(),
            filters: vec![("QR".into(), vec![ANDROID_QR_SCAN_MIME.into()])],
            ..Default::default()
        };
        tx.pick_file(options, move |s: &mut State, result, _| {
            finish_qr_scan_pick(s, generation, result);
        });
    }
}

pub(in crate::launcher) fn poll_qr_scan(s: &mut State) -> bool {
    let settled = s.screen.launcher_mut().and_then(|l| {
        let (generation, rx) = l.qr_scan_read.as_ref()?;
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(codenomad_client::TryRecvError::Empty) => return None,
            Err(codenomad_client::TryRecvError::Closed) => Err("settings.info.actions.failed"),
        };
        let generation = *generation;
        l.qr_scan_read = None;
        if l.qr_scan_generation == generation {
            l.qr_scan_pending = false;
            Some(outcome)
        } else {
            None
        }
    });
    let Some(outcome) = settled else {
        return false;
    };
    match outcome {
        Ok(Some(raw)) => apply_qr_scan_payload(s, &raw),
        Ok(None) => {}
        Err(error) => {
            if let Some(l) = s.screen.launcher_mut() {
                l.error = Some(error);
            }
        }
    }
    true
}
