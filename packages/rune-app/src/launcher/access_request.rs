use super::{Launcher, Reply, State, TextEdit, Tx};
use crate::{components::button_tx, screen, strings::t};
use codenomad_client::{Receiver, Sender, bounded, device_approval};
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
    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn has_code_for_test(&self) -> bool {
        self.code.is_some()
    }

    pub(super) fn active(&self) -> bool {
        self.incoming.is_some()
    }

    pub(super) fn cancellable(&self) -> bool {
        self.incoming.as_ref().is_some_and(|rx| !rx.is_closed())
    }

    pub(super) fn cancel_wait(&mut self) -> bool {
        if !self.incoming.as_ref().is_some_and(Receiver::close) {
            return false;
        }
        *self = Self::default();
        true
    }

    pub(super) fn begin(&mut self) -> Sender<String> {
        let (out, incoming) = bounded(1);
        *self = Self {
            incoming: Some(incoming),
            ..Default::default()
        };
        out
    }

    pub(super) fn poll(&mut self) -> bool {
        let Some(code) = self.incoming.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return false;
        };
        self.code = Some(code);
        true
    }

    pub(super) fn toggle_info(&mut self) {
        self.info = !self.info;
    }

    pub(super) fn waiting_view(&self, toggle: impl Fn(&mut State) + 'static) -> Option<El> {
        if !self.active() {
            return None;
        }
        let Some(code) = &self.code else {
            return Some(theme::status_text(t("rune.loading")));
        };
        let label = t("remoteControl.approval.code");
        Some(
            col()
                .separate(Space::Xs)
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
                            self.info,
                            toggle,
                        )),
                ),
        )
    }
}

pub(super) async fn saved_link(
    origin: &str,
    code: Sender<String>,
    wake: &rune::Waker,
    #[cfg(all(test, feature = "test-support"))] loopback: Option<&str>,
) -> Result<String, device_approval::Error> {
    let origin = origin.to_owned();
    #[cfg(all(test, feature = "test-support"))]
    let loopback = loopback.map(str::to_owned);
    wait_for_access(
        code,
        wake.clone(),
        async move {
            #[cfg(all(test, feature = "test-support"))]
            if let Some(base) = loopback {
                return device_approval::Request::create_saved_loopback(&origin, &base).await;
            }
            device_approval::Request::create_saved(&origin).await
        },
        device_approval::Request::wait_saved,
    )
    .await
}

async fn wait_for_access<
    T: Send + 'static,
    F: Future<Output = Result<T, device_approval::Error>> + Send,
>(
    code: Sender<String>,
    wake: rune::Waker,
    create: impl Future<Output = Result<device_approval::Request, device_approval::Error>>
    + Send
    + 'static,
    wait: impl FnOnce(device_approval::Request) -> F + Send + 'static,
) -> Result<T, device_approval::Error> {
    let (out, result) = bounded(1);
    // Keep creation alive long enough to cancel by proof if the screen closes before the reply.
    crate::platform::spawn(async move {
        if code.is_closed() {
            return;
        }
        let response = match create.await {
            Ok(request) => {
                let approved = if code.send(request.code().to_owned()).await.is_ok() {
                    wake();
                    codenomad_client::runtime::until_closed(&code, wait(request.clone())).await
                } else {
                    None
                };
                // Closing the code channel gives either Cancel or the handoff the last word.
                let Some(approved) = approved.filter(|_| code.close()) else {
                    let _ = request.cancel().await;
                    return;
                };
                approved
            }
            Err(error) => Err(error),
        };
        let _ = out.send(response).await;
        wake();
    });
    result
        .recv()
        .await
        .map_err(|_| device_approval::Error::Unavailable)?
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
    let out = l.access_request.begin();
    let wake = l.wake.clone();
    l.launch_job("remoteBrowse.pairingUnavailable", true, async move {
        let result = wait_for_access(
            out,
            wake,
            async move { device_approval::Request::create(&origin).await },
            device_approval::Request::wait,
        )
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
    l.access_request.poll()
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
    Some(
        col()
            .separate(Space::Xs)
            .children(l.access_request.waiting_view(|s| {
                if let Some(l) = s.screen.launcher_mut() {
                    l.access_request.toggle_info();
                }
            }))
            .child(button_tx(
                "cancel-device-access",
                t("alertDialog.actions.cancel"),
                false,
                screen::action_tx(scope, cancel),
            )),
    )
}
