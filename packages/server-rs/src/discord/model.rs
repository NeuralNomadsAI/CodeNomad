//! Domain types, bounds, validation, command parsing, and safe masking for the native Discord bridge.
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
/// Discord's hard message content limit is 2000 Unicode characters.
pub const DISCORD_TEXT_CHAR_LIMIT: usize = 2000;
/// Discord button labels allow up to 80 Unicode characters.
pub const DISCORD_BUTTON_LABEL_LIMIT: usize = 80;
/// Discord allows at most 5 action rows with up to 5 buttons per row (25 total).
pub const DISCORD_MAX_BUTTON_ROWS: usize = 5;
pub const DISCORD_BUTTONS_PER_ROW: usize = 5;

pub use crate::direct::bridge_common::normalize_pairing_code;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Validates a Discord Bot token: non-empty ASCII graphic string, 32..=256 bytes,
/// with no whitespace or control characters.
pub fn validate_bot_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(32..=256).contains(&trimmed.len()) {
        return Err("Discord bot token length is invalid");
    }
    if !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Discord bot token contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Returns a non-secret display mask (`<short_prefix>:***`) revealing zero secret characters.
pub fn mask_bot_token(token: &str) -> String {
    let trimmed = token.trim();
    if let Some((prefix, _)) = trimmed.split_once('.')
        && prefix.len() >= 4
    {
        let short: String = prefix.chars().take(6).collect();
        return format!("{short}:***");
    }
    if trimmed.len() >= 8 {
        let short: String = trimmed.chars().take(4).collect();
        return format!("{short}:***");
    }
    "***".to_owned()
}

/// Validates a Discord numeric snowflake ID (`1..=22` ASCII digits, non-zero u64).
pub fn validate_snowflake(raw: &str, err: &'static str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(1..=22).contains(&trimmed.len())
        || !trimmed.bytes().all(|b| b.is_ascii_digit())
        || trimmed.parse::<u64>().ok().filter(|v| *v > 0).is_none()
    {
        return Err(err);
    }
    Ok(trimmed.to_owned())
}

pub fn validate_channel_id(raw: &str) -> Result<String, &'static str> {
    validate_snowflake(raw, "Discord channelId must be a valid numeric snowflake")
}

pub fn sanitize_label(raw: &str) -> Option<String> {
    crate::direct::bridge_common::sanitize_label(raw, MAX_LABEL_CHARS)
}

/// Truncates plain text to at most `max_chars` Unicode scalar values without splitting UTF-8
/// boundaries, handling `0` and `1` cleanly.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        return prefix;
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = prefix.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Strips a leading `<@bot_id>` or `<@!bot_id>` mention prefix from an inbound message.
pub fn strip_bot_mention<'a>(text: &'a str, bot_id: Option<&str>) -> &'a str {
    let trimmed = text.trim();
    let Some(id) = bot_id.filter(|id| !id.is_empty()) else {
        return trimmed;
    };
    let mention_plain = format!("<@{id}>");
    let mention_nick = format!("<@!{id}>");
    if let Some(rest) = trimmed.strip_prefix(&mention_plain).or_else(|| trimmed.strip_prefix(&mention_nick)) {
        rest.trim()
    } else {
        trimmed
    }
}

/// Extracts a normalized pairing code from `!pair <CODE>`, `/pair <CODE>`, `pair <CODE>`,
/// or a raw `CN-XXXXX-XXXXX` code when a pairing challenge is currently active.
pub fn parse_pairing_command(text: &str, allow_raw_code: bool) -> Option<String> {
    let trimmed = text.trim();
    let mut parts = trimmed.split_whitespace();
    let first = parts.next()?;
    let lower = first.to_ascii_lowercase();
    if matches!(lower.as_str(), "!pair" | "/pair" | "pair") {
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() || rest.len() > 3 {
            return None;
        }
        return normalize_pairing_code(&rest.join(""));
    }
    if allow_raw_code {
        let all: Vec<&str> = trimmed.split_whitespace().collect();
        if (1..=3).contains(&all.len()) {
            let joined = all.join("");
            if let Some(normalized) = normalize_pairing_code(&joined)
                && normalized.starts_with("CN")
                && normalized.len() == 12
            {
                return Some(normalized);
            }
        }
    }
    None
}

/// Parses a paired bridge command (`!unpair`, `/unpair`, `!threads`, `/threads`).
pub fn parse_bridge_command(text: &str) -> Option<String> {
    let first = text.trim().split_whitespace().next()?;
    if first.len() < 2 || !matches!(first.as_bytes()[0], b'!' | b'/') {
        return None;
    }
    let verb = first[1..].to_ascii_lowercase();
    match verb.as_str() {
        "unpair" | "threads" => Some(verb),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedChannel {
    pub channel_id: String,
    pub channel_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Canonical Discord user ID of the human who redeemed the one-time pairing code.
    /// Enforced on every inbound message and button interaction.
    pub paired_by_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_by_username: Option<String>,
    pub paired_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBinding {
    pub thread_id: String,
    pub channel_id: String,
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
pub struct DiscordStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_token: Option<String>,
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
