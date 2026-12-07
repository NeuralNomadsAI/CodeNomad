use super::{Launcher, Reply, State, TextEdit, Tx};
use crate::{components::button_tx, screen, strings::t};
use codenomad_client::{Receiver, bounded, device_approval};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, launcher as theme,
    layout::{self, Layout},
    settings::info_tip,
};

#[derive(Default)]
pub(super) struct AccessRequest {
    incoming: Option<Receiver<String>>,
    code: Option<String>,
    info: bool,
}

impl AccessRequest {
    pub(super) fn active(&self) -> bool {
        self.incoming.is_some()
    }
}

pub(super) fn available(l: &Launcher) -> bool {
    if l.saved_server.is_some() {
        return false;
    }
    let Some(origin) = device_approval::https_origin(&l.address.text) else {
        return false;
    };
    l.connection.as_ref().is_none_or(|backend| {
        l.authentication_required
            && l.is_paired_session()
            && backend.base.trim_end_matches('/') == origin
    })
}

fn request(s: &mut State, _: &mut Tx) {
    let Some(l) = s
        .screen
        .launcher_mut()
        .filter(|l| available(l) && !l.pending && !l.is_qr_scan_pending())
    else {
        return;
    };
    let Some(origin) = device_approval::https_origin(&l.address.text) else {
        return;
    };
    l.address = TextEdit::new(&origin);
    l.password = TextEdit::default();
    l.password_required = false;
    let expected_server = l.connection.as_ref().and(l.server_id.clone());
    let store_dir = l.pairing_store_dir();
    let (out, incoming) = bounded(1);
    l.access_request = AccessRequest {
        incoming: Some(incoming),
        ..Default::default()
    };
    let wake = l.wake.clone();
    l.launch_job("remoteBrowse.pairingUnavailable", true, async move {
        let result = async {
            let request = device_approval::Request::create(&origin).await?;
            if out.send(request.code().to_owned()).await.is_err() {
                return Err(device_approval::Error::Unavailable);
            }
            wake();
            request.wait().await
        }
        .await;
        match result {
            Ok(paired) => {
                super::connection::finish_pairing(paired, expected_server, store_dir).await
            }
            Err(error) => Ok(Reply::ConnectFailed {
                error: error.message_key(),
                password_required: false,
                clear_saved_pairing: false,
            }),
        }
    });
}

fn cancel(s: &mut State, _: &mut Tx) {
    if let Some(l) = s
        .screen
        .launcher_mut()
        .filter(|l| l.access_request.incoming.is_some())
    {
        l.result = None;
        l.pending = false;
        l.access_request = AccessRequest::default();
    }
}

pub(super) fn poll(l: &mut Launcher) -> bool {
    if let Some(code) = l
        .access_request
        .incoming
        .as_ref()
        .and_then(|rx| rx.try_recv().ok())
    {
        l.access_request.code = Some(code);
        true
    } else {
        false
    }
}

pub(super) fn view(s: &State, l: &Launcher, busy: bool) -> Option<El> {
    let scope = &s.input_scope;
    if l.access_request.incoming.is_none() {
        return available(l).then(|| {
            button_tx(
                "request-device-access",
                t("remoteControl.approval.request"),
                busy,
                screen::action_tx(scope, request),
            )
        });
    }
    let mut card = col().separate(Space::Xs);
    if let Some(code) = &l.access_request.code {
        let label = t("remoteControl.approval.code");
        card = card
            .child(text(label))
            .child(
                text(code)
                    .literal_direction()
                    .label(&format!("{label}: {code}")),
            )
            .child(
                layout::action_row()
                    .child(theme::status_text(t("remoteControl.approval.waiting")))
                    .child(info_tip(
                        t("remoteControl.approval.waiting"),
                        t("remoteControl.approval.help"),
                        l.access_request.info,
                        |s: &mut State| {
                            if let Some(l) = s.screen.launcher_mut() {
                                l.access_request.info = !l.access_request.info;
                            }
                        },
                    )),
            );
    }
    Some(card.child(button_tx(
        "cancel-device-access",
        t("alertDialog.actions.cancel"),
        false,
        screen::action_tx(scope, cancel),
    )))
}
