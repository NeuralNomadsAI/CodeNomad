//! Domain types, bounds, validation, and safe masking for the native Telegram bridge.
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_PAIRED_CHATS: usize = 16;
pub const MAX_BINDINGS: usize = 128;
pub const MAX_MIRRORED_MESSAGES: usize = 1024;
pub const MAX_MIRRORED_DIRECT_IDS: usize = 2048;
pub const MAX_CALLBACK_TOKENS: usize = 1024;
pub const MAX_STORE_BYTES: usize = 512 * 1024;
pub const MAX_OUTBOUND_QUEUE: usize = 256;
pub const PAIRING_TTL_MS: u64 = 10 * 60 * 1000;
pub const PAIRING_MAX_ATTEMPTS: u8 = 10;
pub const MAX_CHAT_LABEL_CHARS: usize = 120;
/// Telegram's hard message limit is 4096 UTF-16 code units; keep safe headroom.
pub const TELEGRAM_TEXT_UTF16_LIMIT: usize = 4000;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Validates a Telegram Bot API token (`<numeric_bot_id>:<secret>`).
/// Rejects whitespace, control characters, path separators, and query/fragment delimiters
/// so a token can never alter the Bot API request URL path.
pub fn validate_bot_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(20..=128).contains(&trimmed.len()) {
        return Err("Telegram bot token length is invalid");
    }
    let Some((id_part, secret_part)) = trimmed.split_once(':') else {
        return Err("Telegram bot token must have the form <bot_id>:<secret>");
    };
    if !(5..=20).contains(&id_part.len()) || !id_part.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Telegram bot token ID prefix is invalid");
    }
    if !(14..=100).contains(&secret_part.len())
        || !secret_part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("Telegram bot token secret format is invalid");
    }
    Ok(trimmed.to_owned())
}

/// Returns a non-secret display mask (`<bot_id>:***`) revealing zero secret characters.
pub fn mask_bot_token(token: &str) -> String {
    match token.split_once(':') {
        Some((id_part, _)) if !id_part.is_empty() => format!("{id_part}:***"),
        _ => "***".to_owned(),
    }
}

pub fn validate_chat_id(chat_id: i64) -> Result<i64, &'static str> {
    if chat_id == 0 {
        return Err("Telegram chatId must be non-zero");
    }
    Ok(chat_id)
}

pub fn validate_message_thread_id(message_thread_id: i64) -> Result<i64, &'static str> {
    if message_thread_id <= 0 {
        return Err("Telegram messageThreadId must be positive");
    }
    Ok(message_thread_id)
}

pub fn sanitize_label(raw: &str) -> Option<String> {
    let cleaned: String =
        raw.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return None;
    }
    let truncated: String = cleaned.chars().take(MAX_CHAT_LABEL_CHARS).collect();
    Some(truncated)
}

/// Truncates plain text to at most `max_utf16` UTF-16 code units without splitting UTF-8 codepoints.
pub fn truncate_utf16(text: &str, max_utf16: usize) -> String {
    let mut units = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let len16 = ch.len_utf16();
        if units + len16 > max_utf16 {
            let suffix = "…";
            let mut out = text[..end].to_owned();
            while out.encode_utf16().count() + suffix.encode_utf16().count() > max_utf16 {
                out.pop();
            }
            out.push_str(suffix);
            return out;
        }
        units += len16;
        end = idx + ch.len_utf8();
    }
    text.to_owned()
}

/// Normalizes a user-entered pairing code (case-insensitive, ignores spaces/hyphens) for hashing.
pub fn normalize_pairing_code(raw: &str) -> Option<String> {
    let cleaned: String =
        raw.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    if !(6..=32).contains(&cleaned.len()) || !cleaned.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(cleaned)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedChat {
    pub chat_id: i64,
    pub chat_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Canonical Telegram user ID of the human who redeemed the one-time pairing code.
    /// Enforced on every inbound update so other members of a group chat cannot steer sessions.
    pub paired_by_user_id: i64,
    pub paired_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBinding {
    pub thread_id: String,
    pub chat_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingPreview {
    pub expires_at: u64,
    pub remaining_attempts: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_token: Option<String>,
    pub auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_chat_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pairing: Option<PairingPreview>,
    pub paired_chats: Vec<PairedChat>,
    pub bindings: Vec<ThreadBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_poll_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChallengeInfo {
    pub code: String,
    pub expires_at: u64,
}

fn command_targets_this_bot(cmd: &str, bot_username: Option<&str>) -> Option<String> {
    let (base, target) = match cmd.split_once('@') {
        Some((b, mention)) => (b, Some(mention)),
        None => (cmd, None),
    };
    if let Some(mention) = target {
        let Some(expected) = bot_username else {
            return None;
        };
        if !mention.eq_ignore_ascii_case(expected) {
            return None;
        }
    }
    if base.len() < 2 || !base.starts_with('/') {
        return None;
    }
    Some(base.to_ascii_lowercase())
}

/// Extracts `<CODE>` from `/pair <CODE>`, `/pair@botname <CODE>`, `/start <CODE>`,
/// or `/start@botname <CODE>` (case-insensitive, honoring `@botname` when present).
pub fn parse_pairing_command(text: &str, bot_username: Option<&str>) -> Option<String> {
    let mut parts = text.trim().split_whitespace();
    let cmd = command_targets_this_bot(parts.next()?, bot_username)?;
    if !matches!(cmd.as_str(), "/pair" | "/start") {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() || rest.len() > 3 {
        return None;
    }
    normalize_pairing_code(&rest.join(""))
}

/// Parses a Telegram slash command (e.g. `/threads` or `/unpair@botname`) into its lowercase verb,
/// ignoring commands addressed to another bot in multi-bot groups.
pub fn parse_slash_command(text: &str, bot_username: Option<&str>) -> Option<String> {
    let first = text.trim().split_whitespace().next()?;
    command_targets_this_bot(first, bot_username)
}
