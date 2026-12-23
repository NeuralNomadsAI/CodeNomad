//! Domain types, bounds, validation, and OpenCode prompt framing for Direct threads (`Fil direct`).
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

use crate::opencode::prompt::{BASE64_MARKER, data_uri};

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub const MAX_THREADS: usize = 128;
pub const MAX_MESSAGES_PER_THREAD: usize = 200;
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_LABEL_CHARS: usize = 64;
pub const MAX_TEXT_CHARS: usize = 4_000;
pub const MAX_CHOICES: usize = 8;
pub const MAX_CHOICE_ID_CHARS: usize = 64;
pub const MAX_CHOICE_LABEL_CHARS: usize = 120;
pub const MAX_CLIENT_MESSAGE_ID_CHARS: usize = 128;
pub const MAX_SOURCE_FIELD_CHARS: usize = 128;
/// File names and types are kept in the store, which other threads share.
pub const MAX_FILE_FIELD_CHARS: usize = 255;
pub const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTarget {
    pub session_id: String,
    pub directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRef {
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sender {
    Agent,
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Info,
    Update,
    Question,
    Decision,
    Reply,
}

impl MessageKind {
    pub fn is_agent_kind(self) -> bool {
        matches!(self, Self::Info | Self::Update | Self::Question | Self::Decision)
    }

    pub fn expects_reply(self) -> bool {
        matches!(self, Self::Question | Self::Decision)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryStatus {
    Pending,
    Delivered,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryState {
    pub status: DeliveryStatus,
    pub opencode_message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub attempts: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FormStatus {
    Pending,
    Answered,
    Cancelled,
}

/// A native OpenCode question form shown as a card. OpenCode owns its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormCard {
    pub id: String,
    pub session_id: String,
    pub title: String,
    pub fields: Vec<serde_json::Value>,
    pub status: FormStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<serde_json::Value>,
}

/// A file attached to a reply, as OpenCode's prompt takes it: `uri` is `data:<mime>;base64,<bytes>`.
/// It lives for one request only; a retry sends it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyFile {
    pub name: String,
    pub uri: String,
}

/// What a message keeps of an attached file. `sha256` digests its bytes, as the session-attachment route does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub sha256: String,
}

pub fn describe_file(file: &ReplyFile) -> Result<MessageFile, &'static str> {
    let invalid = "attachment must be a base64 data URI";
    let (metadata, payload) = data_uri(&file.uri).ok_or(invalid)?;
    let mime = &metadata[..BASE64_MARKER.find(metadata).ok_or(invalid)?.start()];
    let bytes = STANDARD.decode(payload).map_err(|_| "attachment data is invalid")?;
    Ok(MessageFile {
        name: sanitize_line(&file.name, MAX_FILE_FIELD_CHARS)?,
        mime: sanitize_line(mime, MAX_FILE_FIELD_CHARS)?,
        size: bytes.len() as u64,
        sha256: crate::sessions::user_files::digest(&bytes),
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectMessage {
    pub id: String,
    pub thread_id: String,
    pub sender: Sender,
    pub kind: MessageKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<MessageFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<DeliveryState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<FormCard>,
}

impl DirectMessage {
    /// Whether an unseen message still deserves the user's attention.
    pub fn counts_as_unread(&self) -> bool {
        self.sender == Sender::Agent && self.form.as_ref().is_none_or(|form| form.status == FormStatus::Pending)
    }

    pub fn has_pending_form(&self) -> bool {
        self.form.as_ref().is_some_and(|form| form.status == FormStatus::Pending)
    }

    /// The text, or the file names of a reply made of files alone.
    pub fn readable_text(&self) -> Cow<'_, str> {
        if self.text.is_empty() {
            self.files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>().join(", ").into()
        } else {
            self.text.as_str().into()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectThread {
    pub id: String,
    pub target: ThreadTarget,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub unread_count: u32,
    pub needs_reply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub messages: Vec<DirectMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectThreadSummary {
    pub id: String,
    pub target: ThreadTarget,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub unread_count: u32,
    pub needs_reply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub message_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message: Option<DirectMessage>,
}

impl DirectThread {
    pub fn summary(&self) -> DirectThreadSummary {
        DirectThreadSummary {
            id: self.id.clone(),
            target: self.target.clone(),
            title: self.title.clone(),
            label: self.label.clone(),
            unread_count: self.unread_count,
            needs_reply: self.needs_reply,
            last_read_message_id: self.last_read_message_id.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            message_count: self.messages.len(),
            last_message: self.messages.last().cloned(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedStore {
    pub version: u32,
    pub threads: Vec<DirectThread>,
}

pub fn new_id(prefix: &str) -> Result<String, &'static str> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| "entropy unavailable")?;
    let mut out = String::with_capacity(prefix.len() + 16);
    out.push_str(prefix);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Generates an OpenCode ascending message ID (`msg_<12 hex><14 base62>`), matching
/// `crates/codenomad-client/src/prompt.rs::message_id`.
pub fn new_opencode_message_id(now_ms: u64) -> Result<String, &'static str> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let mut value = (now_ms << 12).saturating_add(1);
    let _ = LAST.try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
        value = value.max(last.saturating_add(1));
        Some(value)
    });
    let mut bytes = [0u8; 14];
    getrandom::fill(&mut bytes).map_err(|_| "entropy unavailable")?;
    const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut id = format!("msg_{:012x}", value & 0xffff_ffff_ffff);
    id.extend(bytes.iter().map(|b| BASE62[usize::from(*b) % 62] as char));
    Ok(id)
}

pub fn valid_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

pub fn valid_id_segment(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn valid_thread_id(value: &str) -> bool {
    value.strip_prefix("dth_").is_some_and(|rest| valid_id_segment(rest, 60))
}

pub fn valid_message_id(value: &str) -> bool {
    value.strip_prefix("dmsg_").is_some_and(|rest| valid_id_segment(rest, 59))
}

pub fn valid_mission_id(value: &str) -> bool {
    value.strip_prefix("msn_").is_some_and(|rest| valid_id_segment(rest, 124))
}

pub fn sanitize_line(raw: &str, max_chars: usize) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return Err("invalid field length");
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("control characters are not allowed");
    }
    Ok(trimmed.to_owned())
}

pub fn sanitize_text(raw: &str, max_chars: usize) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return Err("invalid text length");
    }
    if trimmed.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err("control characters are not allowed");
    }
    Ok(trimmed.to_owned())
}

pub fn validate_source_ref(raw: SourceRef) -> Result<SourceRef, &'static str> {
    let kind = sanitize_line(&raw.kind, MAX_SOURCE_FIELD_CHARS)?;
    let id = sanitize_line(&raw.id, MAX_SOURCE_FIELD_CHARS)?;
    let version = match raw.version {
        Some(v) if !v.trim().is_empty() => Some(sanitize_line(&v, MAX_SOURCE_FIELD_CHARS)?),
        _ => None,
    };
    Ok(SourceRef { kind, id, version })
}

pub fn validate_choices(raw: Vec<Choice>) -> Result<Vec<Choice>, &'static str> {
    if raw.len() > MAX_CHOICES {
        return Err("too many choices");
    }
    let mut seen = HashSet::with_capacity(raw.len());
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let id = item.id.trim().to_owned();
        if !valid_token(&id, MAX_CHOICE_ID_CHARS) || !seen.insert(id.clone()) {
            return Err("invalid or duplicate choice id");
        }
        let label = sanitize_line(&item.label, MAX_CHOICE_LABEL_CHARS)?;
        out.push(Choice { id, label });
    }
    Ok(out)
}

/// Frames a human direct-thread reply for delivery into the target OpenCode session.
/// Explicitly distinguishes direct messages from permission approvals, forms, and Wayfinder gates.
pub fn format_session_prompt(
    thread: &DirectThread,
    reply: &DirectMessage,
    choice_label: Option<&str>,
    spoken: bool,
) -> String {
    let mut header = format!("[CodeNomad Direct Reply · thread={} · message={}]", thread.id, reply.id);
    if let Some(target_msg) = reply.in_reply_to.as_deref() {
        header.push_str(&format!("\n[In reply to: {target_msg}]"));
    }
    if let Some(choice_id) = reply.choice_id.as_deref() {
        match choice_label {
            Some(label) => header.push_str(&format!("\n[Selected choice: {label} ({choice_id})]")),
            None => header.push_str(&format!("\n[Selected choice: {choice_id}]")),
        }
    }
    if let Some(src) = reply.source_ref.as_ref() {
        match src.version.as_deref() {
            Some(ver) => header.push_str(&format!("\n[Source: {}:{}@{}]", src.kind, src.id, ver)),
            None => header.push_str(&format!("\n[Source: {}:{}]", src.kind, src.id)),
        }
    }
    header.push_str(
        "\n[Note: Direct-thread user reply. This does not grant permission approval, answer a native form, or record a Wayfinder human gate.]",
    );
    if spoken {
        header.push_str(
            "\n[Note: The user hears your answer read aloud. Answer in this Direct thread in a few plain spoken sentences, without code, lists or IDs.]",
        );
    }
    header.push_str("\n\n");
    header.push_str(&reply.text);
    header
}
