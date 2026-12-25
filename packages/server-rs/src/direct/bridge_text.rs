//! The texts the messenger bridges add, in the language saved in the app.
use std::{collections::HashMap, sync::LazyLock};

use super::model::{DirectMessage, DirectThread, MessageKind, Sender};
use crate::{Shared, settings::Kind};

type Messages = HashMap<String, String>;

/// Written by `build.rs` from the app's catalogues.
static LOCALES: LazyLock<HashMap<String, Messages>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/bridge-texts.json"))).expect("bridge texts")
});

#[derive(Clone, Copy)]
pub(crate) struct Texts(&'static Messages);

/// Read at each use, so a language change applies at once. English when unset or unknown.
pub(crate) fn current(app: &Shared) -> Texts {
    let ui = app.settings.owner(Kind::Config, "ui");
    let saved = ui.get("settings").and_then(|settings| settings["locale"].as_str());
    Texts(saved.and_then(|locale| LOCALES.get(locale)).unwrap_or_else(|| &LOCALES["en"]))
}

/// One text, where a single one is sent.
pub(crate) fn text(app: &Shared, key: &str) -> &'static str {
    current(app).get(key)
}

impl Texts {
    pub(crate) fn get(self, key: &str) -> &'static str {
        &self.0[key]
    }

    /// Fills `{name}` placeholders in order: give what others wrote last, so it is never filled in turn.
    pub(crate) fn format(self, key: &str, values: &[(&str, &str)]) -> String {
        let fill = |text: String, (name, value): &(&str, &str)| text.replace(&format!("{{{name}}}"), value);
        values.iter().fold(self.get(key).to_owned(), fill)
    }
}

/// A mirrored message under its thread's header, before the messenger's length limit.
pub(crate) fn mirrored(app: &Shared, thread: &DirectThread, message: &DirectMessage) -> String {
    let label = match (message.sender, message.kind) {
        (Sender::User, _) => Some("messageItem.speaker.you"),
        (Sender::Agent, MessageKind::Question) => Some("direct.badge.question"),
        (Sender::Agent, MessageKind::Decision) => Some("direct.badge.decision"),
        (Sender::Agent, _) => None,
    };
    let label = label.map_or_else(String::new, |key| format!(" · {}", text(app, key)));
    format!("[{}{label}]\n{}", thread.title, message.readable_text())
}

/// The answer to the `threads` command, before the messenger's length limit.
pub(crate) fn thread_list(app: &Shared) -> String {
    let texts = current(app);
    let Ok(threads) = app.direct.list_summaries() else {
        return texts.get("bridges.threads.unavailable").to_owned();
    };
    if threads.is_empty() {
        return texts.get("bridges.threads.none").to_owned();
    }
    let mut lines = vec![texts.get("bridges.threads.title").to_owned()];
    for thread in threads.iter().take(20) {
        let marker = if thread.needs_reply {
            Some("bridges.threads.needsReply")
        } else if thread.unread_count > 0 {
            Some("bridges.threads.unread")
        } else {
            None
        };
        let marker = marker.map_or_else(String::new, |key| format!(" [{}]", texts.get(key)));
        lines.push(format!("- {}{marker}", thread.title));
    }
    lines.join("\n")
}
