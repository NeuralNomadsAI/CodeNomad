//! Read-only saved ("allow always") permission rules client (`GET /api/workspaces/{id}/permission/saved`).
use std::fmt;

use serde_json::Value;

use super::CONTROL_READ_BUDGET;
use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    history::{Result, valid_id},
};

pub const MAX_SAVED_PERMISSIONS_ITEMS: usize = 2_000;
const MAX_SAVED_PERMISSIONS_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIRECTORY_CHARS: usize = 4_096;
const MAX_ID_CHARS: usize = 256;
const MAX_ACTION_CHARS: usize = 512;
const MAX_RESOURCE_CHARS: usize = 4_096;
const MAX_SAFE_INTEGER_MS: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPermission {
    pub id: String,
    pub action: String,
    pub resource: String,
    pub created_ms: u64,
    pub updated_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPermissions {
    pub project_id: String,
    pub items: Vec<SavedPermission>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedPermissionsError {
    /// Missing route (non-workspace 404), 405, or 501 (capability absent on server or daemon).
    Unavailable,
    /// Authentication required or invalidated (401).
    Unauthorized,
    /// Workspace missing or closed (404 "Workspace not found").
    WorkspaceUnavailable,
    /// Scope refusal (403 — foreign directory, project override, or disallowed shared global scope).
    Forbidden(String),
    /// Complete response exceeded server or client byte/item ceiling; never partial.
    TooLarge,
    /// Invalid request arguments or server rejected query (400 / 422).
    InvalidRequest(String),
    /// Temporary upstream or server unavailability (500 / 502 / 503 / 504).
    TemporaryUnavailable(String),
    /// Malformed, incomplete, or inconsistent response payload.
    UnexpectedResponse,
    /// Network or transport failure.
    Transport(String),
}

impl fmt::Display for SavedPermissionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("saved_permissions_unavailable"),
            Self::Unauthorized => f.write_str("saved_permissions_unauthorized"),
            Self::WorkspaceUnavailable => f.write_str("saved_permissions_workspace_unavailable"),
            Self::Forbidden(msg) => write!(f, "saved_permissions_forbidden: {msg}"),
            Self::TooLarge => f.write_str("saved_permissions_too_large"),
            Self::InvalidRequest(msg) => write!(f, "saved_permissions_invalid_request: {msg}"),
            Self::TemporaryUnavailable(msg) => {
                write!(f, "saved_permissions_temporary_unavailable: {msg}")
            }
            Self::UnexpectedResponse => f.write_str("saved_permissions_unexpected_response"),
            Self::Transport(msg) => write!(f, "saved_permissions_transport: {msg}"),
        }
    }
}

impl std::error::Error for SavedPermissionsError {}

