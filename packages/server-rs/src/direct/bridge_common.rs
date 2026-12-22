//! Shared primitives for native external Direct-channel bridges (Telegram, Discord, Slack).
//! Centralizes cross-bridge echo/fan-out suppression, one-time pairing codes, opaque callback
//! tokens, and safe label/text bounds so every messenger bridge enforces identical invariants.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

/// Device ID prefixes emitted by external messaging bridges.
/// Any human reply originating from one of these prefixes is never re-mirrored to any external
/// bridge, preventing both self-echo and involuntary cross-bridge fan-out.
pub const EXTERNAL_BRIDGE_DEVICE_PREFIXES: &[&str] = &["telegram:", "discord:", "slack:"];

pub fn is_external_bridge_device(device_id: Option<&str>) -> bool {
    device_id.is_some_and(|id| EXTERNAL_BRIDGE_DEVICE_PREFIXES.iter().any(|prefix| id.starts_with(prefix)))
}

/// Generates a 16-byte URL-safe opaque callback/interaction token.
pub fn random_callback_token() -> Result<String, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Secure random source unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Generates an unambiguous 10-character pairing code (`CN-XXXXX-XXXXX`, 50 bits of entropy).
pub fn generate_pairing_code() -> Result<String, &'static str> {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(|_| "Secure random source unavailable")?;
    let chars: Vec<char> = bytes.iter().map(|b| ALPHABET[(*b as usize) & 31] as char).collect();
    let left: String = chars[..5].iter().collect();
    let right: String = chars[5..].iter().collect();
    Ok(format!("CN-{left}-{right}"))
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

pub fn hash_pairing_code(normalized: &str) -> String {
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub fn sanitize_label(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String =
        raw.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.chars().take(max_chars).collect())
}

/// Truncates plain text to at most `max_utf16` UTF-16 code units without splitting UTF-8 codepoints.
pub fn truncate_utf16(text: &str, max_utf16: usize) -> String {
    if max_utf16 == 0 {
        return String::new();
    }
    let mut units = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let len16 = ch.len_utf16();
        if units + len16 > max_utf16 {
            let suffix = "…";
            let mut out = text[..end].to_owned();
            while out.encode_utf16().count() + suffix.encode_utf16().count() > max_utf16 {
                if out.pop().is_none() {
                    break;
                }
            }
            if out.encode_utf16().count() + suffix.encode_utf16().count() <= max_utf16 {
                out.push_str(suffix);
            }
            return out;
        }
        units += len16;
        end = idx + ch.len_utf8();
    }
    text.to_owned()
}
