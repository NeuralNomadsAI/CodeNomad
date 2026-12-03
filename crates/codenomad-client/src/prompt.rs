//! Native prompt fields; mentions use UTF-16 offsets, independently of the editor.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Map, Value};

pub const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

pub fn inline_uri(mime: &str, bytes: &[u8]) -> String {
    let mut uri = format!("data:{mime};base64,");
    STANDARD.encode_string(bytes, &mut uri);
    uri
}

/// A new prompt's message ID in OpenCode's ascending form: the creation time in milliseconds
/// shifted by a 12-bit counter, as 12 hex digits, then 14 random base62 characters. OpenCode
/// orders a session's messages by ID, so a staged undo hides every message whose ID sorts at or
/// after its boundary: a prompt's ID must sort after every earlier message's.
pub fn message_id() -> crate::history::Result<String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    #[cfg(not(target_arch = "wasm32"))]
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "system clock before 1970")?
        .as_millis() as u64;
    #[cfg(target_arch = "wasm32")]
    let now = js_sys::Date::now() as u64;
    // Strictly increasing within this process, even when the clock steps back.
    let mut value = (now << 12) + 1;
    let _ = LAST.try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
        value = value.max(last + 1);
        Some(value)
    });
    let mut bytes = [0; 14];
    #[cfg(not(target_arch = "wasm32"))]
    getrandom::fill(&mut bytes).map_err(|_| "message entropy unavailable")?;
    #[cfg(target_arch = "wasm32")]
    web_sys::window()
        .ok_or("browser window required")?
        .crypto()
        .map_err(|_| "browser crypto unavailable")?
        .get_random_values_with_u8_array(&mut bytes)
        .map_err(|_| "message entropy unavailable")?;
    const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut id = format!("msg_{:012x}", value & 0xffff_ffff_ffff);
    id.extend(
        bytes
            .iter()
            .map(|byte| BASE62[usize::from(*byte) % 62] as char),
    );
    Ok(id)
}

#[derive(Debug)]
pub(crate) struct EncodeError(String);
impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for EncodeError {}

pub(crate) fn encode(input: &Prompt) -> Result<Vec<u8>, EncodeError> {
    encode_limited(input, MAX_BODY_BYTES).map_err(|error| EncodeError(error.to_string()))
}

/// Count the serialized body without allocating it. `inline_bytes` is the omitted
/// base64 payload of any data URIs in this projection (base64 needs no JSON escapes).
pub fn fits_body(input: &Prompt, inline_bytes: usize) -> bool {
    struct Remaining(usize);
    impl std::io::Write for Remaining {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(std::io::ErrorKind::FileTooLarge)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    MAX_BODY_BYTES
        .checked_sub(inline_bytes)
        .is_some_and(|remaining| serde_json::to_writer(Remaining(remaining), input).is_ok())
}

fn encode_limited(input: &Prompt, limit: usize) -> crate::history::Result<Vec<u8>> {
    struct Body(Vec<u8>, usize);
    impl std::io::Write for Body {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let new_len = self.0.len().saturating_add(bytes.len());
            if new_len > self.1 {
                return Err(std::io::Error::other(
                    "prompt request body exceeds its bound",
                ));
            }
            if new_len > self.0.capacity() {
                let capacity = new_len.max(self.0.capacity().saturating_mul(2)).min(self.1);
                self.0.reserve_exact(capacity - self.0.len());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut body = Body(Vec::new(), limit);
    serde_json::to_writer(&mut body, input)?;
    Ok(body.0)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Prompt {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<Agent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<Skill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<bool>,
    #[serde(skip)]
    pub instructions: Option<crate::session_instructions::SessionInstructions>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Queue,
    Steer,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Mention {
    pub start: usize,
    pub end: usize,
    pub text: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct File {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<FileSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention: Option<Mention>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FileSource {
    Inline,
    Uri { uri: String },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Agent {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention: Option<Mention>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Skill {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention: Option<Mention>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acknowledgement {
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptError {
    Rejected,
    Unconfirmed,
    AuthenticationRequired { before_dispatch: bool },
}
impl std::fmt::Display for PromptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => f.write_str("prompt was rejected"),
            Self::Unconfirmed => f.write_str("prompt receipt is unconfirmed"),
            Self::AuthenticationRequired { .. } => f.write_str("prompt requires authentication"),
        }
    }
}
impl std::error::Error for PromptError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_text_counts_against_the_serialization_budget() {
        let input = Prompt {
            text: "\0".repeat(12),
            ..Prompt::default()
        };
        let plain = serde_json::to_vec(&input).unwrap();
        assert!(plain.len() > input.text.len() * 6);
        assert_eq!(encode_limited(&input, plain.len()).unwrap(), plain);
        assert!(
            encode_limited(&input, plain.len() - 1)
                .unwrap_err()
                .to_string()
                .contains("exceeds its bound")
        );
    }
}
