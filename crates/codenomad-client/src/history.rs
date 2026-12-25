use crate::{Message, content::Part};
use serde_json::Value;
use std::sync::Arc;

mod bounds;
mod decode;
mod join;
#[cfg(test)]
mod tests;

pub(crate) use bounds::RowTotals;
pub use bounds::check;
pub(crate) use decode::{cursor, decode_tail_messages, decode_target};
pub use decode::{decode, decode_message};
pub(crate) use join::edge_page;
pub use join::{join, order_consistent};

pub type Row = Arc<Message>;
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
pub const MAX_ROWS: usize = 2048;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MESSAGE_BYTES: usize = 16 * 1024 * 1024;
pub const WINDOW_BYTES: usize = 24 * 1024 * 1024;
pub(crate) const MAX_TOOL_TEXT_BYTES: usize = 32 * 1024 * 1024;

/// How many leading messages (session order) a staged undo at `boundary` leaves visible: those
/// before the boundary message when it is loaded, whatever their IDs (earlier prompts may carry
/// random IDs), else those before the first message whose ID sorts at or after it.
pub fn before_revert<T>(messages: &[T], boundary: &str, id: impl Fn(&T) -> &str) -> usize {
    messages
        .iter()
        .position(|message| id(message) == boundary)
        .or_else(|| messages.iter().position(|message| id(message) >= boundary))
        .unwrap_or(messages.len())
}

#[derive(Clone, Debug)]
pub struct Page {
    pub rows: Vec<Row>,
    pub older: Option<Value>,
    pub newer: Option<Value>,
    pub running: bool,
    pub user_file_references: bool,
}

pub fn retained_bytes(rows: &[Row]) -> usize {
    rows.iter().fold(0usize, |total, row| {
        total.saturating_add(
            size_of::<Message>()
                + row.id.len()
                + row.role.len()
                + row.body.len()
                + crate::content::bytes(&row.parts)
                + crate::content::tool_text_bytes(&row.parts)
                + crate::content::media_bytes(&row.parts),
        )
    })
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
#[derive(Debug)]
pub(crate) struct AnchorMissing;
impl std::fmt::Display for AnchorMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history anchor missing")
    }
}
impl std::error::Error for AnchorMissing {}

/// Why OpenCode's history can never be read here: the `cause` of a blocked window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    OtherSystem,
    UnsupportedOpencode,
}
impl Unreadable {
    pub(crate) fn of(answer: &serde_json::Value) -> Option<Self> {
        match answer["cause"].as_str()? {
            "other_system" => Some(Self::OtherSystem),
            "unsupported_opencode" => Some(Self::UnsupportedOpencode),
            _ => None,
        }
    }
    pub fn message_key(self) -> &'static str {
        match self {
            Self::OtherSystem => "history.unreadable.otherSystem",
            Self::UnsupportedOpencode => "history.unreadable.unsupportedOpencode",
        }
    }
}

#[derive(Debug)]
pub(crate) struct HistoryUnavailable;
impl std::fmt::Display for HistoryUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history unavailable or anchor changed")
    }
}
impl std::error::Error for HistoryUnavailable {}

#[derive(Debug)]
pub(crate) struct ResidentLimit;
impl std::fmt::Display for ResidentLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("resident history limit reached")
    }
}
impl std::error::Error for ResidentLimit {}

#[derive(Debug)]
pub(crate) struct ReasoningLimit;
impl std::fmt::Display for ReasoningLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("resident reasoning exceeds its bound")
    }
}
impl std::error::Error for ReasoningLimit {}

pub(crate) fn row_resident_bytes(r: &Message) -> usize {
    let b = crate::content::part_bytes(&r.parts);
    r.body
        .len()
        .saturating_add(b.bytes)
        .saturating_sub(b.attachment)
        .saturating_sub(b.reasoning)
}

impl Message {
    /// Session shell commands are user inputs. Assistant tool calls stay in their step.
    pub fn starts_usage_turn(&self) -> bool {
        matches!(self.role.as_str(), "user" | "shell")
    }

    /// The row holds less than the stored text: shortened, or too large to be sent.
    pub fn text_is_partial(&self) -> bool {
        self.truncated_user_digest().is_some() || self.parts.contains(&Part::TooLarge)
    }

    pub fn truncated_user_digest(&self) -> Option<[u8; 32]> {
        match self.parts.last() {
            Some(Part::Text(text)) => text.user_digest,
            _ => None,
        }
    }
}
