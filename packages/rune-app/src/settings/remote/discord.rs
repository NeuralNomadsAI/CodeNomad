//! The native Discord bridge card inside Settings -> Remote Access.
mod channels_view;
mod service;
mod threads_view;
mod view;

use super::{Preferences, Remote, bridge};
use codenomad_client::discord::{DiscordStatus, ThreadBinding};
use rune::TextEdit;

pub(super) type DiscordBridge = bridge::Bridge<Discord>;
type Action = bridge::Action<Discord>;
type Confirm = bridge::Confirm<String>;

/// The card's fields that only Discord has.
#[derive(Default)]
pub(super) struct Discord {
    token: TextEdit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestedDestination {
    pub bot_id: Option<String>,
    pub thread_id: Option<String>,
    pub channel_id: String,
}

impl TestedDestination {
    pub(super) fn matches_binding(&self, binding: &ThreadBinding) -> bool {
        self.thread_id.as_deref() == Some(binding.thread_id.as_str())
            && self.channel_id == binding.channel_id
    }

    pub(super) fn matches_default_channel(&self, status: &DiscordStatus) -> bool {
        self.thread_id.is_none()
            && status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_channel_id.as_deref() == Some(self.channel_id.as_str())
    }

    pub(super) fn matches_status(&self, status: &DiscordStatus) -> bool {
        status.configured
            && status.enabled
            && self.bot_id == status.bot_id
            && match &self.thread_id {
                Some(_) => status.bindings.iter().any(|b| self.matches_binding(b)),
                None => self.matches_default_channel(status),
            }
    }
}

pub(super) fn is_bridge_ready(status: &DiscordStatus) -> bool {
    status.configured
        && status.enabled
        && status.running
        && status.last_error.is_none()
        && !status.paired_channels.is_empty()
        && (!status.bindings.is_empty()
            || (status.auto_mirror_new_threads && status.default_channel_id.is_some()))
}

pub(super) fn bridge_state(status: &DiscordStatus) -> (&'static str, &'static str, bool) {
    if !status.configured {
        (
            "stopped",
            "remoteControl.discord.state.notConfigured",
            false,
        )
    } else if !status.enabled {
        ("stopped", "remoteControl.discord.state.paused", true)
    } else if status.last_error.is_some() {
        ("error", "remoteControl.discord.state.error", true)
    } else if is_bridge_ready(status) {
        ("connected", "remoteControl.discord.state.ready", false)
    } else if status.running {
        ("connected", "remoteControl.discord.state.connected", false)
    } else {
        (
            "connecting",
            "remoteControl.discord.state.connecting",
            false,
        )
    }
}

#[cfg(test)]
impl DiscordBridge {
    pub(super) fn token_text(&self) -> String {
        self.own.token.text.clone()
    }

    pub(super) fn set_token_for_test(&mut self, text: &str) {
        self.own.token = TextEdit::new(text);
    }
}
