//! View builder for the host-only native Telegram bridge disclosure inside Settings -> Remote Access.
use super::{Action, Confirm, Preferences, Remote, TelegramBridge, chats_view::chat_picker_label};
use crate::strings::t;
use codenomad_client::telegram::{TelegramStatus, UpdateConfigRequest};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback, form_controls, info_trigger,
    layout::{self, Layout},
    selection_controls::Switch,
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

fn status_presentation(status: &TelegramStatus) -> (&'static str, &'static str, String, bool) {
    let subtitle = if status.configured {
        match (
            status.bot_username.as_deref(),
            status.masked_token.as_deref(),
        ) {
            (Some(user), Some(mask)) => format!("@{user} · {mask}"),
            (Some(user), None) => format!("@{user}"),
            (None, Some(mask)) => mask.to_owned(),
            (None, None) => t("remoteControl.telegram.state.configured").to_owned(),
        }
    } else {
        t("remoteControl.telegram.state.notConfiguredSubtitle").to_owned()
    };
    let (tone, key) = if !status.configured {
        ("stopped", "remoteControl.telegram.state.notConfigured")
    } else if !status.enabled {
        ("stopped", "remoteControl.telegram.state.paused")
    } else if status.last_error.is_some() {
        ("error", "remoteControl.telegram.state.error")
    } else if status.running {
        ("connected", "remoteControl.telegram.state.connected")
    } else {
        ("connecting", "remoteControl.telegram.state.connecting")
    };
    (tone, key, subtitle, status.configured)
}

