use super::{DirectAccess, DirectChange, FlightStamp, Preferences, Remote};
use crate::strings::t;
use codenomad_client::settings::remote::{
    DEFAULT_DIRECT_HTTPS_PORT, DirectAccessMeta, ListeningMode, parse_direct_https_port,
};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, form_controls, info_trigger,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

impl DirectAccess {
    pub(super) fn show_port(&mut self, port: u16) {
        self.port_input = TextEdit::new(if port == DEFAULT_DIRECT_HTTPS_PORT {
            String::new()
        } else {
            port.to_string()
        });
        self.port_invalid = false;
    }

    fn port_changed(&self) -> bool {
        self.confirmed_port.as_ref().is_some_and(|(_, saved)| {
            parse_direct_https_port(&self.port_input.text)
                .map(|p| p.unwrap_or(DEFAULT_DIRECT_HTTPS_PORT))
                != Ok(*saved)
        })
    }

    pub(super) fn sync_port(&mut self, stamp: FlightStamp, meta: &DirectAccessMeta) {
        let keep_edit = self.meta.is_some()
            && self
                .confirmed_port
                .as_ref()
                .is_some_and(|(s, _)| *s == stamp)
            && self.port_changed();
        if meta.remote_port_locked || !meta.local_request || meta.remote_port.is_none() {
            self.confirmed_port = None;
            self.port_input =
                TextEdit::new(meta.remote_port.map(|p| p.to_string()).unwrap_or_default());
            self.port_invalid = false;
            return;
        }
        if let Some(port) = meta.saved_https_port {
            self.confirmed_port = Some((stamp, port));
        } else {
            self.confirmed_port = self.confirmed_port.take().filter(|(s, _)| *s == stamp);
        }
        if !keep_edit {
            self.show_port(
                self.confirmed_port
                    .as_ref()
                    .map_or(DEFAULT_DIRECT_HTTPS_PORT, |(_, p)| *p),
            );
        }
    }

    pub(super) fn port_restart_needed(&self) -> bool {
        let Some(meta) = &self.meta else { return false };
        self.confirmed_port.as_ref().is_some_and(|(_, saved)| {
            Some(*saved) != meta.remote_port_fallback_from.or(meta.remote_port)
        })
    }

    fn request_port_save(&mut self) {
        if !self.port_changed() {
            return;
        }
        self.change_error = None;
        let parsed = parse_direct_https_port(&self.port_input.text);
        self.port_invalid = parsed.is_err();
        self.confirm_change = parsed.ok().map(DirectChange::Port);
    }

    fn port_field<S: 'static>(
        &self,
        meta: &DirectAccessMeta,
        enabled: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let locked = meta.remote_port_locked;
        let editable = enabled && self.meta_verified && meta.saved_https_port.is_some();
        let saving = matches!(self.change_flight, Some((_, DirectChange::Port(_), _)));
        let has_change = self.port_changed();
        let label = t("remoteAccess.port.label");
        let placeholder = DEFAULT_DIRECT_HTTPS_PORT.to_string();

