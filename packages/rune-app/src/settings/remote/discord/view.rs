//! View builder for the host-only native Discord bridge disclosure inside Settings -> Remote Access.
use super::{
    Action, Confirm, DiscordBridge, Preferences, Remote, bridge_state,
    channels_view::channel_picker_label,
};
use crate::strings::t;
use codenomad_client::discord::{DiscordStatus, UpdateConfigRequest};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback, form_controls, info_trigger,
    layout::{self, Layout},
    select::SelectOption,
    selection_controls::Switch,
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

const DISCORD_PORTAL_URL: &str = "https://discord.com/developers/applications";

fn status_presentation(status: &DiscordStatus) -> (&'static str, &'static str, String, bool) {
    let subtitle = if status.configured {
        match (
            status.bot_username.as_deref(),
            status.masked_token.as_deref(),
        ) {
            (Some(user), Some(mask)) => format!("@{user} · {mask}"),
            (Some(user), None) => format!("@{user}"),
            (None, Some(mask)) => mask.to_owned(),
            (None, None) => t("remoteControl.discord.state.configured").to_owned(),
        }
    } else {
        t("remoteControl.discord.state.notConfiguredSubtitle").to_owned()
    };
    let (tone, key, _) = bridge_state(status);
    (tone, key, subtitle, status.configured)
}

fn collapsed_badge(
    status: Option<&DiscordStatus>,
    read_error: Option<&'static str>,
) -> Option<(&'static str, bool)> {
    if read_error.is_some() {
        return Some((t("remoteControl.discord.state.error"), true));
    }
    let status = status?;
    if !status.configured {
        return None;
    }
    let (_, key, warning) = bridge_state(status);
    Some((t(key), warning))
}

impl DiscordBridge {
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
        let configured = self.status.as_ref().is_some_and(|s| s.configured);
        let show_pairing = self.status.as_ref().is_some_and(|s| {
            s.configured
                && (s.paired_channels.is_empty()
                    || self.pairing_code.is_some()
                    || s.active_pairing.is_some())
        });
        let show_threads = self
            .status
            .as_ref()
            .is_some_and(|s| s.configured && !s.paired_channels.is_empty());

        let mut body = col()
            .full_width()
            .separate(Space::Md)
            .child(self.bot_card(shared, available, access, edit));
        if let Some(status) = &self.status {
            if show_pairing {
                body = body.child(self.pairing_card(status, shared, available, access));
            }
            if show_threads {
                body = body.child(self.threads_card(status, shared, available, layers, access));
            }
            if configured {
                body = body.child(
                    self.advanced_disclosure(status, shared, available, layers, access, edit),
                );
            }
        }

