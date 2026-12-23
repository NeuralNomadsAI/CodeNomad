//! Session JSON export and import client (`GET /api/workspaces/{id}/sessions/{session}/export`,
//! `POST /api/workspaces/{id}/sessions/import`). Export returns CLI-compatible `{ "info", "messages" }` UTF-8 JSON bytes preserving all unknown fields,
//! enforces the shared 32 MiB cap while streaming, never caches, never reconstructs from
//! displayed transcript history, and never retries a failed sanitized export in plaintext.
use std::{fmt, time::Duration};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::{
    backend::{Backend, OversizedResponse, read_bytes_limited, read_json_limited},
    history::{Result, valid_id},
};

pub const MAX_SESSION_EXPORT_BYTES: usize = 32 * 1024 * 1024;
const EXPORT_TIMEOUT: Duration = Duration::from_secs(35);
/// Above the server's own reads and its 60 s write.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(100);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionTransferError {
    /// Capability absent on server or OpenCode runtime (non-workspace/session 404, 405, or 501).
    Unavailable,
    /// Authentication required or invalidated (401).
    Unauthorized,
    /// Workspace missing or closed (404 "Workspace not found").
    WorkspaceUnavailable,
    /// Session missing or deleted (404 "Session not found").
    SessionUnavailable,
    /// Scope or carrier refusal (403).
    Forbidden(String),
    /// The transfer exceeded the 32 MiB server or client byte ceiling; never partial.
    TooLarge,
    /// Invalid workspace/session ID or rejected query (400 / 422).
    InvalidRequest(String),
    /// Temporary upstream or server unavailability (non-501 5xx).
    TemporaryUnavailable(String),
    /// Invalid UTF-8, invalid JSON, unexpected envelope, or mismatched `info.id`.
    UnexpectedResponse,
    /// Network or transport failure.
    Transport(String),
    /// Import of a conversation OpenCode already has; `openable` when this project may show it.
    AlreadyPresent { session: String, openable: bool },
    /// Import of messages another conversation already holds.
    MessagesPresent,
    /// Imported, but the server could not record the rules it gave the conversation.
    Unrecorded { session: String },
}

impl fmt::Display for SessionTransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("session_transfer_unavailable"),
            Self::Unauthorized => f.write_str("session_transfer_unauthorized"),
            Self::WorkspaceUnavailable => f.write_str("session_transfer_workspace_unavailable"),
            Self::SessionUnavailable => f.write_str("session_transfer_session_unavailable"),
            Self::Forbidden(msg) => write!(f, "session_transfer_forbidden: {msg}"),
            Self::TooLarge => f.write_str("session_transfer_too_large"),
            Self::InvalidRequest(msg) => write!(f, "session_transfer_invalid_request: {msg}"),
            Self::TemporaryUnavailable(msg) => {
                write!(f, "session_transfer_temporary_unavailable: {msg}")
            }
            Self::UnexpectedResponse => f.write_str("session_transfer_unexpected_response"),
            Self::Transport(msg) => write!(f, "session_transfer_transport: {msg}"),
            Self::AlreadyPresent { .. } => f.write_str("session_transfer_already_present"),
            Self::MessagesPresent => f.write_str("session_transfer_messages_present"),
            Self::Unrecorded { .. } => f.write_str("session_transfer_unrecorded"),
        }
    }
}

impl std::error::Error for SessionTransferError {}

#[derive(Deserialize)]
struct ExportInfoCheck {
    id: String,
}

#[derive(Deserialize)]
struct ExportTransferCheck<'a> {
    info: ExportInfoCheck,
    #[serde(borrow)]
    messages: &'a RawValue,
    #[serde(default, borrow)]
    data: Option<&'a RawValue>,
}

