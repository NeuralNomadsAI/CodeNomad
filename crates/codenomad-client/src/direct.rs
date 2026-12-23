//! Typed client contract for CodeNomad Direct threads (`/api/direct/*`).
//! Shared across desktop, mobile (Android/iOS), and WebAssembly (`wasm32`) clients.
use crate::backend::Backend;
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const ROOT: &str = "/api/direct/threads";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Server capability: replies take `files`. A server without it refuses a request that has any.
pub const ATTACHMENTS_CAPABILITY: &str = "direct-attachments";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    NotFound,
    Invalid,
    Conflict,
    Unavailable,
}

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

/// A native question form, answered under its own ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormCard {
    pub id: String,
    pub session_id: String,
    pub title: String,
    pub fields: Vec<serde_json::Value>,
    pub status: FormStatus,
    #[serde(default)]
    pub answer: Option<serde_json::Value>,
}

/// What a message keeps of an attached file. To show it, read the session attachment
/// [`crate::content::Reference`] made of `delivery.opencode_message_id`, its index and `sha256`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectMessage {
    pub id: String,
    pub thread_id: String,
    pub sender: Sender,
    pub kind: MessageKind,
    pub text: String,
    #[serde(default)]
    pub files: Vec<MessageFile>,
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub choice_id: Option<String>,
    #[serde(default)]
    pub source_ref: Option<SourceRef>,
    #[serde(default)]
    pub client_message_id: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    pub created_at: u64,
    #[serde(default)]
    pub delivery: Option<DeliveryState>,
    #[serde(default)]
    pub form: Option<FormCard>,
}

