//! The native Slack bridge card inside Settings -> Remote Access.
mod channels_view;
mod service;
mod threads_view;
mod view;

use super::{Preferences, Remote, bridge};
use codenomad_client::slack::{SlackStatus, ThreadBinding};
use rune::TextEdit;

pub(super) type SlackBridge = bridge::Bridge<Slack>;
type Action = bridge::Action<Slack>;
type Confirm = bridge::Confirm<String>;

/// The card's fields that only Slack has.
pub(super) struct Slack {
    bot_token: TextEdit,
    app_token: TextEdit,
    create_thread: bool,
}

impl Default for Slack {
    fn default() -> Self {
        Self {
            bot_token: TextEdit::default(),
            app_token: TextEdit::default(),
            create_thread: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestedDestination {
    pub bot_id: Option<String>,
    pub team_id: Option<String>,
    pub thread_id: Option<String>,
    pub channel_id: String,
    pub thread_ts: Option<String>,
}

impl TestedDestination {
    pub(super) fn matches_binding(&self, binding: &ThreadBinding) -> bool {
        self.thread_id.as_deref() == Some(binding.thread_id.as_str())
            && self.channel_id == binding.channel_id
            && self.thread_ts == binding.thread_ts
    }

    pub(super) fn matches_default_channel(&self, status: &SlackStatus) -> bool {
        self.thread_id.is_none()
            && self.thread_ts.is_none()
            && status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_channel_id.as_deref() == Some(self.channel_id.as_str())
    }

    pub(super) fn matches_status(&self, status: &SlackStatus) -> bool {
        status.configured
            && status.enabled
            && self.bot_id == status.bot_id
            && self.team_id == status.team_id
            && match &self.thread_id {
                Some(_) => status.bindings.iter().any(|b| self.matches_binding(b)),
                None => self.matches_default_channel(status),
            }
    }
}

pub(super) fn is_bridge_ready(status: &SlackStatus) -> bool {
    status.configured
        && status.enabled
        && status.running
        && status.last_error.is_none()
        && !status.paired_channels.is_empty()
        && (!status.bindings.is_empty()
            || (status.auto_mirror_new_threads && status.default_channel_id.is_some()))
}

pub(super) fn bridge_state(status: &SlackStatus) -> (&'static str, &'static str, bool) {
    if !status.configured {
        ("stopped", "remoteControl.slack.state.notConfigured", false)
    } else if !status.enabled {
        ("stopped", "remoteControl.slack.state.paused", true)
    } else if status.last_error.is_some() {
        ("error", "remoteControl.slack.state.error", true)
    } else if is_bridge_ready(status) {
        ("connected", "remoteControl.slack.state.ready", false)
    } else if status.running {
        ("connected", "remoteControl.slack.state.connected", false)
    } else {
        ("connecting", "remoteControl.slack.state.connecting", false)
    }
}

#[cfg(test)]
impl SlackBridge {
    pub(super) fn token_texts(&self) -> (String, String) {
        (
            self.own.bot_token.text.clone(),
            self.own.app_token.text.clone(),
        )
    }

    pub(super) fn set_tokens_for_test(&mut self, bot: &str, app: &str) {
        self.own.bot_token = TextEdit::new(bot);
        self.own.app_token = TextEdit::new(app);
    }
}