impl Backend {
    /// Exports the active session (`self.workspace` + `self.session`) as CLI-compatible
    /// `{ "info", "messages" }` UTF-8 JSON bytes.
    ///
    /// Pass `sanitize = true` for redacted export (partial redaction: titles, message text,
    /// file data, paths, and metadata are redacted, while identifiers, permissions, and subpath
    /// may remain) or `sanitize = false` only on explicit user choice.
    pub async fn export_session(&self, sanitize: bool) -> Result<Vec<u8>> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err(SessionTransferError::InvalidRequest(
                "invalid workspace or session id".into(),
            )
            .into());
        }
        if self.session.starts_with("ses_cn_schedule_") {
            return Err(SessionTransferError::Forbidden(
                "Session does not belong to workspace".into(),
            )
            .into());
        }
        let sanitize_str = if sanitize { "true" } else { "false" };
        let request = self
            .client
            .get(format!(
                "{}api/workspaces/{}/sessions/{}/export",
                self.base, self.workspace, self.session
            ))
            .query(&[("sanitize", sanitize_str)])
            .timeout(EXPORT_TIMEOUT);
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request
            .send()
            .await
            .map_err(|_| SessionTransferError::Transport("Session export request failed".into()))?;
        if !response.status().is_success() {
            let status = response.status();
            let message = if status == reqwest::StatusCode::NOT_FOUND {
                read_error_message(response).await
            } else {
                None
            };
            return Err(classify_status(status, message.as_deref()).into());
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_SESSION_EXPORT_BYTES as u64)
        {
            return Err(SessionTransferError::TooLarge.into());
        }
        let bytes = read_bytes_limited(response, MAX_SESSION_EXPORT_BYTES)
            .await
            .map_err(map_body_error)?;
        validate_export_bytes(&bytes, &self.session)?;
        Ok(bytes)
    }

    /// Imports an exported conversation into the project (`self.workspace`) and returns its ID.
    /// The server decides which of the file's settings survive. Never retried.
    pub async fn import_session(&self, file: Vec<u8>) -> Result<String> {
        if !valid_id(&self.workspace) {
            return Err(SessionTransferError::InvalidRequest("invalid workspace id".into()).into());
        }
        if file.len() > MAX_SESSION_EXPORT_BYTES {
            return Err(SessionTransferError::TooLarge.into());
        }
        let response = self
            .client
            .post(format!(
                "{}api/workspaces/{}/sessions/import",
                self.base, self.workspace
            ))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(file)
            .timeout(IMPORT_TIMEOUT)
            .send()
            .await
            .map_err(|_| SessionTransferError::Transport("Session import request failed".into()))?;
        let status = response.status();
        let body = read_json_limited(response, 4096).await.unwrap_or_default();
        let id = body["sessionID"]
            .as_str()
            .filter(|id| valid_id(id))
            .map(str::to_owned);
        if status.is_success() {
            let session = id.ok_or(SessionTransferError::UnexpectedResponse)?;
            return if body["recorded"] == false {
                Err(SessionTransferError::Unrecorded { session }.into())
            } else {
                Ok(session)
            };
        }
        Err(match (status, body["code"].as_str(), id) {
            (reqwest::StatusCode::CONFLICT, Some("exists"), Some(session)) => {
                SessionTransferError::AlreadyPresent {
                    session,
                    openable: body["openable"] == true,
                }
            }
            (reqwest::StatusCode::CONFLICT, Some("conflict"), _) => {
                SessionTransferError::MessagesPresent
            }
            _ => classify_status(status, body["error"].as_str()),
        }
        .into())
    }
}

async fn read_error_message(response: reqwest::Response) -> Option<String> {
    read_json_limited(response, 4096)
        .await
        .ok()
        .and_then(|body| {
            body["error"]
                .as_str()
                .or_else(|| body["message"].as_str())
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
}

fn classify_status(status: reqwest::StatusCode, message: Option<&str>) -> SessionTransferError {
    match status {
        reqwest::StatusCode::UNAUTHORIZED => SessionTransferError::Unauthorized,
        reqwest::StatusCode::FORBIDDEN => {
            SessionTransferError::Forbidden("Session export access denied".into())
        }
        reqwest::StatusCode::NOT_FOUND => match message {
            Some("Workspace not found") => SessionTransferError::WorkspaceUnavailable,
            Some("Session not found") => SessionTransferError::SessionUnavailable,
            _ => SessionTransferError::Unavailable,
        },
        reqwest::StatusCode::METHOD_NOT_ALLOWED | reqwest::StatusCode::NOT_IMPLEMENTED => {
            SessionTransferError::Unavailable
        }
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => SessionTransferError::TooLarge,
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
            SessionTransferError::InvalidRequest("Invalid session export request".into())
        }
        s if s.is_server_error() => {
            SessionTransferError::TemporaryUnavailable("Session export unavailable".into())
        }
        other => SessionTransferError::Transport(format!("HTTP {}", other.as_u16())),
    }
}

fn map_body_error(err: crate::history::Error) -> SessionTransferError {
    if err.is::<OversizedResponse>() {
        SessionTransferError::TooLarge
    } else if err.is::<reqwest::Error>() {
        SessionTransferError::Transport("Session export stream interrupted".into())
    } else {
        SessionTransferError::UnexpectedResponse
    }
}

pub(crate) fn validate_export_bytes(bytes: &[u8], expected_session_id: &str) -> Result<()> {
    if bytes.len() > MAX_SESSION_EXPORT_BYTES {
        return Err(SessionTransferError::TooLarge.into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SessionTransferError::UnexpectedResponse)?;
    let trimmed = text.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return Err(SessionTransferError::UnexpectedResponse.into());
    }
    let parsed: ExportTransferCheck<'_> =
        serde_json::from_str(trimmed).map_err(|_| SessionTransferError::UnexpectedResponse)?;
    if parsed.data.is_some()
        || parsed.info.id != expected_session_id
        || !parsed.messages.get().trim_start().starts_with('[')
    {
        return Err(SessionTransferError::UnexpectedResponse.into());
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "session_transfer_tests.rs"]
mod tests;