impl Backend {
    /// Reads the workspace's saved ("allow always") permission rules without requiring a session.
    ///
    /// `directory == None` resolves the workspace root; `Some(dir)` resolves that owned Location
    /// and never falls back to the root on refusal.
    pub async fn saved_permissions(&self, directory: Option<&str>) -> Result<SavedPermissions> {
        if !valid_id(&self.workspace) {
            return Err(
                SavedPermissionsError::InvalidRequest("invalid workspace id".into()).into(),
            );
        }
        if let Some(dir) = directory
            && (!crate::absolute_server_path(dir)
                || dir.contains('\0')
                || dir.chars().count() > MAX_DIRECTORY_CHARS)
        {
            return Err(SavedPermissionsError::InvalidRequest(
                "invalid saved permissions directory".into(),
            )
            .into());
        }
        let mut request = self
            .client
            .get(format!(
                "{}api/workspaces/{}/permission/saved",
                self.base, self.workspace
            ))
            .timeout(CONTROL_READ_BUDGET);
        if let Some(dir) = directory {
            request = request.query(&[("directory", dir)]);
        }
        let response = request
            .send()
            .await
            .map_err(|err| SavedPermissionsError::Transport(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status();
            let message = read_error_message(response).await;
            return Err(classify_status(status, message.as_deref()).into());
        }
        let body = read_json_limited(response, MAX_SAVED_PERMISSIONS_RESPONSE_BYTES)
            .await
            .map_err(map_body_error)?;
        decode_saved_permissions(&body)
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

pub(crate) fn classify_status(
    status: reqwest::StatusCode,
    message: Option<&str>,
) -> SavedPermissionsError {
    let text = |fallback: &str| message.unwrap_or(fallback).to_owned();
    match status {
        reqwest::StatusCode::UNAUTHORIZED => SavedPermissionsError::Unauthorized,
        reqwest::StatusCode::FORBIDDEN => {
            SavedPermissionsError::Forbidden(text("Saved permissions access denied"))
        }
        reqwest::StatusCode::NOT_FOUND => match message {
            Some("Workspace not found") => SavedPermissionsError::WorkspaceUnavailable,
            _ => SavedPermissionsError::Unavailable,
        },
        reqwest::StatusCode::METHOD_NOT_ALLOWED | reqwest::StatusCode::NOT_IMPLEMENTED => {
            SavedPermissionsError::Unavailable
        }
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => SavedPermissionsError::TooLarge,
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
            SavedPermissionsError::InvalidRequest(text("Invalid saved permissions request"))
        }
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
        | reqwest::StatusCode::BAD_GATEWAY
        | reqwest::StatusCode::SERVICE_UNAVAILABLE
        | reqwest::StatusCode::GATEWAY_TIMEOUT => {
            SavedPermissionsError::TemporaryUnavailable(text("Saved permissions unavailable"))
        }
        other => SavedPermissionsError::Transport(format!("HTTP {}", other.as_u16())),
    }
}

fn map_body_error(err: crate::history::Error) -> SavedPermissionsError {
    if err.is::<OversizedResponse>() {
        SavedPermissionsError::TooLarge
    } else if err.is::<reqwest::Error>() {
        SavedPermissionsError::Transport(err.to_string())
    } else {
        SavedPermissionsError::UnexpectedResponse
    }
}

fn non_empty_text(value: Option<&Value>, max_chars: usize, reject_control: bool) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    if text.is_empty() || text.contains('\0') || text.chars().count() > max_chars {
        return None;
    }
    if reject_control && text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_owned())
}

fn parse_epoch_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f >= 0.0 && f <= MAX_SAFE_INTEGER_MS && f.fract() == 0.0 {
        return Some(f as u64);
    }
    None
}

pub(crate) fn decode_saved_permissions(data: &Value) -> Result<SavedPermissions> {
    let Some(obj) = data.as_object() else {
        return Err(SavedPermissionsError::UnexpectedResponse.into());
    };
    let Some(project_id) =
        non_empty_text(obj.get("projectId"), MAX_ID_CHARS, true).filter(|id| !id.trim().is_empty())
    else {
        return Err(SavedPermissionsError::UnexpectedResponse.into());
    };
    let Some(rows) = obj.get("items").and_then(Value::as_array) else {
        return Err(SavedPermissionsError::UnexpectedResponse.into());
    };
    if rows.len() > MAX_SAVED_PERMISSIONS_ITEMS {
        return Err(SavedPermissionsError::TooLarge.into());
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(row_obj) = row.as_object() else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        if let Some(row_project) = row_obj
            .get("projectId")
            .or_else(|| row_obj.get("projectID"))
            && row_project.as_str() != Some(project_id.as_str())
        {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        }
        let Some(id) = non_empty_text(row_obj.get("id"), MAX_ID_CHARS, true) else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        let Some(action) = non_empty_text(row_obj.get("action"), MAX_ACTION_CHARS, true) else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        let Some(resource) = non_empty_text(row_obj.get("resource"), MAX_RESOURCE_CHARS, false)
        else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        let Some(created_ms) = parse_epoch_ms(row_obj.get("createdMs")) else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        let Some(updated_ms) = parse_epoch_ms(row_obj.get("updatedMs")) else {
            return Err(SavedPermissionsError::UnexpectedResponse.into());
        };
        items.push(SavedPermission {
            id,
            action,
            resource,
            created_ms,
            updated_ms,
        });
    }
    Ok(SavedPermissions { project_id, items })
}
