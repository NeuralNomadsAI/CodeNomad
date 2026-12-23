//! Step 3 (Direct thread link + private Telegram topic + test delivery) inside
//! Settings -> Remote Access -> Telegram.
use super::{
    Action, Preferences, Remote, TelegramBridge, bridge_state, chats_view::chat_display_name,
    is_bridge_ready, valid_bot_username,
};
use crate::strings::t;
use codenomad_client::{
    direct::DirectThreadSummary,
    telegram::{PairedChat, SetBindingRequest, TelegramStatus, TestMessageRequest, ThreadBinding},
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback,
    layout::{self, Layout},
    select::SelectOption,
    selection_controls::Switch,
    settings as chrome,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

fn thread_display_name(thread: &DirectThreadSummary) -> String {
    if let Some(label) = thread.label.as_deref().filter(|s| !s.trim().is_empty()) {
        return label.to_owned();
    }
    if !thread.title.trim().is_empty() {
        return thread.title.clone();
    }
    thread.id.clone()
}

fn binding_title(binding: &ThreadBinding, thread: Option<&DirectThreadSummary>) -> String {
    if let Some(thread) = thread {
        return thread_display_name(thread);
    }
    if let Some(topic) = binding
        .topic_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return topic.to_owned();
    }
    binding.thread_id.clone()
}

fn binding_meta(binding: &ThreadBinding, chat: Option<&PairedChat>) -> String {
    let chat_name = chat.map(chat_display_name).unwrap_or_else(|| {
        t("remoteControl.telegram.chats.unnamed").replace("{chatId}", &binding.chat_id.to_string())
    });
    match (
        binding
            .topic_name
            .as_deref()
            .filter(|s| !s.trim().is_empty()),
        binding.message_thread_id,
    ) {
        (Some(topic), Some(mtid)) => format!("{chat_name} · {topic} (#{mtid})"),
        (None, Some(mtid)) => format!("{chat_name} · #{mtid}"),
        _ => chat_name,
    }
}

fn preferred_chat(status: &TelegramStatus) -> Option<&PairedChat> {
    if let Some(default_id) = status.default_chat_id
        && let Some(chat) = status.paired_chats.iter().find(|c| c.chat_id == default_id)
    {
        return Some(chat);
    }
    status.paired_chats.first()
}

