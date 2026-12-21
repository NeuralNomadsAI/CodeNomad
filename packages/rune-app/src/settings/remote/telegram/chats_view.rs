//! Pairing challenge and paired Telegram chats card inside Settings -> Remote Access -> Telegram.
use super::{Action, Confirm, Preferences, Remote, TelegramBridge};
use crate::strings::t;
use codenomad_client::telegram::{PairedChat, TelegramStatus};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, feedback,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

pub(super) fn chat_display_name(chat: &PairedChat) -> String {
    if let Some(title) = chat.title.as_deref().filter(|s| !s.trim().is_empty()) {
        return title.to_owned();
    }
    if let Some(username) = chat.username.as_deref().filter(|s| !s.trim().is_empty()) {
        return format!("@{username}");
    }
    format!("Chat {}", chat.chat_id)
}

pub(super) fn chat_picker_label(chat: &PairedChat) -> String {
    if chat.title.as_deref().is_some_and(|s| !s.trim().is_empty())
        || chat
            .username
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        format!("{} ({})", chat_display_name(chat), chat.chat_id)
    } else {
        chat_display_name(chat)
    }
}

fn chat_meta(chat: &PairedChat, is_default: bool) -> String {
    let base = format!("{} · {}", chat.chat_type, chat.chat_id);
    if is_default {
        format!("{base} · {}", t("remoteControl.telegram.chats.default"))
    } else {
        base
    }
}

impl TelegramBridge {
    pub(super) fn pairing_and_chats_card<S: 'static>(
        &self,
        status: &TelegramStatus,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let busy = self.busy();
        let ready = available && !busy && self.status_verified && !self.needs_read;
        let pair_shared = shared.clone();
        let cancel_shared = shared.clone();

        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "shield-check",
                t("remoteControl.telegram.chats.title"),
                None,
            ));

        let mut pair_actions = layout::action_row().child(
            chrome::primary_action(
                t("remoteControl.telegram.pairing.create"),
                !ready || !status.enabled,
                move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = pair_shared.borrow();
                    if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state
                            .telegram
                            .start(&prefs, backend, wake, Action::CreatePairing);
                    }
                },
            )
            .key("remote-telegram-pair-create"),
        );

        if status.active_pairing.is_some() || self.pairing_code.is_some() {
            pair_actions = pair_actions.child(
                chrome::secondary_action(
                    t("remoteControl.telegram.pairing.cancel"),
                    !ready,
                    move |s: &mut S| {
                        let Some(state) = access(s) else { return };
                        let prefs = cancel_shared.borrow();
                        if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                            && let Some(wake) =
                                prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                        {
                            state
                                .telegram
                                .start(&prefs, backend, wake, Action::CancelPairing);
                        }
                    },
                )
                .key("remote-telegram-pair-cancel"),
            );
        }
        card = card.child(pair_actions);

        if let Some((code, _)) = &self.pairing_code {
            let command = format!("/pair {code}");
            let copy_cmd = command.clone();
            let copy_label = t(if self.copy.copied(&command) {
                "remoteControl.pairing.copied"
            } else {
                "remoteControl.pairing.copy"
            });
            let copy_shared = shared.clone();
            let copy_btn = chrome::secondary_action_tx(copy_label, false, move |s: &mut S, tx| {
                let Some(state) = access(s) else { return };
                let prefs = copy_shared.borrow();
                state.telegram.copy.write(&copy_cmd, &prefs, tx);
            })
            .label(&format!("{copy_label} · {command}"))
            .key("remote-telegram-pair-copy");
            let copy_err = self
                .copy
                .failed(&command)
                .then(|| feedback::inline_error(t("messageSection.quote.copyFailed")));
            card = card.child(chrome::remote_status_card_with_key(
                "remote-telegram-pairing-code",
                "connecting",
                t("remoteControl.telegram.pairing.active"),
                None,
                &command,
                true,
                Some(copy_btn),
                copy_err,
            ));
        } else if let Some(active) = &status.active_pairing {
            let detail = t("remoteControl.telegram.pairing.attemptsRemaining")
                .replace("{count}", &active.remaining_attempts.to_string());
            card = card.child(chrome::remote_status_card_with_key(
                "remote-telegram-pairing-preview",
                "connecting",
                t("remoteControl.telegram.pairing.active"),
                None,
                &detail,
                false,
                None,
                None,
            ));
        }

        if status.paired_chats.is_empty() {
            card = card.child(feedback::empty_box(t("remoteControl.telegram.chats.empty")));
        } else {
            for chat in &status.paired_chats {
                let chat_id = chat.chat_id;
                let name = chat_display_name(chat);
                let meta = chat_meta(chat, status.default_chat_id == Some(chat_id));
                let unpair_btn = chrome::secondary_action(
                    t("remoteControl.telegram.chats.unpair"),
                    !ready,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.telegram.confirm = Some(Confirm::UnpairChat(chat_id));
                        }
                    },
                )
                .label(&format!(
                    "{} · {name}",
                    t("remoteControl.telegram.chats.unpair")
                ))
                .key(format!("remote-telegram-unpair-{chat_id}"));
                let user_detail = t("remoteControl.telegram.chats.pairedBy")
                    .replace("{userId}", &chat.paired_by_user_id.to_string());
                card = card.child(chrome::remote_device_card(
                    &name,
                    &meta,
                    None,
                    &user_detail,
                    false,
                    unpair_btn,
                ));
                if self.confirm == Some(Confirm::UnpairChat(chat_id)) {
                    let unpair_shared = shared.clone();
                    card = card.child(
                        InlineConfirm::new(
                            format!("remote-telegram-unpair-confirm-{chat_id}"),
                            t("remoteControl.telegram.chats.unpairConfirmTitle")
                                .replace("{name}", &name),
                        )
                        .heading(InlineConfirmHeading::Title)
                        .message(t("remoteControl.telegram.chats.unpairConfirmBody"))
                        .busy(busy)
                        .click_outside(false)
                        .focus_return(format!("remote-telegram-unpair-{chat_id}"))
                        .cancel(
                            t("remoteAccess.password.actions.cancel"),
                            move |s: &mut S| {
                                if let Some(state) = access(s) {
                                    state.telegram.confirm = None;
                                }
                            },
                        )
                        .cancel_key(format!("remote-telegram-unpair-cancel-{chat_id}"))
                        .confirm_danger(
                            t("remoteControl.telegram.chats.unpair"),
                            move |s: &mut S| {
                                let Some(state) = access(s) else { return };
                                let prefs = unpair_shared.borrow();
                                if let Some(backend) =
                                    prefs.backend.as_ref().filter(|_| prefs.can_retry())
                                    && let Some(wake) =
                                        prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                {
                                    state.telegram.start(
                                        &prefs,
                                        backend,
                                        wake,
                                        Action::UnpairChat(chat_id),
                                    );
                                }
                            },
                        )
                        .confirm_key(format!("remote-telegram-unpair-apply-{chat_id}"))
                        .confirm_disabled(!ready)
                        .build(),
                    );
                }
            }
        }

        if !status.bindings.is_empty() {
            let line = t("remoteControl.telegram.bindings.count")
                .replace("{count}", &status.bindings.len().to_string());
            card = card.child(text(line).text_role(TextRole::Small).wrap());
        }

        chrome::card(card)
    }
}
