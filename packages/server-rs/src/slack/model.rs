//! Domain types, bounds, validation, and safe masking for the native Slack bridge.
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_PAIRED_CHANNELS: usize = 16;
pub const MAX_BINDINGS: usize = 128;
pub const MAX_MIRRORED_MESSAGES: usize = 1024;
pub const MAX_MIRRORED_DIRECT_IDS: usize = 2048;
pub const MAX_CALLBACK_TOKENS: usize = 1024;
pub const MAX_STORE_BYTES: usize = 512 * 1024;
pub const MAX_OUTBOUND_QUEUE: usize = 256;
pub const PAIRING_TTL_MS: u64 = 10 * 60 * 1000;
pub const PAIRING_MAX_ATTEMPTS: u8 = 10;
pub const MAX_LABEL_CHARS: usize = 120;
/// Safe ceiling below Slack's 4000-character message/block text limit.
pub const SLACK_TEXT_CHAR_LIMIT: usize = 3900;
/// Slack Block Kit `section` block text ceiling.
pub const SLACK_SECTION_CHAR_LIMIT: usize = 2900;
/// Slack Block Kit button `plain_text` ceiling.
pub const SLACK_BUTTON_TEXT_LIMIT: usize = 75;

pub use crate::direct::bridge_common::normalize_pairing_code;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Validates a Slack Bot User OAuth token (`xoxb-...`), ASCII graphic, 24..=256 chars.
pub fn validate_bot_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(24..=256).contains(&trimmed.len()) {
        return Err("Slack bot token length is invalid");
    }
    if !trimmed.starts_with("xoxb-") {
        return Err("Slack bot token must start with xoxb-");
    }
    if !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Slack bot token contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates a Slack App-Level token (`xapp-...`, `connections:write`), ASCII graphic, 24..=256 chars.
pub fn validate_app_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(24..=256).contains(&trimmed.len()) {
        return Err("Slack app-level token length is invalid");
    }
    if !trimmed.starts_with("xapp-") {
        return Err("Slack app-level token must start with xapp-");
    }
    if !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Slack app-level token contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Returns a non-secret display mask (`xoxb-***`) revealing zero secret characters.
pub fn mask_bot_token(token: &str) -> String {
    if token.starts_with("xoxb-") { "xoxb-***".to_owned() } else { "***".to_owned() }
}

/// Returns a non-secret display mask (`xapp-***`) revealing zero secret characters.
pub fn mask_app_token(token: &str) -> String {
    if token.starts_with("xapp-") { "xapp-***".to_owned() } else { "***".to_owned() }
}

/// Validates a Slack DM channel ID (`D...`, 4..=32 ASCII uppercase/digits).
pub fn validate_channel_id(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(4..=32).contains(&trimmed.len())
        || !trimmed.starts_with('D')
        || !trimmed.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err("Slack channelId must be a valid DM channel ID (D...)");
    }
    Ok(trimmed.to_owned())
}

/// Validates a Slack user ID (`U...` or `W...`, 4..=32 ASCII uppercase/digits).
pub fn validate_user_id(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(4..=32).contains(&trimmed.len())
        || !matches!(trimmed.as_bytes().first(), Some(b'U' | b'W'))
        || !trimmed.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err("Slack user ID is invalid");
    }
    Ok(trimmed.to_owned())
}

/// Validates a Slack message/thread timestamp (`<digits>.<digits>`, e.g. `1700000000.000100`).
pub fn validate_thread_ts(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(3..=32).contains(&trimmed.len()) {
        return Err("Slack threadTs is invalid");
    }
    let Some((secs, frac)) = trimmed.split_once('.') else {
        return Err("Slack threadTs must have the form <seconds>.<microseconds>");
    };
    if secs.is_empty()
        || frac.is_empty()
        || secs.len() > 16
        || frac.len() > 12
        || !secs.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("Slack threadTs must contain digits around a decimal point");
    }
    Ok(trimmed.to_owned())
}

pub fn sanitize_label(raw: &str) -> Option<String> {
    crate::direct::bridge_common::sanitize_label(raw, MAX_LABEL_CHARS)
}

/// Truncates plain text to at most `max_chars` Unicode scalar values without splitting UTF-8.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut count = 0usize;
    for (idx, _) in text.char_indices() {
        if count == max_chars {
            let mut out = text[..idx].to_owned();
            if out.chars().count() >= max_chars {
                out.pop();
            }
            if max_chars >= 1 {
                out.push('…');
            }
            return out;
        }
        count += 1;
    }
    text.to_owned()
}

/// Splits text into chunks of at most `max_chars` Unicode characters for Slack Block Kit sections.
pub fn split_section_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() || max_chars == 0 {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut count = 0usize;
    for (idx, _) in text.char_indices() {
        if count == max_chars {
            chunks.push(text[start..idx].to_owned());
            start = idx;
            count = 0;
        }
        count += 1;
    }
    if start < text.len() {
        chunks.push(text[start..].to_owned());
    }
    chunks
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedChannel {
    pub channel_id: String,
    pub team_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_name: Option<String>,
    /// Canonical Slack user ID of the human who redeemed the one-time pairing code.
    /// Strictly enforced on every inbound message and interactive action.
    pub paired_by_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub paired_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBinding {
    pub thread_id: String,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_label: Option<String>,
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
pub struct SlackStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_bot_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_app_token: Option<String>,
    pub auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pairing: Option<PairingPreview>,
    pub paired_channels: Vec<PairedChannel>,
    pub bindings: Vec<ThreadBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChallengeInfo {
    pub code: String,
    pub expires_at: u64,
}

/// Extracts `<CODE>` from `pair <CODE>` or `/pair <CODE>` (case-insensitive).
pub fn parse_pairing_command(text: &str) -> Option<String> {
    let mut parts = text.trim().split_whitespace();
    let verb = parts.next()?;
    if !verb.eq_ignore_ascii_case("pair") && !verb.eq_ignore_ascii_case("/pair") {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() || rest.len() > 3 {
        return None;
    }
    normalize_pairing_code(&rest.join(""))
}

/// Parses a raw pairing code (e.g. `CN-XXXXX-XXXXX`) when an active challenge exists.
pub fn parse_raw_pairing_code(text: &str) -> Option<String> {
    let parts: Vec<&str> = text.trim().split_whitespace().collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    normalize_pairing_code(&parts.join(""))
}

/// Returns true when the text is an explicit `unpair` or `/unpair` command.
pub fn is_unpair_command(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.eq_ignore_ascii_case("unpair") || trimmed.eq_ignore_ascii_case("/unpair")
}

/// Returns true when the text is a `/threads` inspection command.
pub fn is_threads_command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/threads")
}