impl TelegramBridge {
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> Option<El> {
        if self.hidden_unavailable || (self.status.is_none() && self.read_error.is_none()) {
            return None;
        }
        let open = self
            .disclosure_override
            .unwrap_or_else(|| self.is_configured_or_enabled());
        let body = col()
            .full_width()
            .separate(Space::Md)
            .child(self.bot_card(shared, available, layers, access, edit))
            .children(
                self.status
                    .as_ref()
                    .filter(|s| s.configured)
                    .map(|status| self.pairing_and_chats_card(status, shared, available, access)),
            );
        Some(
            chrome::disclosure(
                t("remoteControl.telegram.title"),
                open,
                body,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        let currently_open = state
                            .telegram
                            .disclosure_override
                            .unwrap_or_else(|| state.telegram.is_configured_or_enabled());
                        let next_open = !currently_open;
                        state.telegram.disclosure_override = Some(next_open);
                        if !next_open {
                            state.telegram.token_form_open = false;
                            state.telegram.wipe_token_field();
                            state.telegram.confirm = None;
                            state.telegram.default_chat_open = false;
                        }
                    }
                },
            )
            .key("remote-telegram-disclosure"),
        )
    }

    fn bot_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let busy = self.busy();
        let ready = available && !busy && self.status_verified && !self.needs_read;
        let refresh_shared = shared.clone();
        let refresh = chrome::refresh_icon_button(
            t("remoteControl.refresh"),
            !available || busy,
            move |s: &mut S| {
                let Some(state) = access(s) else { return };
                let prefs = refresh_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.telegram.explicit_refresh(&prefs, &backend, wake);
                }
            },
        )
        .key("remote-telegram-refresh");

        let info = info_trigger::tip(
            t("remoteControl.telegram.title"),
            t("remoteControl.telegram.info"),
            self.info_open,
            move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.telegram.info_open = !state.telegram.info_open;
                }
            },
        )
        .key("remote-telegram-info");

        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "network",
                t("remoteControl.telegram.bot.title"),
                Some(refresh),
            ));

        if let Some(status) = &self.status {
            let (tone, state_key, subtitle, mono) = status_presentation(status);
            card = card.child(chrome::remote_status_card_with_key(
                "remote-telegram-status-card",
                tone,
                t(state_key),
                Some(info),
                &subtitle,
                mono,
                None,
                status.last_error.as_deref().map(feedback::inline_error),
            ));

            let mut actions = layout::action_row().child(
                chrome::secondary_action(
                    t(if self.token_form_open {
                        "remoteAccess.password.actions.cancel"
                    } else if status.configured {
                        "remoteControl.telegram.bot.replaceToken"
                    } else {
                        "remoteControl.telegram.bot.configure"
                    }),
                    !ready,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.telegram.token_form_open = !state.telegram.token_form_open;
                            state.telegram.confirm = None;
                            if !state.telegram.token_form_open {
                                state.telegram.wipe_token_field();
                            }
                        }
                    },
                )
                .key("remote-telegram-token-toggle"),
            );
            if status.configured {
                actions = actions.child(
                    chrome::secondary_action(
                        t("remoteControl.telegram.bot.remove"),
                        !ready,
                        move |s: &mut S| {
                            if let Some(state) = access(s) {
                                state.telegram.token_form_open = false;
                                state.telegram.wipe_token_field();
                                state.telegram.confirm = Some(Confirm::DeleteConfig);
                            }
                        },
                    )
                    .key("remote-telegram-delete-open"),
                );
            }
            card = card.child(actions);

            if self.token_form_open {
                card = card.child(self.token_form(shared, ready, access, edit));
            }

            if self.confirm == Some(Confirm::DeleteConfig) {
                let delete_shared = shared.clone();
                card = card.child(
                    InlineConfirm::new(
                        "remote-telegram-delete-confirm",
                        t("remoteControl.telegram.bot.removeConfirmTitle"),
                    )
                    .heading(InlineConfirmHeading::Title)
                    .message(t("remoteControl.telegram.bot.removeConfirmBody"))
                    .busy(busy)
                    .click_outside(false)
                    .focus_return("remote-telegram-delete-open")
                    .cancel(
                        t("remoteAccess.password.actions.cancel"),
                        move |s: &mut S| {
                            if let Some(state) = access(s) {
                                state.telegram.confirm = None;
                            }
                        },
                    )
                    .cancel_key("remote-telegram-delete-cancel")
                    .confirm_danger(t("remoteControl.telegram.bot.remove"), move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = delete_shared.borrow();
                        if let Some(backend) = state.local_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state
                                .telegram
                                .start(&prefs, &backend, wake, Action::DeleteConfig);
                        }
                    })
                    .confirm_key("remote-telegram-delete-apply")
                    .confirm_disabled(!ready)
                    .build(),
                );
            }

            if status.configured {
                card = card.child(self.toggles_block(status, shared, ready, layers, access));
            }
        } else if self.read_flight.is_some() {
            card = card.child(rune_theme_codenomad::loading::status(t("rune.loading")));
        }

        if let Some(err) = self.error.or(self.read_error) {
            card = card.child(feedback::inline_error(t(err)));
        }

        chrome::card(card)
    }

    fn token_form<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let saving = self.write_flight.is_some();
        let label = t("remoteControl.telegram.bot.tokenLabel");
        let submit_shared = shared.clone();
        let save_shared = shared.clone();
        let token_input = form_controls::build_text_input(
            layout::hinted_field(
                &self.token,
                t("remoteControl.telegram.bot.tokenPlaceholder"),
            )
            .label(label)
            .secure()
            .autofill(rune::Autofill::NewPassword)
            .disabled(saving)
            .on_edit(move |s: &mut S| &mut edit(s).telegram.token)
            .on_submit(move |s: &mut S, _| {
                if !ready {
                    return;
                }
                let Some(state) = access(s) else { return };
                let prefs = submit_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.telegram.submit_token(&prefs, &backend, wake);
                }
            }),
        )
        .literal_direction()
        .key("remote-telegram-token-input");

        col()
            .full_width()
            .separate(Space::Sm)
            .child(form_controls::labeled_field(label, token_input))
            .children(self.token_error.map(|k| feedback::inline_error(t(k))))
            .child(
                chrome::trailing_action_row().child(
                    chrome::primary_action(
                        t(if saving {
                            "remoteControl.telegram.bot.verifying"
                        } else {
                            "remoteControl.telegram.bot.saveToken"
                        }),
                        !ready,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = save_shared.borrow();
                            if let Some(backend) = state.local_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.telegram.submit_token(&prefs, &backend, wake);
                            }
                        },
                    )
                    .key("remote-telegram-token-save"),
                ),
            )
    }

    fn toggles_block<S: 'static>(
        &self,
        status: &TelegramStatus,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let next_enabled = !status.enabled;
        let enable_shared = shared.clone();
        let enable_switch = Switch::new(t("remoteControl.telegram.enabled.label"), status.enabled)
            .disabled(!ready)
            .on_toggle(move |s: &mut S| {
                let Some(state) = access(s) else { return };
                let prefs = enable_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.telegram.start(
                        &prefs,
                        &backend,
                        wake,
                        Action::UpdateConfig(UpdateConfigRequest {
                            enabled: Some(next_enabled),
                            ..UpdateConfigRequest::default()
                        }),
                    );
                }
            })
            .build()
            .key("remote-telegram-enabled-switch");

        let next_auto = !status.auto_mirror_new_threads;
        let auto_shared = shared.clone();
        let auto_switch = Switch::new(
            t("remoteControl.telegram.autoMirror.label"),
            status.auto_mirror_new_threads,
        )
        .disabled(!ready)
        .on_toggle(move |s: &mut S| {
            let Some(state) = access(s) else { return };
            let prefs = auto_shared.borrow();
            if let Some(backend) = state.local_backend(&prefs).cloned()
                && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
            {
                state.telegram.start(
                    &prefs,
                    &backend,
                    wake,
                    Action::UpdateConfig(UpdateConfigRequest {
                        auto_mirror_new_threads: Some(next_auto),
                        ..UpdateConfigRequest::default()
                    }),
                );
            }
        })
        .build()
        .key("remote-telegram-automirror-switch");

        let mut block = col()
            .full_width()
            .separate(Space::Xs)
            .child(chrome::setting_row_with_info(
                t("remoteControl.telegram.enabled.label"),
                None,
                enable_switch,
            ))
            .child(chrome::setting_row_with_info(
                t("remoteControl.telegram.autoMirror.label"),
                None,
                auto_switch,
            ));

        if !status.paired_chats.is_empty() {
            let none_label = t("remoteControl.telegram.defaultChat.none").to_owned();
            let mut option_entries: Vec<(String, Option<i64>)> =
                Vec::with_capacity(status.paired_chats.len() + 1);
            option_entries.push((none_label, None));
            for chat in &status.paired_chats {
                option_entries.push((chat_picker_label(chat), Some(chat.chat_id)));
            }
            let current_idx = option_entries
                .iter()
                .position(|(_, id)| *id == status.default_chat_id)
                .unwrap_or(0);
            let current_label = option_entries[current_idx].0.as_str();
            let option_refs: Vec<&str> = option_entries.iter().map(|(l, _)| l.as_str()).collect();
            let pick_shared = shared.clone();
            let choices = option_entries.clone();
            let picker = chrome::wide_stepping_picker(
                "remote-telegram-default-chat",
                t("remoteControl.telegram.defaultChat.label"),
                &option_refs,
            )
            .current(Some(current_label))
            .disabled(!ready)
            .open(self.default_chat_open && ready)
            .on_toggle(move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.telegram.default_chat_open = !state.telegram.default_chat_open;
                }
            })
            .on_close(move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.telegram.default_chat_open = false;
                }
            })
            .on_choose(move |s: &mut S, chosen, _| {
                let Some(state) = access(s) else { return };
                state.telegram.default_chat_open = false;
                let Some((_, target_chat)) = choices.iter().find(|(label, _)| label == chosen)
                else {
                    return;
                };
                let prefs = pick_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.telegram.start(
                        &prefs,
                        &backend,
                        wake,
                        Action::UpdateConfig(UpdateConfigRequest {
                            default_chat_id: Some(*target_chat),
                            ..UpdateConfigRequest::default()
                        }),
                    );
                }
            });
            block = block.child(chrome::picker_row(
                t("remoteControl.telegram.defaultChat.label"),
                None,
                chrome::build_stacked_picker(picker, layers),
            ));
        }

        block
    }
}
