//! Step 3 (Direct thread link + test delivery) inside Settings -> Remote Access -> Discord.
use super::{
    Action, DiscordBridge, Preferences, Remote, bridge::on_backend, bridge_state,
    channels_view::channel_display_name, is_bridge_ready,
};
use crate::{settings::remote::bridge_common::thread_display_name, strings::t};
use codenomad_client::{
    direct::DirectThreadSummary,
    discord::{DiscordStatus, PairedChannel, SetBindingRequest, TestMessageRequest, ThreadBinding},
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

fn binding_title(binding: &ThreadBinding, thread: Option<&DirectThreadSummary>) -> String {
    if let Some(thread) = thread {
        return thread_display_name(thread);
    }
    binding.thread_id.clone()
}

fn binding_meta(binding: &ThreadBinding, channel: Option<&PairedChannel>) -> String {
    channel.map(channel_display_name).unwrap_or_else(|| {
        t("remoteControl.discord.channels.unnamed").replace("{channelId}", &binding.channel_id)
    })
}

fn preferred_channel(status: &DiscordStatus) -> Option<&PairedChannel> {
    if let Some(default_id) = status.default_channel_id.as_deref()
        && let Some(ch) = status
            .paired_channels
            .iter()
            .find(|c| c.channel_id == default_id)
    {
        return Some(ch);
    }
    status.paired_channels.first()
}

impl DiscordBridge {
    pub(super) fn threads_card<S: 'static>(
        &self,
        status: &DiscordStatus,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let ready = self.ready(available);
        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "message-square",
                t("remoteControl.discord.threads.title"),
                None,
            ));

        if let Some(target_channel) = preferred_channel(status) {
            let target_channel_id = target_channel.channel_id.clone();
            if let Some((current_idx, selected_tid, select_options)) = self.unbound_threads(status)
            {
                let picker = chrome::wide_options_picker(
                    "remote-discord-thread-picker",
                    t("remoteControl.discord.threads.select"),
                    select_options,
                )
                .trigger_key("remote-discord-thread-picker")
                .step_closed(true)
                .selected_index(Some(current_idx))
                .disabled(!ready)
                .open(self.thread_picker_open && ready)
                .on_toggle(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.discord.thread_picker_open = !state.discord.thread_picker_open;
                    }
                })
                .on_close(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.discord.thread_picker_open = false;
                    }
                })
                .on_choose(move |s: &mut S, chosen_id, _| {
                    let Some(state) = access(s) else { return };
                    state.discord.thread_picker_open = false;
                    state.discord.selected_thread_id = Some(chosen_id.to_owned());
                });
                card = card.child(chrome::picker_row(
                    t("remoteControl.discord.threads.select"),
                    None,
                    chrome::build_stacked_picker(picker, layers),
                ));

                card = card.child(
                    layout::action_row().child(
                        chrome::primary_action(
                            t("remoteControl.discord.threads.link"),
                            !ready || !status.enabled,
                            on_backend(shared, access, move |state, prefs, backend, wake| {
                                let action = Action::SetBinding {
                                    thread_id: selected_tid.clone(),
                                    request: SetBindingRequest {
                                        channel_id: target_channel_id.clone(),
                                    },
                                };
                                state.discord.start(prefs, backend, wake, action);
                            }),
                        )
                        .key("remote-discord-thread-link"),
                    ),
                );
            } else if status.bindings.is_empty() {
                card = card.child(feedback::empty_box(t(
                    "remoteControl.discord.threads.empty",
                )));
            }
        }

        if !status.bindings.is_empty() {
            let channels_by_id: HashMap<&str, &PairedChannel> = status
                .paired_channels
                .iter()
                .map(|ch| (ch.channel_id.as_str(), ch))
                .collect();
            let threads_by_id: HashMap<&str, &DirectThreadSummary> = self
                .direct_threads
                .iter()
                .map(|thread| (thread.id.as_str(), thread))
                .collect();

            for binding in &status.bindings {
                let tid = binding.thread_id.clone();
                let ch = channels_by_id.get(binding.channel_id.as_str()).copied();
                let title = binding_title(
                    binding,
                    threads_by_id.get(binding.thread_id.as_str()).copied(),
                );
                let meta = binding_meta(binding, ch);
                let test_ok = self.test_sent_for.as_ref().is_some_and(|dest| {
                    dest.bot_id == status.bot_id && dest.matches_binding(binding)
                });
                let status_tag = if test_ok {
                    Some(t("remoteControl.discord.test.sent"))
                } else if is_bridge_ready(status) {
                    Some(t("remoteControl.discord.state.ready"))
                } else {
                    None
                };

                let mut row_actions: Vec<El> = Vec::with_capacity(2);
                let test_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.discord.test.send"),
                        !ready || !status.enabled,
                        on_backend(shared, access, move |state, prefs, backend, wake| {
                            let action = Action::SendTest(TestMessageRequest {
                                thread_id: Some(test_tid.clone()),
                                channel_id: None,
                            });
                            state.discord.start(prefs, backend, wake, action);
                        }),
                    )
                    .label(&format!(
                        "{} · {title}",
                        t("remoteControl.discord.test.send")
                    ))
                    .key(format!("remote-discord-test-{tid}")),
                );

                let unlink_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.discord.threads.unlink"),
                        !ready,
                        on_backend(shared, access, move |state, prefs, backend, wake| {
                            let action = Action::RemoveBinding(unlink_tid.clone());
                            state.discord.start(prefs, backend, wake, action);
                        }),
                    )
                    .label(&format!(
                        "{} · {title}",
                        t("remoteControl.discord.threads.unlink")
                    ))
                    .key(format!("remote-discord-unlink-{tid}")),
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
            && status.default_channel_id.is_some()
        {
            let (tone, state_key, _) = bridge_state(status);
            let sent_tag = self
                .test_sent_for
                .as_ref()
                .is_some_and(|dest| {
                    dest.bot_id == status.bot_id && dest.matches_default_channel(status)
                })
                .then(|| t("remoteControl.discord.test.sent"));
            let test_btn = chrome::secondary_action(
                t("remoteControl.discord.test.send"),
                !ready || !status.enabled,
                on_backend(shared, access, |state, prefs, backend, wake| {
                    let action = Action::SendTest(TestMessageRequest::default());
                    state.discord.start(prefs, backend, wake, action);
                }),
            )
            .key("remote-discord-test-default");
            let detail = sent_tag.unwrap_or_else(|| t("remoteControl.discord.autoMirror.label"));
            card = card.child(chrome::remote_status_card_with_key(
                "remote-discord-default-test-card",
                tone,
                t(state_key),
                None,
                detail,
                false,
                Some(test_btn),
                None,
            ));
        }

        chrome::card(card)
    }
}
