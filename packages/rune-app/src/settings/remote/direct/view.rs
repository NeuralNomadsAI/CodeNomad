use super::{DirectAccess, ErrorText, Preferences, Remote};
use crate::strings::t;
use codenomad_client::settings::remote::{DirectAccessMeta, DirectSetting, ListeningMode};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, form_controls, info_trigger,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

impl DirectAccess {
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let allow_external = self.allow_external();
        let open = self.disclosure_override.unwrap_or(allow_external);
        let body = col()
            .full_width()
            .separate(Space::Md)
            .child(self.listening_card(shared, available, access, edit))
            .child(self.password_card(shared, available, access, edit))
            .child(self.addresses_card(shared, available, access));
        chrome::disclosure(
            t("remoteAccess.direct.title"),
            open,
            body,
            move |s: &mut S| {
                if let Some(state) = access(s) {
                    let currently_open = state
                        .direct
                        .disclosure_override
                        .unwrap_or_else(|| state.direct.allow_external());
                    state.direct.disclosure_override = Some(!currently_open);
                }
            },
        )
    }

    fn listening_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let loading = self.meta_flight.is_some();
        let applying = self.mutating(&shared.borrow());
        let locked = self.meta.as_ref().is_some_and(|m| m.listening_locked);
        let mode = self.displayed_mode();
        let allow_external = mode == Some(ListeningMode::All);
        let read_failed = self.meta_verified
            && self
                .meta
                .as_ref()
                .is_some_and(DirectAccessMeta::listening_config_unavailable);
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
                if let Some(backend) = state.active_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.direct.refresh(&prefs, &backend, wake);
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
        let disabled = !available
            || loading
            || applying
            || locked
            || read_failed
            || !self.meta_verified
            || self.meta.is_none();
        let switch = rune_theme_codenomad::selection_controls::Switch::new(
            t("remoteAccess.toggle.title"),
            allow_external,
        )
        .disabled(disabled)
        .on_toggle(move |s: &mut S| {
            if let Some(state) = access(s) {
                state.direct.disclosure_override = Some(true);
                state.direct.mode_error = None;
                state.direct.confirm_mode = Some(next_mode);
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
            }))
            .children(
                mode.filter(|_| !locked)
                    .map(|_| self.port_field(shared, disabled, access, edit)),
            );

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
        if let Some(target) = self.confirm_mode {
            let title_key = if target == ListeningMode::All {
                "remoteAccess.listeningMode.restartConfirm.title.all"
            } else {
                "remoteAccess.listeningMode.restartConfirm.title.local"
            };
            let confirm_shared = shared.clone();
            card = card.child(
                InlineConfirm::new("remote-listening-confirm", t(title_key))
                    .heading(InlineConfirmHeading::Title)
                    .message(t("remoteAccess.restart.errorManual"))
                    .busy(applying)
                    .click_outside(false)
                    .focus_return("remote-listening-mode-switch")
                    .cancel(
                        t("remoteAccess.listeningMode.restartConfirm.cancelLabel"),
                        move |s: &mut S| {
                            if let Some(state) = access(s) {
                                state.direct.confirm_mode = None;
                            }
                        },
                    )
                    .cancel_key("remote-listening-confirm-cancel")
                    .confirm_primary(t("alertDialog.actions.confirm"), move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = confirm_shared.borrow();
                        if let Some(backend) = state.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state.direct.start_setting(
                                &prefs,
                                &backend,
                                wake,
                                DirectSetting::ListeningMode(target),
                            );
                        }
                    })
                    .confirm_key("remote-listening-confirm-apply")
                    .confirm_disabled(!available || loading || !self.meta_verified)
                    .build(),
            );
        }
        let restarting = self.restart_flight.is_some();
        if restarting || self.restart_needed() {
            card = card.child(
                text(t(if restarting {
                    "settings.info.server.restarting"
                } else {
                    "remoteAccess.restart.errorManual"
                }))
                .text_role(TextRole::Small)
                .role("status")
                .wrap(),
            );
        }
        if !restarting
            && self.restart_needed()
            && self.meta.as_ref().is_some_and(|meta| meta.can_restart)
        {
            let restart_shared = shared.clone();
            card = card.child(
                layout::action_row().child(
                    chrome::secondary_action(
                        t("settings.info.server.restart"),
                        !available || loading || applying,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = restart_shared.borrow();
                            if let Some(backend) = state.active_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.direct.start_restart(&prefs, &backend, wake);
                            }
                        },
                    )
                    .key("remote-server-restart"),
                ),
            );
        }
        if let Some(err) = &self.mode_error {
            card = card.child(rune_theme_codenomad::feedback::inline_error(err.as_str()));
        }
        chrome::card(card)
    }

    fn password_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "shield-check",
                t("remoteAccess.sections.serverPassword.label"),
                None,
            ));

        let Some(auth) = self.auth.as_ref().filter(|a| a.authenticated) else {
            let message = self
                .auth_error
                .as_ref()
                .map(ErrorText::as_str)
                .unwrap_or_else(|| t("remoteAccess.authStatus.unavailable"));
            return chrome::card(
                card.child(text(message).text_role(TextRole::Small).wrap())
                    .children(
                        self.password_error
                            .as_ref()
                            .map(|err| rune_theme_codenomad::feedback::inline_error(err.as_str())),
                    ),
            );
        };

        let username = auth.username.as_deref().unwrap_or("codenomad");
        let saving = self.password_flight.is_some();
        let mutating = self.mutating(&shared.borrow());
        let username_line = text(t("remoteAccess.username").replace("{username}", username))
            .text_role(TextRole::Small)
            .wrap();
        let toggle_action = {
            let toggle_label = t(if self.password_form_open {
                "remoteAccess.password.actions.cancel"
            } else if auth.password_user_provided {
                "remoteAccess.password.actions.change"
            } else {
                "remoteAccess.password.actions.set"
            });
            chrome::secondary_action(
                toggle_label,
                !available || mutating || !self.meta_verified,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.direct.password_form_open = !state.direct.password_form_open;
                        state.direct.password_error = None;
                        if !state.direct.password_form_open {
                            state.direct.wipe_password_fields();
                        }
                    }
                },
            )
            .key("remote-password-toggle")
        };
        card = card.child(chrome::remote_summary_row(
            [username_line],
            Some(toggle_action),
        ));

        if self.password_form_open {
            let new_label = t("remoteAccess.password.form.newPassword");
            let confirm_label = t("remoteAccess.password.form.confirmPassword");
            let submit_shared = shared.clone();
            let save_shared = shared.clone();
            let password_input = form_controls::build_text_input(
                layout::hinted_field(&self.password, t("remoteAccess.password.form.placeholder"))
                    .label(new_label)
                    .secure()
                    .autofill(rune::Autofill::NewPassword)
                    .disabled(saving)
                    .on_edit(move |s: &mut S| &mut edit(s).direct.password),
            )
            .literal_direction()
            .key("remote-password-new");
            let confirm_input = form_controls::build_text_input(
                layout::literal_field(&self.confirm)
                    .label(confirm_label)
                    .secure()
                    .autofill(rune::Autofill::NewPassword)
                    .disabled(saving)
                    .on_edit(move |s: &mut S| &mut edit(s).direct.confirm)
                    .on_submit(move |s: &mut S, _| {
                        let Some(state) = access(s) else { return };
                        let prefs = submit_shared.borrow();
                        if let Some(backend) = state.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state.direct.submit_password(&prefs, &backend, wake);
                        }
                    }),
            )
            .key("remote-password-confirm");

            card = card
                .child(form_controls::labeled_field(new_label, password_input))
                .child(form_controls::labeled_field(confirm_label, confirm_input))
                .children(
                    self.password_error
                        .as_ref()
                        .map(|err| rune_theme_codenomad::feedback::inline_error(err.as_str())),
                )
                .child(
                    chrome::trailing_action_row().child(
                        chrome::primary_action(
                            t(if saving {
                                "remoteAccess.password.save.saving"
                            } else {
                                "remoteAccess.password.save.label"
                            }),
                            !available || mutating || !self.meta_verified,
                            move |s: &mut S| {
                                let Some(state) = access(s) else { return };
                                let prefs = save_shared.borrow();
                                if let Some(backend) = state.active_backend(&prefs).cloned()
                                    && let Some(wake) =
                                        prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                {
                                    state.direct.submit_password(&prefs, &backend, wake);
                                }
                            },
                        )
                        .key("remote-password-save"),
                    ),
                );
        }

        chrome::card(card)
    }
}