        let badge = collapsed_badge(self.status.as_ref(), self.read_error);
        let badges: &[(&str, bool)] = match &badge {
            Some(b) => std::slice::from_ref(b),
            None => &[],
        };
        let title = t("remoteControl.discord.title");
        let a11y_label = match badge {
            Some((label, _)) => format!("{title} · {label}"),
            None => title.to_owned(),
        };
        Some(
            chrome::disclosure_with_badges(
                &a11y_label,
                title,
                badges,
                open,
                body,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        let currently_open = state
                            .discord
                            .disclosure_override
                            .unwrap_or_else(|| state.discord.is_configured_or_enabled());
                        let next_open = !currently_open;
                        state.discord.disclosure_override = Some(next_open);
                        if !next_open {
                            state.discord.info_open = false;
                            state.discord.token_form_open = false;
                            state.discord.wipe_token_field();
                            state.discord.confirm = None;
                            state.discord.default_channel_open = false;
                            state.discord.thread_picker_open = false;
                            state.discord.advanced_open = false;
                        }
                    }
                },
            )
            .key("remote-discord-disclosure"),
        )
    }

    fn bot_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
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
                    state.discord.explicit_refresh(&prefs, &backend, wake);
                }
            },
        )
        .key("remote-discord-refresh");

        let info = info_trigger::tip(
            t("remoteControl.discord.title"),
            t("remoteControl.discord.info"),
            self.info_open,
            move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.discord.info_open = !state.discord.info_open;
                }
            },
        )
        .key("remote-discord-info");

        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "network",
                t("remoteControl.discord.bot.title"),
                Some(refresh),
            ));

        if let Some(status) = &self.status {
            let (tone, state_key, subtitle, mono) = status_presentation(status);
            card = card.child(chrome::remote_status_card_with_key(
                "remote-discord-status-card",
                tone,
                t(state_key),
                Some(info),
                &subtitle,
                mono,
                None,
                status.last_error.as_deref().map(feedback::inline_error),
            ));

            if !status.configured {
                card = card
                    .child(
                        layout::action_row().child(
                            chrome::secondary_action_tx(
                                t("remoteControl.discord.bot.openPortal"),
                                false,
                                move |_: &mut S, tx| {
                                    crate::links::open_external(DISCORD_PORTAL_URL, tx);
                                },
                            )
                            .key("remote-discord-portal"),
                        ),
                    )
                    .child(self.token_form(shared, ready, access, edit));
            } else if status.last_error.is_some() && !self.advanced_open {
                card = card.child(
                    layout::action_row().child(
                        chrome::secondary_action(
                            t(if self.token_form_open {
                                "remoteAccess.password.actions.cancel"
                            } else {
                                "remoteControl.discord.bot.replaceToken"
                            }),
                            !ready,
                            move |s: &mut S| {
                                if let Some(state) = access(s) {
                                    state.discord.token_form_open = !state.discord.token_form_open;
                                    state.discord.confirm = None;
                                    if !state.discord.token_form_open {
                                        state.discord.wipe_token_field();
                                    }
                                }
                            },
                        )
                        .key("remote-discord-token-toggle"),
                    ),
                );
                if self.token_form_open {
                    card = card.child(self.token_form(shared, ready, access, edit));
                }
            }
        } else if self.read_flight.is_some() {
            card = card.child(rune_theme_codenomad::loading::status(t("rune.loading")));
        }

        if let Some(err) = self.error.or(self.read_error) {
            card = card.child(feedback::inline_error(t(err)));
        }

        chrome::card(card)
    }

    fn advanced_disclosure<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let busy = self.busy();
        let ready = available && !busy && self.status_verified && !self.needs_read;
        let mut inner = col()
            .full_width()
            .separate(Space::Sm)
            .child(self.toggles_block(status, shared, ready, layers, access))
            .child(self.paired_channels_block(status, shared, ready, access));

        let mut bot_actions = layout::action_row()
            .child(
                chrome::secondary_action(
                    t(if self.token_form_open {
                        "remoteAccess.password.actions.cancel"
                    } else {
                        "remoteControl.discord.bot.replaceToken"
                    }),
                    !ready,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.discord.token_form_open = !state.discord.token_form_open;
                            state.discord.confirm = None;
                            if !state.discord.token_form_open {
                                state.discord.wipe_token_field();
                            }
                        }
                    },
                )
                .key("remote-discord-token-toggle"),
            )
            .child(
                chrome::secondary_action(
                    t("remoteControl.discord.bot.remove"),
                    !ready,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.discord.token_form_open = false;
                            state.discord.wipe_token_field();
                            state.discord.confirm = Some(Confirm::DeleteConfig);
                        }
                    },
                )
                .key("remote-discord-delete-open"),
            );
        if self.token_form_open {
            bot_actions = bot_actions.child(
                chrome::secondary_action_tx(
                    t("remoteControl.discord.bot.openPortal"),
                    false,
                    move |_: &mut S, tx| {
                        crate::links::open_external(DISCORD_PORTAL_URL, tx);
                    },
                )
                .key("remote-discord-portal"),
            );
        }
        inner = inner.child(bot_actions);

        if self.token_form_open {
            inner = inner.child(self.token_form(shared, ready, access, edit));
        }

        if self.confirm == Some(Confirm::DeleteConfig) {
            let delete_shared = shared.clone();
            inner = inner.child(
                InlineConfirm::new(
                    "remote-discord-delete-confirm",
                    t("remoteControl.discord.bot.removeConfirmTitle"),
                )
                .heading(InlineConfirmHeading::Title)
                .message(t("remoteControl.discord.bot.removeConfirmBody"))
                .busy(busy)
                .click_outside(false)
                .focus_return("remote-discord-delete-open")
                .cancel(
                    t("remoteAccess.password.actions.cancel"),
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.discord.confirm = None;
                        }
                    },
                )
                .cancel_key("remote-discord-delete-cancel")
                .confirm_danger(t("remoteControl.discord.bot.remove"), move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = delete_shared.borrow();
                    if let Some(backend) = state.local_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state
                            .discord
                            .start(&prefs, &backend, wake, Action::DeleteConfig);
                    }
                })
                .confirm_key("remote-discord-delete-apply")
                .confirm_disabled(!ready)
                .build(),
            );
        }

        chrome::disclosure(
            t("remoteControl.discord.advanced.title"),
            self.advanced_open,
            chrome::card(inner),
            move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.discord.advanced_open = !state.discord.advanced_open;
                    if !state.discord.advanced_open {
                        state.discord.default_channel_open = false;
                        state.discord.token_form_open = false;
                        state.discord.wipe_token_field();
                        state.discord.confirm = None;
                    }
                }
            },
        )
        .key("remote-discord-advanced")
    }

    fn token_form<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let saving = self.write_flight.is_some();
        let label = t("remoteControl.discord.bot.tokenLabel");
        let submit_shared = shared.clone();
        let save_shared = shared.clone();
        let token_input = form_controls::build_text_input(
            layout::hinted_literal_field(
                &self.token,
                t("remoteControl.discord.bot.tokenPlaceholder"),
            )
            .label(label)
            .secure()
            .autofill(rune::Autofill::NewPassword)
            .invalid(self.token_error.is_some())
            .disabled(saving)
            .on_edit(move |s: &mut S| &mut edit(s).discord.token)
            .on_submit(move |s: &mut S, _| {
                if !ready {
                    return;
                }
                let Some(state) = access(s) else { return };
                let prefs = submit_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.discord.submit_token(&prefs, &backend, wake);
                }
            }),
        )
        .key("remote-discord-token-input");

        col()
            .full_width()
            .separate(Space::Sm)
            .child(form_controls::labeled_field(label, token_input))
            .children(self.token_error.map(|k| feedback::inline_error(t(k))))
            .child(
                chrome::trailing_action_row().child(
                    chrome::primary_action(
                        t(if saving {
                            "remoteControl.discord.bot.verifying"
                        } else {
                            "remoteControl.discord.bot.saveToken"
                        }),
                        !ready,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = save_shared.borrow();
                            if let Some(backend) = state.local_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.discord.submit_token(&prefs, &backend, wake);
                            }
                        },
                    )
                    .key("remote-discord-token-save"),
                ),
            )
    }

    fn toggles_block<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let next_enabled = !status.enabled;
        let enable_shared = shared.clone();
        let enable_switch = Switch::new(t("remoteControl.discord.enabled.label"), status.enabled)
            .disabled(!ready)
            .on_toggle(move |s: &mut S| {
                let Some(state) = access(s) else { return };
                let prefs = enable_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.discord.start(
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
            .key("remote-discord-enabled-switch");

        let next_auto = !status.auto_mirror_new_threads;
        let auto_shared = shared.clone();
        let auto_switch = Switch::new(
            t("remoteControl.discord.autoMirror.label"),
            status.auto_mirror_new_threads,
        )
        .disabled(!ready)
        .on_toggle(move |s: &mut S| {
            let Some(state) = access(s) else { return };
            let prefs = auto_shared.borrow();
            if let Some(backend) = state.local_backend(&prefs).cloned()
                && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
            {
                state.discord.start(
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
        .key("remote-discord-automirror-switch");

        let mut block = col()
            .full_width()
            .separate(Space::Xs)
            .child(chrome::setting_row_with_info(
                t("remoteControl.discord.enabled.label"),
                None,
                enable_switch,
            ))
            .child(chrome::setting_row_with_info(
                t("remoteControl.discord.autoMirror.label"),
                None,
                auto_switch,
            ));

        if !status.paired_channels.is_empty() {
            let mut select_options = Vec::with_capacity(status.paired_channels.len() + 1);
            select_options.push(SelectOption::new(
                "",
                t("remoteControl.discord.defaultChannel.none"),
            ));
            let mut current_idx = 0;
            for (idx, ch) in status.paired_channels.iter().enumerate() {
                if current_idx == 0
                    && status.default_channel_id.as_deref() == Some(ch.channel_id.as_str())
                {
                    current_idx = idx + 1;
                }
                select_options.push(SelectOption::new(&ch.channel_id, channel_picker_label(ch)));
            }
            let pick_shared = shared.clone();
            let picker = chrome::wide_options_picker(
                "remote-discord-default-channel",
                t("remoteControl.discord.defaultChannel.label"),
                select_options,
            )
            .step_closed(true)
            .selected_index(Some(current_idx))
            .disabled(!ready)
            .open(self.default_channel_open && ready)
            .on_toggle(move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.discord.default_channel_open = !state.discord.default_channel_open;
                }
            })
            .on_close(move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.discord.default_channel_open = false;
                }
            })
            .on_choose(move |s: &mut S, chosen_id, _| {
                let Some(state) = access(s) else { return };
                state.discord.default_channel_open = false;
                let target_channel = if chosen_id.is_empty() {
                    None
                } else {
                    Some(chosen_id.to_owned())
                };
                let prefs = pick_shared.borrow();
                if let Some(backend) = state.local_backend(&prefs).cloned()
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.discord.start(
                        &prefs,
                        &backend,
                        wake,
                        Action::UpdateConfig(UpdateConfigRequest {
                            default_channel_id: Some(target_channel),
                            ..UpdateConfigRequest::default()
                        }),
                    );
                }
            });
            block = block.child(chrome::picker_row(
                t("remoteControl.discord.defaultChannel.label"),
                None,
                chrome::build_stacked_picker(picker, layers),
            ));
        }

        block
    }
}
