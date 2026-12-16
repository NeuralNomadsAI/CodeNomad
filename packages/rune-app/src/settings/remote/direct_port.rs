//! Direct HTTPS port configuration state and controls inside Settings -> Remote Access -> Direct access.
use super::{
    ErrorText, Preferences, Remote,
    direct::{DirectAccess, FlightStamp},
};
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    settings::remote::{
        self, DEFAULT_DIRECT_HTTPS_PORT, DirectAccessMeta, parse_direct_https_port,
    },
};
use rune::{El, TextEdit, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole, form_controls, info_trigger,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

pub(super) struct DirectFlightGuard {
    pub(super) backend: Backend,
    expected_server: Option<String>,
    prepared_gen: u64,
    prepared_stream_epoch: u64,
    prefs_auth: std::sync::Arc<std::sync::atomic::AtomicU64>,
    prefs_gen: u64,
    #[cfg(mobile)]
    marker_gen: u64,
}

impl DirectFlightGuard {
    pub(super) fn new(prefs: &Preferences, backend: &Backend, flight_stamp: &FlightStamp) -> Self {
        Self {
            backend: backend.clone(),
            expected_server: flight_stamp.1.clone(),
            prepared_gen: flight_stamp.2,
            prepared_stream_epoch: flight_stamp.3,
            prefs_auth: prefs.authority_handle(),
            prefs_gen: flight_stamp.4,
            #[cfg(mobile)]
            marker_gen: crate::platform::storage::android_startup_generation(),
        }
    }

    pub(super) fn still_ok(&self) -> bool {
        self.prefs_auth.load(std::sync::atomic::Ordering::SeqCst) == self.prefs_gen
            && self.backend.client.drop_generation() == self.prepared_gen
            && self.backend.client.stream_drop_epoch() == self.prepared_stream_epoch
            && super::super::ServerOwner::backend_verified(&self.backend)
            && self
                .expected_server
                .as_deref()
                .is_none_or(|id| self.backend.client.server_identity() == Some(id))
    }

    pub(super) async fn attest(&self) -> bool {
        self.still_ok()
            && (!self.backend.client.tracks_server_attestation()
                || self.backend.attest_server().await.is_ok())
            && self.still_ok()
    }

    pub(super) async fn prepare(&self) -> bool {
        #[cfg(mobile)]
        let marker_ok =
            crate::platform::storage::persist_unconfirmed_preference_writes(self.marker_gen)
                .await
                .is_ok();
        #[cfg(not(mobile))]
        let marker_ok = true;
        marker_ok && self.attest().await
    }
}

type PortReply = remote::Result<(Option<u16>, Option<String>)>;

#[derive(Default)]
pub(super) struct DirectPort {
    pub(super) input: TextEdit,
    dirty: bool,
    confirmed: Option<(FlightStamp, Option<u16>)>,
    confirm_target: Option<Option<u16>>,
    flight: Option<(FlightStamp, Receiver<PortReply>)>,
    error: Option<ErrorText>,
    locked_info_open: bool,
}

fn normalize_port_target(port: Option<u16>) -> Option<u16> {
    port.filter(|&p| p != DEFAULT_DIRECT_HTTPS_PORT)
}

impl DirectPort {
    pub(super) fn in_flight(&self) -> bool {
        self.flight.is_some()
    }

    pub(super) fn close(&mut self) {
        *self = Self {
            confirmed: self.confirmed.take(),
            ..Self::default()
        };
    }

    pub(super) fn clear_pending_confirm(&mut self) {
        self.confirm_target = None;
    }

    pub(super) fn sync_from_meta(&mut self, stamp: &FlightStamp, meta: &DirectAccessMeta) {
        if let Some(saved) = meta.saved_https_port {
            self.confirmed = Some((stamp.clone(), saved));
            if !self.dirty && self.flight.is_none() {
                self.input = TextEdit::new(saved.map(|p| p.to_string()).unwrap_or_default());
            }
        } else {
            let previous = self.confirmed.take();
            self.confirmed = previous.filter(|(s, _)| meta.port_config_unavailable() && s == stamp);
            if !self.dirty && self.flight.is_none() {
                if let Some((_, saved)) = &self.confirmed {
                    self.input = TextEdit::new(saved.map(|p| p.to_string()).unwrap_or_default());
                } else if meta.remote_port_locked || !meta.local_request {
                    self.input =
                        TextEdit::new(meta.remote_port.map(|p| p.to_string()).unwrap_or_default());
                }
            }
        }
    }

    fn displayed_saved(&self, meta: &DirectAccessMeta) -> Option<Option<u16>> {
        if meta.remote_port_locked || !meta.local_request {
            return Some(meta.remote_port);
        }
        self.confirmed.as_ref().map(|(_, port)| *port)
    }

    pub(super) fn restart_needed(
        &self,
        meta: Option<&DirectAccessMeta>,
        meta_verified: bool,
    ) -> bool {
        if !meta_verified {
            return false;
        }
        let Some(meta) = meta else {
            return false;
        };
        if meta.remote_port_locked || !meta.local_request {
            return false;
        }
        let Some(active_target) = meta.remote_port_fallback_from.or(meta.remote_port) else {
            return false;
        };
        self.displayed_saved(meta)
            .is_some_and(|saved| saved.unwrap_or(DEFAULT_DIRECT_HTTPS_PORT) != active_target)
    }

    fn fallback_notice(
        &self,
        meta: Option<&DirectAccessMeta>,
        meta_verified: bool,
    ) -> Option<String> {
        if !meta_verified || self.restart_needed(meta, meta_verified) {
            return None;
        }
        let meta = meta?;
        let (Some(requested), Some(actual)) = (meta.remote_port_fallback_from, meta.remote_port)
        else {
            return None;
        };
        Some(
            t("remoteAccess.port.fallbackNotice")
                .replace("{requested}", &requested.to_string())
                .replace("{actual}", &actual.to_string()),
        )
    }

    fn request_save(&mut self, meta: Option<&DirectAccessMeta>) {
        let Some(meta) = meta else {
            return;
        };
        if meta.remote_port.is_none() || meta.remote_port_locked || !meta.local_request {
            return;
        }
        let Some(current_saved) = self.displayed_saved(meta) else {
            return;
        };
        let current_normalized = normalize_port_target(current_saved);
        match parse_direct_https_port(&self.input.text).map(normalize_port_target) {
            Ok(target) if target == current_normalized => {
                self.error = None;
                self.confirm_target = None;
                self.dirty = false;
            }
            Ok(target) => {
                self.error = None;
                self.confirm_target = Some(target);
            }
            Err(()) => {
                self.confirm_target = None;
                self.error = Some(ErrorText::Key("remoteAccess.port.error.invalid"));
            }
        }
    }

    pub(super) fn poll(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        meta: &mut Option<DirectAccessMeta>,
        #[cfg(mobile)] unconfirmed: &mut bool,
    ) -> (bool, bool) {
        let Some((flight_stamp, flight)) = &self.flight else {
            return (false, false);
        };
        match flight.try_recv() {
            Ok(result) => {
                let flight_stamp = flight_stamp.clone();
                self.flight = None;
                prefs.clear_direct_access_lock();
                let current =
                    backend.is_some_and(|b| DirectAccess::stamp_matches(prefs, b, &flight_stamp));
                let mut became_unverified = false;
                match result {
                    Ok((target, warning)) if current => {
                        #[cfg(mobile)]
                        {
                            *unconfirmed = false;
                        }
                        if let Some(meta) = meta {
                            meta.saved_https_port = Some(target);
                        }
                        self.confirmed = Some((flight_stamp, target));
                        self.dirty = false;
                        self.input =
                            TextEdit::new(target.map(|p| p.to_string()).unwrap_or_default());
                        self.error = warning.map(ErrorText::Raw);
                    }
                    Ok(_) => {
                        #[cfg(mobile)]
                        {
                            *unconfirmed = true;
                        }
                        became_unverified = true;
                        self.error = Some(ErrorText::Key("settings.preferenceSaveFailed"));
                    }
                    Err(err) => {
                        #[cfg(mobile)]
                        if !current || !matches!(err, remote::Error::Server(_)) {
                            *unconfirmed = true;
                        }
                        if !current {
                            became_unverified = true;
                        }
                        self.error = Some(if current {
                            ErrorText::from_remote(err, "settings.preferenceSaveFailed")
                        } else {
                            ErrorText::Key("settings.preferenceSaveFailed")
                        });
                    }
                }
                (true, became_unverified)
            }
            Err(_) if flight.is_closed() => {
                self.flight = None;
                #[cfg(mobile)]
                {
                    *unconfirmed = true;
                }
                prefs.clear_direct_access_lock();
                self.error = Some(ErrorText::Key("settings.preferenceSaveFailed"));
                (true, false)
            }
            Err(_) => (false, false),
        }
    }

    fn start_save(
        direct: &mut DirectAccess,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
        target: Option<u16>,
    ) {
        if direct.mutating(prefs)
            || direct.meta_in_flight()
            || !direct.form_matches_backend(prefs, backend)
            || !direct.meta.as_ref().is_some_and(|m| {
                m.remote_port.is_some()
                    && !m.remote_port_locked
                    && m.local_request
                    && m.saved_https_port.is_some()
            })
        {
            return;
        }
        direct.port.confirm_target = None;
        direct.port.error = None;
        let flight_stamp = DirectAccess::current_stamp(prefs, backend);
        let guard = DirectFlightGuard::new(prefs, backend, &flight_stamp);
        let (out, input) = bounded(1);
        let (lock_tx, lock_rx) = bounded::<()>(1);
        direct.port.flight = Some((flight_stamp, input));
        prefs.set_direct_access_lock(backend.client_id.clone(), lock_rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let result = if guard.prepare().await {
                match remote::set_https_port(&guard.backend, target).await {
                    Ok(warning) if guard.attest().await => Ok((target, warning)),
                    Ok(_) => Err(remote::Error::Transport),
                    Err(remote::Error::Server(msg)) if guard.attest().await => {
                        Err(remote::Error::Server(msg))
                    }
                    Err(remote::Error::Server(_)) => Err(remote::Error::Transport),
                    Err(err) => Err(err),
                }
            } else {
                Err(remote::Error::Transport)
            };
            drop(lock_tx);
            let _ = out.send(result).await;
            wake();
        });
    }

    pub(super) fn view<S: 'static>(
        direct: &DirectAccess,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> Option<El> {
        let meta = direct.meta.as_ref()?;
        meta.remote_port?;
        let loading = direct.meta_in_flight();
        let applying = direct.mutating(&shared.borrow());
        let saving = direct.port.flight.is_some();
        let locked = meta.remote_port_locked;
        let local_request = meta.local_request;
        let read_failed = direct.meta_verified && meta.port_config_unavailable();
        let editable = available
            && !loading
            && !applying
            && !locked
            && local_request
            && !read_failed
            && direct.meta_verified;
        let current_saved = direct.port.displayed_saved(meta);
        let has_change = current_saved.is_some_and(|saved| {
            parse_direct_https_port(&direct.port.input.text).map(normalize_port_target)
                != Ok(normalize_port_target(saved))
        });
        let label = t("remoteAccess.port.label");
        let placeholder = DEFAULT_DIRECT_HTTPS_PORT.to_string();

        let info = locked.then(|| {
            info_trigger::tip(
                label,
                t("remoteAccess.port.locked"),
                direct.port.locked_info_open,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.direct.port.locked_info_open = !state.direct.port.locked_info_open;
                    }
                },
            )
            .key("remote-https-port-locked-info")
        });

        let input = form_controls::build_text_input(
            layout::hinted_literal_field(&direct.port.input, &placeholder)
                .label(label)
                .input_mode(rune::InputMode::Numeric)
                .autofill(rune::Autofill::Off)
                .invalid(direct.port.error.is_some())
                .disabled(!editable)
                .on_edit(move |s: &mut S| &mut edit(s).direct.port.input)
                .on_change(move |s: &mut S, _| {
                    if let Some(state) = access(s) {
                        state.direct.port.dirty = true;
                        state.direct.port.error = None;
                        state.direct.port.confirm_target = None;
                    }
                })
                .on_submit(move |s: &mut S, _| {
                    if let Some(state) = access(s) {
                        let meta = state.direct.meta.clone();
                        state.direct.port.request_save(meta.as_ref());
                    }
                }),
        )
        .key("remote-https-port-input");

        let save = chrome::secondary_action(
            t(if saving {
                "remoteAccess.port.save.saving"
            } else {
                "remoteAccess.port.save.label"
            }),
            !editable || !has_change,
            move |s: &mut S| {
                if let Some(state) = access(s) {
                    let meta = state.direct.meta.clone();
                    state.direct.port.request_save(meta.as_ref());
                }
            },
        )
        .key("remote-https-port-save");

        let mut section = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::field_row(
                label,
                info,
                chrome::input_with_actions(input, [save]),
            ));

        if let Some(target) = direct.port.confirm_target {
            let confirm_shared = shared.clone();
            section = section.child(
                InlineConfirm::new("remote-port-confirm", t("remoteAccess.port.confirm.title"))
                    .heading(InlineConfirmHeading::Title)
                    .message(t("remoteAccess.port.confirm.message"))
                    .busy(applying)
                    .click_outside(false)
                    .focus_return("remote-https-port-save")
                    .cancel(
                        t("remoteAccess.listeningMode.restartConfirm.cancelLabel"),
                        move |s: &mut S| {
                            if let Some(state) = access(s) {
                                state.direct.port.confirm_target = None;
                            }
                        },
                    )
                    .cancel_key("remote-port-confirm-cancel")
                    .confirm_primary(t("alertDialog.actions.confirm"), move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = confirm_shared.borrow();
                        if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            Self::start_save(&mut state.direct, &prefs, backend, wake, target);
                        }
                    })
                    .confirm_key("remote-port-confirm-apply")
                    .confirm_disabled(!available || loading || !direct.meta_verified)
                    .build(),
            );
        }

        if let Some(notice) = direct
            .port
            .fallback_notice(direct.meta.as_ref(), direct.meta_verified)
        {
            section = section.child(
                text(notice)
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap(),
            );
        }

        if let Some(err) = &direct.port.error {
            section = section.child(rune_theme_codenomad::feedback::inline_error(err.as_str()));
        }

        Some(section)
    }
}