        let info = locked.then(|| {
            info_trigger::tip(
                label,
                t("remoteAccess.port.locked"),
                self.port_locked_info_open,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.direct.port_locked_info_open = !state.direct.port_locked_info_open;
                    }
                },
            )
            .key("remote-https-port-locked-info")
        });

        let input = form_controls::build_text_input(
            layout::hinted_literal_field(&self.port_input, &placeholder)
                .label(label)
                .input_mode(rune::InputMode::Numeric)
                .autofill(rune::Autofill::Off)
                .invalid(self.port_invalid)
                .disabled(!editable)
                .on_edit(move |s: &mut S| &mut edit(s).direct.port_input)
                .on_change(move |s: &mut S, _| {
                    if let Some(state) = access(s) {
                        state.direct.port_invalid = false;
                        if matches!(state.direct.confirm_change, Some(DirectChange::Port(_))) {
                            state.direct.confirm_change = None;
                        }
                    }
                })
                .on_submit(move |s: &mut S, _| {
                    if let Some(state) = access(s) {
                        state.direct.request_port_save();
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
                    state.direct.request_port_save();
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

        if self.meta_verified
            && let (Some(requested), Some(actual)) =
                (meta.remote_port_fallback_from, meta.remote_port)
        {
            let notice = t("remoteAccess.port.fallbackNotice")
                .replace("{requested}", &requested.to_string())
                .replace("{actual}", &actual.to_string());
            section = section.child(
                text(notice)
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap(),
            );
        }
        if self.port_invalid {
            section = section.child(rune_theme_codenomad::feedback::inline_error(t(
                "remoteAccess.port.error.invalid",
            )));
        }
        section
    }

    pub(super) fn listening_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let loading = self.meta_flight.is_some();
        let applying = self.mutating(&shared.borrow());
        let locked = self.meta.as_ref().is_some_and(|m| m.listening_locked);
        let local_request = self.meta.as_ref().is_none_or(|m| m.local_request);
        let mode = self.displayed_mode();
        let allow_external = mode == Some(ListeningMode::All);
        let read_failed = self.meta_verified
            && self
                .meta
                .as_ref()
                .is_some_and(|m| m.listening_config_unavailable() || m.port_config_unavailable());
        let refresh_shared = shared.clone();
        let refresh = chrome::secondary_action_icon(
            t(if read_failed {
                "sessionList.loadError.retry"
            } else {
                "remoteAccess.refresh"
            }),
            chrome::ActionIcon::Refresh,
            !available || loading || applying,
            move |s: &mut S| {
                let Some(state) = access(s) else { return };
                state.direct.password_error = None;
                let prefs = refresh_shared.borrow();
                if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.direct.refresh(&prefs, backend, wake);
                }
            },
        )
        .key("remote-access-refresh");

        let info = locked.then(|| {
            info_trigger::tip(
                t("remoteAccess.toggle.title"),
                t("remoteAccess.toggle.locked"),
                self.locked_info_open,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.direct.locked_info_open = !state.direct.locked_info_open;
                    }
                },
            )
            .key("remote-listening-locked-info")
        });
        let next_mode = if allow_external {
            ListeningMode::Local
        } else {
            ListeningMode::All
        };
        let switch = rune_theme_codenomad::selection_controls::Switch::new(
            t("remoteAccess.toggle.title"),
            allow_external,
        )
        .disabled(
            !available
                || loading
                || applying
                || locked
                || !local_request
                || read_failed
                || !self.meta_verified
                || self.meta.is_none(),
        )
        .on_toggle(move |s: &mut S| {
            if let Some(state) = access(s) {
                state.direct.disclosure_override = Some(true);
                state.direct.change_error = None;
                state.direct.confirm_change = Some(DirectChange::Mode(next_mode));
            }
        })
        .build()
        .key("remote-listening-mode-switch");

        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "shield-check",
                t("remoteAccess.sections.listeningMode.label"),
                Some(refresh),
            ))
            .children(mode.map(|_| {
                chrome::setting_row_with_info(t("remoteAccess.toggle.title"), info, switch)
            }));

        if read_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.info.connectivity.loadFailed",
            )));
        }

        if locked && let Some(host) = self.meta.as_ref().and_then(|m| m.host.as_deref()) {
            card = card.child(
                text(t("remoteAccess.toggle.caption.locked").replace("{host}", host))
                    .text_role(TextRole::Small)
                    .wrap(),
            );
        }
        if let Some(meta) = self
            .meta
            .as_ref()
            .filter(|m| m.local_request && m.remote_port.is_some())
        {
            card =
                card.child(self.port_field(meta, available && !loading && !applying, access, edit));
        }
        if let Some(target) = self.confirm_change {
            let (title_key, message_key, focus) = match target {
                DirectChange::Mode(mode) => (
                    if mode == ListeningMode::All {
                        "remoteAccess.listeningMode.restartConfirm.title.all"
                    } else {
                        "remoteAccess.listeningMode.restartConfirm.title.local"
                    },
                    "remoteAccess.restart.errorManual",
                    "remote-listening-mode-switch",
                ),
                DirectChange::Port(_) => (
                    "remoteAccess.port.confirm.title",
                    "remoteAccess.port.confirm.message",
                    "remote-https-port-save",
                ),
            };
            let confirm_shared = shared.clone();
            card = card.child(
                InlineConfirm::new("remote-listening-confirm", t(title_key))
                    .heading(InlineConfirmHeading::Title)
                    .message(t(message_key))
                    .busy(applying)
                    .click_outside(false)
                    .focus_return(focus)
                    .cancel(
                        t("remoteAccess.listeningMode.restartConfirm.cancelLabel"),
                        move |s: &mut S| {
                            if let Some(state) = access(s) {
                                state.direct.confirm_change = None;
                            }
                        },
                    )
                    .cancel_key("remote-listening-confirm-cancel")
                    .confirm_primary(t("alertDialog.actions.confirm"), move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = confirm_shared.borrow();
                        if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state.direct.start_change(&prefs, backend, wake, target);
                        }
                    })
                    .confirm_key("remote-listening-confirm-apply")
                    .confirm_disabled(!available || loading || !self.meta_verified)
                    .build(),
            );
        }
        if let Some(err) = &self.change_error {
            card = card.child(rune_theme_codenomad::feedback::inline_error(err.as_str()));
        }
        if self.restart_needed() {
            card = card.child(
                text(t("remoteAccess.restart.errorManual"))
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap(),
            );
        }
        chrome::card(card)
    }
}