impl DirectMessage {
    /// The text, or the file names of a reply made of files alone.
    pub fn readable_text(&self) -> std::borrow::Cow<'_, str> {
        if self.text.is_empty() {
            let names: Vec<_> = self.files.iter().map(|file| file.name.as_str()).collect();
            names.join(", ").into()
        } else {
            self.text.as_str().into()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectThreadSummary {
    pub id: String,
    pub target: ThreadTarget,
    pub title: String,
    #[serde(default)]
    pub label: Option<String>,
    pub unread_count: u32,
    pub needs_reply: bool,
    #[serde(default)]
    pub last_read_message_id: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub message_count: usize,
    #[serde(default)]
    pub last_message: Option<DirectMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectThread {
    pub id: String,
    pub target: ThreadTarget,
    pub title: String,
    #[serde(default)]
    pub label: Option<String>,
    pub unread_count: u32,
    pub needs_reply: bool,
    #[serde(default)]
    pub last_read_message_id: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub messages: Vec<DirectMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRequest {
    pub client_message_id: String,
    /// May be empty when `files` is not.
    pub text: String,
    /// The composer's prompt files: `name` and a [`crate::prompt::inline_uri`], nothing else.
    /// The server keeps no contents, so a retry carries them again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<crate::prompt::File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
    /// The answer will be read aloud. Sent as a query, which older servers ignore.
    #[serde(skip)]
    pub spoken: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyResponse {
    pub thread: DirectThread,
    pub message: DirectMessage,
    pub deduplicated: bool,
}

#[derive(Deserialize)]
struct ThreadsEnvelope {
    threads: Vec<DirectThreadSummary>,
}

#[derive(Deserialize)]
struct ThreadEnvelope {
    thread: DirectThread,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<&'a str>,
}

pub fn valid_thread_id(id: &str) -> bool {
    id.strip_prefix("dth_")
        .is_some_and(|rest| valid_token(rest, 60))
}

fn valid_form_id(id: &str) -> bool {
    valid_token(id, 120)
}

fn valid_token(id: &str, max: usize) -> bool {
    !id.is_empty()
        && id.len() <= max
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn map_status(status: StatusCode) -> Result<(), Error> {
    match status {
        StatusCode::OK => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Unauthorized),
        StatusCode::NOT_FOUND => Err(Error::NotFound),
        StatusCode::CONFLICT => Err(Error::Conflict),
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => Err(Error::Invalid),
        _ => Err(Error::Unavailable),
    }
}

async fn decode_json<T: DeserializeOwned>(response: Response) -> Result<T, Error> {
    map_status(response.status())?;
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = futures_lite::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|_| Error::Unavailable)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Error::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)
}

pub async fn list_threads(backend: &Backend) -> Result<Vec<DirectThreadSummary>, Error> {
    let url = format!("{}{ROOT}", backend.base.trim_end_matches('/'));
    let response = backend
        .client
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json::<ThreadsEnvelope>(response)
        .await
        .map(|env| env.threads)
}

pub async fn get_thread(backend: &Backend, thread_id: &str) -> Result<DirectThread, Error> {
    if !valid_thread_id(thread_id) {
        return Err(Error::Invalid);
    }
    let url = format!("{}{ROOT}/{thread_id}", backend.base.trim_end_matches('/'));
    let response = backend
        .client
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json::<ThreadEnvelope>(response)
        .await
        .map(|env| env.thread)
}

pub async fn send_reply(
    backend: &Backend,
    thread_id: &str,
    request: &ReplyRequest,
) -> Result<ReplyResponse, Error> {
    if !valid_thread_id(thread_id) {
        return Err(Error::Invalid);
    }
    let query = if request.spoken { "?spoken=true" } else { "" };
    let url = format!(
        "{}{ROOT}/{thread_id}/replies{query}",
        backend.base.trim_end_matches('/')
    );
    let response = backend
        .client
        .post(url)
        .json(request)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(response).await
}

/// Answers a question form, or dismisses it without an `answer`.
pub async fn settle_form(
    backend: &Backend,
    thread_id: &str,
    form_id: &str,
    answer: Option<&serde_json::Value>,
) -> Result<DirectThread, Error> {
    if !valid_thread_id(thread_id) || !valid_form_id(form_id) {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/{thread_id}/forms/{form_id}",
        backend.base.trim_end_matches('/')
    );
    let request = match answer {
        Some(answer) => backend
            .client
            .post(format!("{url}/reply"))
            .json(&serde_json::json!({ "answer": answer })),
        None => backend.client.delete(url),
    };
    let response = request.send().await.map_err(|_| Error::Unavailable)?;
    decode_json::<ThreadEnvelope>(response)
        .await
        .map(|env| env.thread)
}

pub async fn mark_read(
    backend: &Backend,
    thread_id: &str,
    message_id: Option<&str>,
) -> Result<DirectThread, Error> {
    if !valid_thread_id(thread_id) {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/{thread_id}/read",
        backend.base.trim_end_matches('/')
    );
    let response = backend
        .client
        .post(url)
        .json(&ReadRequest { message_id })
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json::<ThreadEnvelope>(response)
        .await
        .map(|env| env.thread)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_id_validation_rejects_traversal_and_malformed_ids() {
        assert!(valid_thread_id("dth_0123456789abcdef"));
        assert!(!valid_thread_id("dth_"));
        assert!(!valid_thread_id("dth_../evil"));
        assert!(!valid_thread_id("other_1234"));
    }

    #[test]
    fn reply_response_deserializes_with_source_ref_and_delivery_state() {
        let json = serde_json::json!({
            "thread": {
                "id": "dth_0123456789abcdef",
                "target": { "sessionId": "ses_1", "directory": "/repo", "missionId": "msn_1" },
                "title": "Orion",
                "label": "Orion",
                "unreadCount": 0,
                "needsReply": false,
                "lastReadMessageId": "dmsg_2",
                "createdAt": 1000,
                "updatedAt": 2000,
                "messages": []
            },
            "message": {
                "id": "dmsg_2",
                "threadId": "dth_0123456789abcdef",
                "sender": "user",
                "kind": "reply",
                "text": "Approved",
                "inReplyTo": "dmsg_1",
                "choiceId": "ok",
                "sourceRef": { "kind": "workflow_visa", "id": "ORI_010_020", "version": "v3" },
                "clientMessageId": "cid-1",
                "createdAt": 2000,
                "delivery": {
                    "status": "delivered",
                    "opencodeMessageId": "msg_000000000001aaaaaaaaaaaaaa",
                    "deliveredAt": 2001,
                    "attempts": 1
                }
            },
            "deduplicated": false
        });
        let parsed: ReplyResponse = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.thread.id, "dth_0123456789abcdef");
        assert_eq!(
            parsed
                .message
                .source_ref
                .as_ref()
                .and_then(|s| s.version.as_deref()),
            Some("v3")
        );
        assert_eq!(
            parsed.message.delivery.as_ref().map(|d| d.status),
            Some(DeliveryStatus::Delivered)
        );
    }
}
