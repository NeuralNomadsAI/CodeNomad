use super::{Launcher, Reply, State, TextEdit, Tx};
use crate::{components::button_tx, screen, strings::t};
use codenomad_client::{Receiver, Sender, bounded, device_approval};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings::info_tip,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct AccessRequest {
    incoming: Option<Receiver<String>>,
    code: Option<String>,
    info: bool,
    capacity: Arc<AtomicBool>,
    full: bool,
    settled: bool,
}

pub(super) struct Updates {
    code: Sender<String>,
    capacity: Arc<AtomicBool>,
}

impl AccessRequest {
    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn has_code_for_test(&self) -> bool {
        self.code.is_some()
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn is_full_for_test(&self) -> bool {
        self.full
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

    pub(super) fn begin(&mut self) -> Updates {
        let (out, incoming) = bounded(1);
        *self = Self {
            incoming: Some(incoming),
            ..Default::default()
        };
        Updates {
            code: out,
            capacity: self.capacity.clone(),
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = &self.incoming else {
            return false;
        };
        let settled = rx.is_closed();
        let full = self.capacity.load(Ordering::Relaxed);
        let mut changed = self.settled != settled || self.full != full;
        self.settled = settled;
        self.full = full;
        if let Ok(code) = rx.try_recv() {
            self.code = Some(code);
            changed = true;
        }
        changed
    }

    pub(super) fn toggle_info(&mut self) {
        self.info = !self.info;
    }

    pub(super) fn waiting_view(&self, toggle: impl Fn(&mut State) + 'static) -> Option<El> {
        if !self.active() {
            return None;
        }
        let Some(code) = self.code.as_ref().filter(|_| self.cancellable()) else {
            return Some(rune_theme_codenomad::loading::status(t("rune.loading")));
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
                        .child(rune_theme_codenomad::feedback::inline_status(t(
                            if self.full {
                                "remoteControl.approval.full"
                            } else {
                                "remoteControl.approval.waiting"
                            },
                        )))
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
    tls_pin: Option<codenomad_client::pairing::TlsPin>,
    updates: Updates,
    wake: &rune::Waker,
    #[cfg(all(test, feature = "test-support"))] loopback: Option<&str>,
) -> Result<String, device_approval::Error> {
    let origin = origin.to_owned();
    #[cfg(all(test, feature = "test-support"))]
    let loopback = loopback.map(str::to_owned);
    wait_for_access(
        updates,
        wake.clone(),
        async move {
            #[cfg(all(test, feature = "test-support"))]
            if let Some(base) = loopback.filter(|_| tls_pin.is_none()) {
                return device_approval::Request::create_saved_loopback(&origin, &base).await;
            }
            device_approval::Request::create_saved(&origin, tls_pin).await
        },
        device_approval::Request::wait_saved,
    )
    .await
}

async fn wait_for_access<
    T: Send + 'static,
    F: Future<Output = Result<T, device_approval::Error>> + Send,
>(
    updates: Updates,
    wake: rune::Waker,
    create: impl Future<Output = Result<device_approval::Request, device_approval::Error>>
    + Send
    + 'static,
    wait: impl FnOnce(device_approval::Request, Box<dyn Fn(bool) + Send>) -> F + Send + 'static,
) -> Result<T, device_approval::Error> {
    let (out, result) = bounded(1);
    // Keep creation alive long enough to cancel by proof if the screen closes before the reply.
    crate::platform::spawn(async move {
        let Updates { code, capacity } = updates;
        if code.is_closed() {
            return;
        }
        let response = match create.await {
            Ok(request) => {
                let approved = if code.send(request.code().to_owned()).await.is_ok() {
                    wake();
                    let notify = {
                        let wake = wake.clone();
                        Box::new(move |full| {
                            if capacity.swap(full, Ordering::Relaxed) != full {
                                wake();
                            }
                        })
                    };
                    codenomad_client::runtime::until_closed(&code, wait(request.clone(), notify))
                        .await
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
    if l.pin_mismatch_origin.as_deref() == Some(&origin)
        || l.connection
            .as_ref()
            .is_some_and(|b| b.client.tls_pin_mismatch())
    {
        return false;
    }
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
    let live_pin = l
        .connection
        .as_ref()
        .and_then(|b| b.client.tls_pin().cloned());
    let store_dir = l.pairing_store_dir();
    let pairing_dir = store_dir.clone();
    let out = l.access_request.begin();
    let wake = l.wake.clone();
    l.launch_job("remoteBrowse.pairingUnavailable", true, async move {
        let result = wait_for_access(
            out,
            wake,
            async move {
                let tls_pin = pin_for_origin(&origin, pairing_dir.as_deref(), live_pin);
                device_approval::Request::create(&origin, tls_pin).await
            },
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

pub(super) fn pin_for_origin(
    origin: &str,
    store_dir: Option<&std::path::Path>,
    live_pin: Option<codenomad_client::pairing::TlsPin>,
) -> Option<codenomad_client::pairing::TlsPin> {
    match crate::platform::paired_device::load_for_origin(store_dir, origin) {
        Some(saved) => saved.tls_pin,
        None => live_pin,
    }
}

fn cancel(s: &mut State, _: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut()
        && l.access_request.cancel_wait()
    {
        l.result = None;
        l.pending = false;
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
            .children(l.access_request.cancellable().then(|| {
                button_tx(
                    "cancel-device-access",
                    t("alertDialog.actions.cancel"),
                    false,
                    screen::action_tx(scope, cancel),
                )
            })),
    )
}
