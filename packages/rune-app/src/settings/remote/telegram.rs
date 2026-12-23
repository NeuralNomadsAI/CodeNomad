//! The native Telegram bridge card inside Settings -> Remote Access.
mod chats_view;
mod service;
mod threads_view;
mod view;

use super::{Preferences, Remote, bridge, qr};
use codenomad_client::telegram::TelegramStatus;
use rune::TextEdit;
use std::cell::RefCell;

pub(super) type TelegramBridge = bridge::Bridge<Telegram>;
type Action = bridge::Action<Telegram>;
type Confirm = bridge::Confirm<i64>;

/// The card's fields that only Telegram has.
pub(super) struct Telegram {
    token: TextEdit,
    create_topic: bool,
    pairing_qr: RefCell<Option<(String, Option<qr::QrMatrix>)>>,
}

impl Default for Telegram {
    fn default() -> Self {
        Self {
            token: TextEdit::default(),
            create_topic: true,
            pairing_qr: RefCell::new(None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestedDestination {
    pub bot_id: Option<i64>,
    pub thread_id: Option<String>,
    pub chat_id: i64,
    pub message_thread_id: Option<i64>,
}

impl TestedDestination {
    pub(super) fn matches_binding(
        &self,
        binding: &codenomad_client::telegram::ThreadBinding,
    ) -> bool {
        self.thread_id.as_deref() == Some(binding.thread_id.as_str())
            && self.chat_id == binding.chat_id
            && self.message_thread_id == binding.message_thread_id
    }

    pub(super) fn matches_default_chat(&self, status: &TelegramStatus) -> bool {
        self.thread_id.is_none()
            && self.message_thread_id.is_none()
            && status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_chat_id == Some(self.chat_id)
    }

    pub(super) fn matches_status(&self, status: &TelegramStatus) -> bool {
        status.configured
            && status.enabled
            && self.bot_id == status.bot_id
            && match &self.thread_id {
                Some(_) => status.bindings.iter().any(|b| self.matches_binding(b)),
                None => self.matches_default_chat(status),
            }
    }
}

pub(super) fn valid_bot_username(username: &str) -> bool {
    (3..=64).contains(&username.len())
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn is_bridge_ready(status: &TelegramStatus) -> bool {
    status.configured
        && status.enabled
        && status.running
        && status.last_error.is_none()
        && !status.paired_chats.is_empty()
        && (!status.bindings.is_empty()
            || (status.auto_mirror_new_threads && status.default_chat_id.is_some()))
}

pub(super) fn bridge_state(status: &TelegramStatus) -> (&'static str, &'static str, bool) {
    if !status.configured {
        (
            "stopped",
            "remoteControl.telegram.state.notConfigured",
            false,
        )
    } else if !status.enabled {
        ("stopped", "remoteControl.telegram.state.paused", true)
    } else if status.last_error.is_some() {
        ("error", "remoteControl.telegram.state.error", true)
    } else if is_bridge_ready(status) {
        ("connected", "remoteControl.telegram.state.ready", false)
    } else if status.running {
        ("connected", "remoteControl.telegram.state.connected", false)
    } else {
        (
            "connecting",
            "remoteControl.telegram.state.connecting",
            false,
        )
    }
}

impl TelegramBridge {
    pub(super) fn cached_pairing_qr<R>(
        &self,
        link: &str,
        render: impl FnOnce(&qr::QrMatrix) -> R,
    ) -> Option<R> {
        let mut cache = self.own.pairing_qr.borrow_mut();
        let hit = cache
            .as_ref()
            .is_some_and(|(cached_link, _)| cached_link == link);
        if !hit {
            *cache = Some((link.to_owned(), qr::encode(link)));
        }
        cache
            .as_ref()
            .and_then(|(_, matrix)| matrix.as_ref())
            .map(render)
    }

    pub(super) fn clear_pairing_qr(&self) {
        self.own.pairing_qr.borrow_mut().take();
    }

    #[cfg(test)]
    pub(super) fn test_sent_target(&self) -> Option<Option<&str>> {
        self.test_sent_for.as_ref().map(|t| t.thread_id.as_deref())
    }

    #[cfg(test)]
    pub(super) fn token_text(&self) -> String {
        self.own.token.text.clone()
    }

    #[cfg(test)]
    pub(super) fn set_token_for_test(&mut self, text: &str) {
        self.own.token = TextEdit::new(text);
    }
}