impl TelegramBridge {
    pub(super) fn threads_card<S: 'static>(
        &self,
        status: &TelegramStatus,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let busy = self.busy();
        let ready = available && !busy && self.status_verified && !self.needs_read;
        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "message-square",
                t("remoteControl.telegram.threads.title"),
                None,
            ));

        if let Some(target_chat) = preferred_chat(status) {
            let target_chat_id = target_chat.chat_id;
            let is_private = target_chat.chat_type == "private";
            let bound_ids: HashSet<&str> = status
                .bindings
                .iter()
                .map(|b| b.thread_id.as_str())
                .collect();
            let unbound: Vec<&DirectThreadSummary> = self
                .direct_threads
                .iter()
                .filter(|th| !bound_ids.contains(th.id.as_str()))
                .collect();

            if !unbound.is_empty() {
                let raw_names: Vec<String> =
                    unbound.iter().map(|th| thread_display_name(th)).collect();
                let mut name_counts: HashMap<&str, usize> = HashMap::with_capacity(raw_names.len());
                for name in &raw_names {
                    *name_counts.entry(name.as_str()).or_insert(0) += 1;
                }
                let current_idx = self
                    .selected_thread_id
                    .as_deref()
                    .and_then(|sel| unbound.iter().position(|th| th.id == sel))
                    .unwrap_or(0);
                let selected_tid = unbound[current_idx].id.clone();
                let select_options: Vec<SelectOption> = unbound
                    .iter()
                    .zip(raw_names.iter())
                    .map(|(th, name)| {
                        let label = if name_counts.get(name.as_str()).copied().unwrap_or(0) > 1 {
                            format!("{name} ({})", th.id)
                        } else {
                            name.clone()
                        };
                        SelectOption::new(&th.id, label)
                    })
                    .collect();
                let picker = chrome::wide_options_picker(
                    "remote-telegram-thread-picker",
                    t("remoteControl.telegram.threads.select"),
                    select_options,
                )
                .trigger_key("remote-telegram-thread-picker")
                .step_closed(true)
                .selected_index(Some(current_idx))
                .disabled(!ready)
                .open(self.thread_picker_open && ready)
                .on_toggle(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.telegram.thread_picker_open = !state.telegram.thread_picker_open;
                    }
                })
                .on_close(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.telegram.thread_picker_open = false;
                    }
                })
                .on_choose(move |s: &mut S, chosen_id, _| {
                    let Some(state) = access(s) else { return };
                    state.telegram.thread_picker_open = false;
                    state.telegram.selected_thread_id = Some(chosen_id.to_owned());
                });
                card = card.child(chrome::picker_row(
                    t("remoteControl.telegram.threads.select"),
                    None,
                    chrome::build_stacked_picker(picker, layers),
                ));

                if is_private {
                    let create_topic_switch = Switch::new(
                        t("remoteControl.telegram.threads.createTopic"),
                        self.create_topic,
                    )
                    .disabled(!ready)
                    .on_toggle(move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.telegram.create_topic = !state.telegram.create_topic;
                        }
                    })
                    .build()
                    .key("remote-telegram-create-topic-switch");
                    card = card.child(chrome::setting_row_with_info(
                        t("remoteControl.telegram.threads.createTopic"),
                        None,
                        create_topic_switch,
                    ));
                }

                let link_shared = shared.clone();
                let create_topic = is_private && self.create_topic;
                card = card.child(
                    layout::action_row().child(
                        chrome::primary_action(
                            t("remoteControl.telegram.threads.link"),
                            !ready || !status.enabled,
                            move |s: &mut S| {
                                let Some(state) = access(s) else { return };
                                let prefs = link_shared.borrow();
                                if let Some(backend) = state.active_backend(&prefs).cloned()
                                    && let Some(wake) =
                                        prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                {
                                    state.telegram.start(
                                        &prefs,
                                        &backend,
                                        wake,
                                        Action::SetBinding {
                                            thread_id: selected_tid.clone(),
                                            request: SetBindingRequest {
                                                chat_id: target_chat_id,
                                                message_thread_id: None,
                                                create_topic: create_topic.then_some(true),
                                                topic_name: None,
                                            },
                                        },
                                    );
                                }
                            },
                        )
                        .key("remote-telegram-thread-link"),
                    ),
                );
            } else if status.bindings.is_empty() {
                card = card.child(feedback::empty_box(t(
                    "remoteControl.telegram.threads.empty",
                )));
            }
        }

        let bot_username = status
            .bot_username
            .as_deref()
            .filter(|u| valid_bot_username(u));

        if !status.bindings.is_empty() {
            let chats_by_id: HashMap<i64, &PairedChat> = status
                .paired_chats
                .iter()
                .map(|chat| (chat.chat_id, chat))
                .collect();
            let threads_by_id: HashMap<&str, &DirectThreadSummary> = self
                .direct_threads
                .iter()
                .map(|thread| (thread.id.as_str(), thread))
                .collect();

            for binding in &status.bindings {
                let tid = binding.thread_id.clone();
                let chat = chats_by_id.get(&binding.chat_id).copied();
                let title = binding_title(
                    binding,
                    threads_by_id.get(binding.thread_id.as_str()).copied(),
                );
                let meta = binding_meta(binding, chat);
                let test_ok = self.test_sent_for.as_ref().is_some_and(|dest| {
                    dest.bot_id == status.bot_id && dest.matches_binding(binding)
                });
                let status_tag = if test_ok {
                    Some(t("remoteControl.telegram.test.sent"))
                } else if is_bridge_ready(status) {
                    Some(t("remoteControl.telegram.state.ready"))
                } else {
                    None
                };

                let mut row_actions: Vec<El> = Vec::with_capacity(3);
                let is_private_chat = chat.is_some_and(|c| c.chat_type == "private");
                if is_private_chat
                    && let (Some(user), Some(mtid)) = (bot_username, binding.message_thread_id)
                    && mtid > 0
                {
                    let topic_url = format!("https://t.me/{user}/{mtid}");
                    row_actions.push(
                        chrome::secondary_action_tx(
                            t("remoteControl.telegram.threads.openTopic"),
                            false,
                            move |_: &mut S, tx| {
                                crate::links::open_external(&topic_url, tx);
                            },
                        )
                        .label(&format!(
                            "{} · {title}",
                            t("remoteControl.telegram.threads.openTopic")
                        ))
                        .key(format!("remote-telegram-open-topic-{tid}")),
                    );
                }

                let test_shared = shared.clone();
                let test_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.telegram.test.send"),
                        !ready || !status.enabled,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = test_shared.borrow();
                            if let Some(backend) = state.active_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.telegram.start(
                                    &prefs,
                                    &backend,
                                    wake,
                                    Action::SendTest(TestMessageRequest {
                                        thread_id: Some(test_tid.clone()),
                                        chat_id: None,
                                    }),
                                );
                            }
                        },
                    )
                    .label(&format!(
                        "{} · {title}",
                        t("remoteControl.telegram.test.send")
                    ))
                    .key(format!("remote-telegram-test-{tid}")),
                );

                let unlink_shared = shared.clone();
                let unlink_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.telegram.threads.unlink"),
                        !ready,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = unlink_shared.borrow();
                            if let Some(backend) = state.active_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.telegram.start(
                                    &prefs,
                                    &backend,
                                    wake,
                                    Action::RemoveBinding(unlink_tid.clone()),
                                );
                            }
                        },
                    )
                    .label(&format!(
                        "{} · {title}",
                        t("remoteControl.telegram.threads.unlink")
                    ))
                    .key(format!("remote-telegram-unlink-{tid}")),
                );

                card = card.child(chrome::remote_device_card(
                    &title,
                    &meta,
                    status_tag,
                    &binding.thread_id,
                    false,
                    chrome::remote_device_actions(row_actions),
                ));
            }
        }

        if status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_chat_id.is_some()
        {
            let test_shared = shared.clone();
            let (tone, state_key, _) = bridge_state(status);
            let sent_tag = self
                .test_sent_for
                .as_ref()
                .is_some_and(|dest| {
                    dest.bot_id == status.bot_id && dest.matches_default_chat(status)
                })
                .then(|| t("remoteControl.telegram.test.sent"));
            let test_btn = chrome::secondary_action(
                t("remoteControl.telegram.test.send"),
                !ready || !status.enabled,
                move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = test_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state.telegram.start(
                            &prefs,
                            &backend,
                            wake,
                            Action::SendTest(TestMessageRequest::default()),
                        );
                    }
                },
            )
            .key("remote-telegram-test-default");
            card = card.child(chrome::remote_status_card_with_key(
                "remote-telegram-auto-mirror-ready",
                tone,
                sent_tag.unwrap_or_else(|| t(state_key)),
                None,
                t("remoteControl.telegram.autoMirror.label"),
                false,
                Some(test_btn),
                None,
            ));
        }

        chrome::card(card)
    }
}
