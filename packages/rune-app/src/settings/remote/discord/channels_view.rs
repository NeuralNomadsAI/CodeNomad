//! Pairing challenge (`!pair <CODE>`) and paired Discord channels management inside
//! Settings -> Remote Access -> Discord.
use super::{Action, Confirm, DiscordBridge, Preferences, Remote};
use crate::strings::t;
use codenomad_client::discord::{DiscordStatus, PairedChannel};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

pub(super) fn channel_display_name(ch: &PairedChannel) -> String {
    if let Some(name) = ch.name.as_deref().filter(|s| !s.trim().is_empty()) {
        return name.to_owned();
    }
    t("remoteControl.discord.channels.unnamed").replace("{channelId}", &ch.channel_id)
}

pub(super) fn channel_picker_label(ch: &PairedChannel) -> String {
    if ch.name.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        format!("{} ({})", channel_display_name(ch), ch.channel_id)
    } else {
        channel_display_name(ch)
    }
}

fn channel_meta(ch: &PairedChannel, is_default: bool) -> String {
    let base = format!("{} · {}", ch.channel_type, ch.channel_id);
    if is_default {
        format!("{base} · {}", t("remoteControl.discord.channels.default"))
    } else {
        base
    }
}

impl DiscordBridge {
    pub(super) fn pairing_card<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let busy = self.busy();
        let ready = available && !busy && self.status_verified && !self.needs_read;
        let card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "shield-check",
                t("remoteControl.discord.pairing.stepTitle"),
                None,
            ))
            .child(self.pairing_controls(status, shared, ready, access));
        chrome::card(card)
    }

    pub(super) fn pairing_controls<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let pair_shared = shared.clone();
        let cancel_shared = shared.clone();

        let mut pair_actions = layout::action_row().child(
            chrome::primary_action(
                t("remoteControl.discord.pairing.create"),
                !ready || !status.enabled,
                move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = pair_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state
                            .discord
                            .start(&prefs, &backend, wake, Action::CreatePairing);
                    }
                },
            )
            .key("remote-discord-pair-create"),
        );

        if status.active_pairing.is_some() || self.pairing_code.is_some() {
            pair_actions = pair_actions.child(
                chrome::secondary_action(
                    t("remoteControl.discord.pairing.cancel"),
                    !ready,
                    move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = cancel_shared.borrow();
                        if let Some(backend) = state.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state
                                .discord
                                .start(&prefs, &backend, wake, Action::CancelPairing);
                        }
                    },
                )
                .key("remote-discord-pair-cancel"),
            );
        }

        let mut block = col().full_width().separate(Space::Sm).child(pair_actions);

        if let Some((code, _)) = &self.pairing_code {
            let command = format!("!pair {code}");
            let copy_cmd = command.clone();
            let copy_label = t(if self.copy.copied(&command) {
                "remoteControl.pairing.copied"
            } else {
                "remoteControl.discord.pairing.copyCommand"
            });
            let copy_shared = shared.clone();
            let copy_btn = chrome::secondary_action_tx(copy_label, false, move |s: &mut S, tx| {
                let Some(state) = access(s) else { return };
                let prefs = copy_shared.borrow();
                state.discord.copy.write(&copy_cmd, &prefs, tx);
            })
            .label(&format!("{copy_label} · {command}"))
            .key("remote-discord-pair-copy");
            let copy_err = self
                .copy
                .failed(&command)
                .then(|| feedback::inline_error(t("messageSection.quote.copyFailed")));
            block = block.child(chrome::remote_status_card_with_key(
                "remote-discord-pairing-code",
                "connecting",
                t("remoteControl.discord.pairing.active"),
                None,
                &command,
                true,
                Some(copy_btn),
                copy_err,
            ));
        } else if let Some(active) = &status.active_pairing {
            let detail = t("remoteControl.discord.pairing.attemptsRemaining")
                .replace("{count}", &active.remaining_attempts.to_string());
            block = block.child(chrome::remote_status_card_with_key(
                "remote-discord-pairing-preview",
                "connecting",
                t("remoteControl.discord.pairing.active"),
                None,
                &detail,
                false,
                None,
                None,
            ));
        }

        block
    }

    pub(super) fn paired_channels_block<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        ready: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let busy = self.busy();
        let mut block = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "shield-check",
                t("remoteControl.discord.channels.title"),
                None,
            ));

        if !status.paired_channels.is_empty()
            && self.pairing_code.is_none()
            && status.active_pairing.is_none()
        {
            block = block.child(self.pairing_controls(status, shared, ready, access));
        }

        if status.paired_channels.is_empty() {
            block = block.child(feedback::empty_box(t(
                "remoteControl.discord.channels.empty",
            )));
        } else {
            for ch in &status.paired_channels {
                let channel_id = ch.channel_id.clone();
                let name = channel_display_name(ch);
                let meta = channel_meta(
                    ch,
                    status.default_channel_id.as_deref() == Some(channel_id.as_str()),
                );
                let unpair_id = channel_id.clone();
                let unpair_btn = chrome::secondary_action(
                    t("remoteControl.discord.channels.unpair"),
                    !ready,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.discord.token_form_open = false;
                            state.discord.wipe_token_field();
                            state.discord.confirm = Some(Confirm::UnpairChannel(unpair_id.clone()));
                        }
                    },
                )
                .label(&format!(
                    "{} · {name}",
                    t("remoteControl.discord.channels.unpair")
                ))
                .key(format!("remote-discord-unpair-{channel_id}"));
                let user_label = ch
                    .paired_by_username
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|u| format!("@{u} ({})", ch.paired_by_user_id))
                    .unwrap_or_else(|| ch.paired_by_user_id.clone());
                let user_detail =
                    t("remoteControl.discord.channels.pairedBy").replace("{userId}", &user_label);
                block = block.child(chrome::remote_device_card(
                    &name,
                    &meta,
                    None,
                    &user_detail,
                    false,
                    unpair_btn,
                ));
                if self.confirm.as_ref() == Some(&Confirm::UnpairChannel(channel_id.clone())) {
                    let unpair_shared = shared.clone();
                    let confirm_id = channel_id.clone();
                    block = block.child(
                        InlineConfirm::new(
                            format!("remote-discord-unpair-confirm-{channel_id}"),
                            t("remoteControl.discord.channels.unpairConfirmTitle")
                                .replace("{name}", &name),
                        )
                        .heading(InlineConfirmHeading::Title)
                        .message(t("remoteControl.discord.channels.unpairConfirmBody"))
                        .busy(busy)
                        .click_outside(false)
                        .focus_return(format!("remote-discord-unpair-{channel_id}"))
                        .cancel(
                            t("remoteAccess.password.actions.cancel"),
                            move |s: &mut S| {
                                if let Some(state) = access(s) {
                                    state.discord.confirm = None;
                                }
                            },
                        )
                        .cancel_key(format!("remote-discord-unpair-cancel-{channel_id}"))
                        .confirm_danger(
                            t("remoteControl.discord.channels.unpair"),
                            move |s: &mut S| {
                                let Some(state) = access(s) else { return };
                                let prefs = unpair_shared.borrow();
                                if let Some(backend) = state.active_backend(&prefs).cloned()
                                    && let Some(wake) =
                                        prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                {
                                    state.discord.start(
                                        &prefs,
                                        &backend,
                                        wake,
                                        Action::UnpairChannel(confirm_id.clone()),
                                    );
                                }
                            },
                        )
                        .confirm_key(format!("remote-discord-unpair-apply-{channel_id}"))
                        .confirm_disabled(!ready)
                        .build(),
                    );
                }
            }
        }

        block
    }
}
