//! Step 3 (Direct thread link + dedicated Slack thread + test delivery) inside
//! Settings -> Remote Access -> Slack.
use super::{
    Action, Preferences, Remote, SlackBridge, bridge_state, channels_view::channel_display_name,
    is_bridge_ready,
};
use crate::{
    settings::remote::bridge_common::{build_unbound_thread_options, thread_display_name},
    strings::t,
};
use codenomad_client::{
    direct::DirectThreadSummary,
    slack::{PairedChannel, SetBindingRequest, SlackStatus, TestMessageRequest, ThreadBinding},
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, feedback,
    layout::{self, Layout},
    selection_controls::Switch,
    settings as chrome,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

fn binding_title(binding: &ThreadBinding, thread: Option<&DirectThreadSummary>) -> String {
    if let Some(thread) = thread {
        return thread_display_name(thread);
    }
    if let Some(label) = binding
        .thread_label
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return label.to_owned();
    }
    binding.thread_id.clone()
}

fn binding_meta(binding: &ThreadBinding, channel: Option<&PairedChannel>) -> String {
    let ch_name = channel.map(channel_display_name).unwrap_or_else(|| {
        t("remoteControl.slack.channels.unnamed").replace("{channelId}", &binding.channel_id)
    });
    match (
        binding
            .thread_label
            .as_deref()
            .filter(|s| !s.trim().is_empty()),
        binding.thread_ts.as_deref(),
    ) {
        (Some(label), Some(ts)) => format!("{ch_name} · {label} ({ts})"),
        (None, Some(ts)) => format!("{ch_name} · {ts}"),
        _ => ch_name,
    }
}

fn preferred_channel(status: &SlackStatus) -> Option<&PairedChannel> {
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

impl SlackBridge {
    pub(super) fn threads_card<S: 'static>(
        &self,
        status: &SlackStatus,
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
                t("remoteControl.slack.threads.title"),
                None,
            ));

        if let Some(target_channel) = preferred_channel(status) {
            let target_channel_id = target_channel.channel_id.clone();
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
                let current_idx = self
                    .selected_thread_id
                    .as_deref()
                    .and_then(|sel| unbound.iter().position(|th| th.id == sel))
                    .unwrap_or(0);
                let selected_tid = unbound[current_idx].id.clone();
                let select_options = build_unbound_thread_options(&unbound);
                let picker = chrome::wide_options_picker(
                    "remote-slack-thread-picker",
                    t("remoteControl.slack.threads.select"),
                    select_options,
                )
                .trigger_key("remote-slack-thread-picker")
                .step_closed(true)
                .selected_index(Some(current_idx))
                .disabled(!ready)
                .open(self.thread_picker_open && ready)
                .on_toggle(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.slack.thread_picker_open = !state.slack.thread_picker_open;
                    }
                })
                .on_close(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.slack.thread_picker_open = false;
                    }
                })
                .on_choose(move |s: &mut S, chosen_id, _| {
                    let Some(state) = access(s) else { return };
                    state.slack.thread_picker_open = false;
                    state.slack.selected_thread_id = Some(chosen_id.to_owned());
                });
                card = card.child(chrome::picker_row(
                    t("remoteControl.slack.threads.select"),
                    None,
                    chrome::build_stacked_picker(picker, layers),
                ));

                let create_thread_switch = Switch::new(
                    t("remoteControl.slack.threads.createThread"),
                    self.create_thread,
                )
                .disabled(!ready)
                .on_toggle(move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.slack.create_thread = !state.slack.create_thread;
                    }
                })
                .build()
                .key("remote-slack-create-thread-switch");
                card = card.child(chrome::setting_row_with_info(
                    t("remoteControl.slack.threads.createThread"),
                    None,
                    create_thread_switch,
                ));

                let link_shared = shared.clone();
                let create_thread = self.create_thread;
                card = card.child(
                    layout::action_row().child(
                        chrome::primary_action(
                            t("remoteControl.slack.threads.link"),
                            !ready || !status.enabled,
                            move |s: &mut S| {
                                let Some(state) = access(s) else { return };
                                let prefs = link_shared.borrow();
                                if let Some(backend) = state.active_backend(&prefs).cloned()
                                    && let Some(wake) =
                                        prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                {
                                    state.slack.start(
                                        &prefs,
                                        &backend,
                                        wake,
                                        Action::SetBinding {
                                            thread_id: selected_tid.clone(),
                                            request: SetBindingRequest {
                                                channel_id: target_channel_id.clone(),
                                                thread_ts: None,
                                                create_thread: create_thread.then_some(true),
                                                thread_label: None,
                                            },
                                        },
                                    );
                                }
                            },
                        )
                        .key("remote-slack-thread-link"),
                    ),
                );
            } else if status.bindings.is_empty() {
                card = card.child(feedback::empty_box(t("remoteControl.slack.threads.empty")));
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
                    dest.bot_id == status.bot_id
                        && dest.team_id == status.team_id
                        && dest.matches_binding(binding)
                });
                let status_tag = if test_ok {
                    Some(t("remoteControl.slack.test.sent"))
                } else if is_bridge_ready(status) {
                    Some(t("remoteControl.slack.state.ready"))
                } else {
                    None
                };

                let mut row_actions: Vec<El> = Vec::with_capacity(2);
                let test_shared = shared.clone();
                let test_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.slack.test.send"),
                        !ready || !status.enabled,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = test_shared.borrow();
                            if let Some(backend) = state.active_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.slack.start(
                                    &prefs,
                                    &backend,
                                    wake,
                                    Action::SendTest(TestMessageRequest {
                                        thread_id: Some(test_tid.clone()),
                                        channel_id: None,
                                    }),
                                );
                            }
                        },
                    )
                    .label(&format!("{} · {title}", t("remoteControl.slack.test.send")))
                    .key(format!("remote-slack-test-{tid}")),
                );

                let unlink_shared = shared.clone();
                let unlink_tid = tid.clone();
                row_actions.push(
                    chrome::secondary_action(
                        t("remoteControl.slack.threads.unlink"),
                        !ready,
                        move |s: &mut S| {
                            let Some(state) = access(s) else { return };
                            let prefs = unlink_shared.borrow();
                            if let Some(backend) = state.active_backend(&prefs).cloned()
                                && let Some(wake) =
                                    prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                            {
                                state.slack.start(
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
                        t("remoteControl.slack.threads.unlink")
                    ))
                    .key(format!("remote-slack-unlink-{tid}")),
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
            let test_shared = shared.clone();
            let (tone, state_key, _) = bridge_state(status);
            let sent_tag = self
                .test_sent_for
                .as_ref()
                .is_some_and(|dest| {
                    dest.bot_id == status.bot_id
                        && dest.team_id == status.team_id
                        && dest.matches_default_channel(status)
                })
                .then(|| t("remoteControl.slack.test.sent"));
            let test_btn = chrome::secondary_action(
                t("remoteControl.slack.test.send"),
                !ready || !status.enabled,
                move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = test_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state.slack.start(
                            &prefs,
                            &backend,
                            wake,
                            Action::SendTest(TestMessageRequest::default()),
                        );
                    }
                },
            )
            .key("remote-slack-test-default");
            let detail = sent_tag.unwrap_or_else(|| t("remoteControl.slack.autoMirror.label"));
            card = card.child(chrome::remote_status_card_with_key(
                "remote-slack-default-test-card",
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
