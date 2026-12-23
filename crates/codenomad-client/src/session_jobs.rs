//! On-demand non-shell session background jobs client
//! (`GET /api/workspaces/{id}/sessions/{session}/jobs`, `POST .../jobs/cancel`) and
//! lightweight per-session invalidation helper for native `experimental.job.updated` events.
use std::{fmt, time::Duration};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    history::{Result, valid_id},
};

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "session_jobs_tests.rs"]
mod tests;

pub const UPDATED_EVENT: &str = "experimental.job.updated";
pub const MAX_SESSION_JOBS: usize = 256;
pub const MAX_SESSION_JOBS_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ID_CHARS: usize = 256;
pub const MAX_TITLE_CHARS: usize = 256;
pub const MAX_PHASE_CHARS: usize = 64;
pub const MAX_MESSAGE_CHARS: usize = 256;
pub const MAX_EPOCH_MS: u64 = 8_640_000_000_000_000;
const READ_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionJobKind {
    Subagent,
    Image,
    Video,
    CodeMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionJobStatus {
    Running,
    Completed,
    Error,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionJobProgress {
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub total: Option<f64>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub eta_seconds: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionJob {
    pub id: String,
    pub session_id: String,
    pub kind: SessionJobKind,
    pub status: SessionJobStatus,
    #[serde(default)]
    pub title: Option<String>,
    pub started_ms: u64,
    #[serde(default)]
    pub completed_ms: Option<u64>,
    #[serde(default)]
    pub progress: Option<SessionJobProgress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionJobsError {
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
    /// Response exceeded the 2 MiB or 256-job ceiling; never truncated.
    TooLarge,
    /// Invalid workspace/session ID or rejected request (400 / 422).
    InvalidRequest(String),
    /// Temporary upstream or server unavailability (non-501 5xx / 429).
    TemporaryUnavailable(String),
    /// Malformed JSON, non-finite numbers, invalid fields, or mismatched `sessionId`.
    UnexpectedResponse,
    /// Network or transport failure.
    Transport(String),
}

impl fmt::Display for SessionJobsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("session_jobs_unavailable"),
            Self::Unauthorized => f.write_str("session_jobs_unauthorized"),
            Self::WorkspaceUnavailable => f.write_str("session_jobs_workspace_unavailable"),
            Self::SessionUnavailable => f.write_str("session_jobs_session_unavailable"),
            Self::Forbidden(msg) => write!(f, "session_jobs_forbidden: {msg}"),
            Self::TooLarge => f.write_str("session_jobs_too_large"),
            Self::InvalidRequest(msg) => write!(f, "session_jobs_invalid_request: {msg}"),
            Self::TemporaryUnavailable(msg) => {
                write!(f, "session_jobs_temporary_unavailable: {msg}")
            }
            Self::UnexpectedResponse => f.write_str("session_jobs_unexpected_response"),
            Self::Transport(msg) => write!(f, "session_jobs_transport: {msg}"),
        }
    }
}

impl std::error::Error for SessionJobsError {}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionJobs {
    pub jobs: Vec<SessionJob>,
    /// The server and OpenCode offer `Backend::cancel_session_job`.
    #[serde(default)]
    pub can_cancel: bool,
}

/// Extracts the owning session ID from a native `experimental.job.updated` event for
/// non-shell jobs (`subagent`, `image`, `video`, `codemode`) so UI consumers can refresh
/// `Backend::session_jobs()` on demand without permanent polling.
pub(crate) fn invalidated_session_id(native: &Value) -> Option<&str> {
    if native["type"].as_str() != Some(UPDATED_EVENT) {
        return None;
    }
    let info = native["data"].get("info")?;
    let kind = info.get("kind").and_then(Value::as_str)?;
    if !matches!(kind, "subagent" | "image" | "video" | "codemode") {
        return None;
    }
    info.get("sessionID")
        .and_then(Value::as_str)
        .filter(|sid| valid_id(sid) && !sid.starts_with("ses_cn_schedule_"))
}

fn valid_id_field(text: &str) -> bool {
    !text.is_empty()
        && text == text.trim()
        && text.chars().count() <= MAX_ID_CHARS
        && !text.chars().any(char::is_control)
}

fn valid_optional_text(text: Option<&str>, max_chars: usize) -> bool {
    text.is_none_or(|s| {
        !s.is_empty() && s.chars().count() <= max_chars && !s.chars().any(char::is_control)
    })
}

fn validate_jobs(
    jobs: Vec<SessionJob>,
    expected_session: &str,
) -> std::result::Result<Vec<SessionJob>, SessionJobsError> {
    if jobs.len() > MAX_SESSION_JOBS {
        return Err(SessionJobsError::TooLarge);
    }
    for job in &jobs {
        if !valid_id_field(&job.id)
            || job.session_id != expected_session
            || !valid_optional_text(job.title.as_deref(), MAX_TITLE_CHARS)
            || job.started_ms > MAX_EPOCH_MS
            || job.completed_ms.is_some_and(|ms| ms > MAX_EPOCH_MS)
        {
            return Err(SessionJobsError::UnexpectedResponse);
        }
        if let Some(p) = &job.progress {
            if p.progress.is_some_and(|v| !v.is_finite())
                || p.total.is_some_and(|v| !v.is_finite())
                || p.eta_seconds.is_some_and(|v| !v.is_finite() || v < 0.0)
                || !valid_optional_text(p.phase.as_deref(), MAX_PHASE_CHARS)
                || !valid_optional_text(p.message.as_deref(), MAX_MESSAGE_CHARS)
            {
                return Err(SessionJobsError::UnexpectedResponse);
            }
        }
    }
    Ok(jobs)
}

impl Backend {
    /// Reads bounded non-shell background jobs for the active session
    /// (`GET /api/workspaces/{id}/sessions/{session}/jobs`).
    pub async fn session_jobs(&self) -> Result<SessionJobs> {
        let request = self
            .client
            .get(self.session_jobs_url("")?)
            .timeout(READ_TIMEOUT);
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request
            .send()
            .await
            .map_err(|_| SessionJobsError::Transport("Session jobs request failed".into()))?;
        if !response.status().is_success() {
            return Err(refusal(response).await.into());
        }
        let value = read_json_limited(response, MAX_SESSION_JOBS_BYTES + 4096)
            .await
            .map_err(|err| {
                if err.is::<OversizedResponse>() {
                    SessionJobsError::TooLarge
                } else if err.is::<reqwest::Error>() {
                    SessionJobsError::Transport("Session jobs response stream failed".into())
                } else {
                    SessionJobsError::UnexpectedResponse
                }
            })?;
        let mut listed: SessionJobs =
            serde_json::from_value(value).map_err(|_| SessionJobsError::UnexpectedResponse)?;
        listed.jobs = validate_jobs(listed.jobs, &self.session)?;
        Ok(listed)
    }

    /// Stops a running job of the active session. One that ended meanwhile succeeds too:
    /// read the jobs again for its state.
    pub async fn cancel_session_job(&self, job: &str) -> Result<()> {
        if !valid_id_field(job) {
            return Err(SessionJobsError::InvalidRequest("invalid job id".into()).into());
        }
        let response = self
            .client
            .post(self.session_jobs_url("/cancel")?)
            .timeout(READ_TIMEOUT)
            .json(&serde_json::json!({ "id": job }))
            .send()
            .await
            .map_err(|_| SessionJobsError::Transport("Session jobs request failed".into()))?;
        if !response.status().is_success() {
            return Err(refusal(response).await.into());
        }
        Ok(())
    }

    fn session_jobs_url(&self, action: &str) -> std::result::Result<String, SessionJobsError> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err(SessionJobsError::InvalidRequest(
                "invalid workspace or session id".into(),
            ));
        }
        if self.session.starts_with("ses_cn_schedule_") {
            return Err(SessionJobsError::Forbidden(
                "Session does not belong to workspace".into(),
            ));
        }
        Ok(format!(
            "{}api/workspaces/{}/sessions/{}/jobs{action}",
            self.base, self.workspace, self.session
        ))
    }
}

async fn refusal(response: reqwest::Response) -> SessionJobsError {
    let status = response.status();
    let message = if status == reqwest::StatusCode::NOT_FOUND {
        read_error_message(response).await
    } else {
        None
    };
    classify_status(status, message.as_deref())
}

async fn read_error_message(response: reqwest::Response) -> Option<String> {
    let body = read_json_limited(response, 16 * 1024).await.ok()?;
    body.get("error")?.as_str().map(str::to_owned)
}

fn classify_status(status: reqwest::StatusCode, message: Option<&str>) -> SessionJobsError {
    match status {
        reqwest::StatusCode::UNAUTHORIZED => SessionJobsError::Unauthorized,
        reqwest::StatusCode::FORBIDDEN => {
            SessionJobsError::Forbidden("Session does not belong to workspace".into())
        }
        reqwest::StatusCode::NOT_FOUND => match message {
            Some("Workspace not found") => SessionJobsError::WorkspaceUnavailable,
            Some("Session not found") => SessionJobsError::SessionUnavailable,
            _ => SessionJobsError::Unavailable,
        },
        reqwest::StatusCode::METHOD_NOT_ALLOWED | reqwest::StatusCode::NOT_IMPLEMENTED => {
            SessionJobsError::Unavailable
        }
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => SessionJobsError::TooLarge,
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
            SessionJobsError::InvalidRequest("Invalid session jobs request".into())
        }
        reqwest::StatusCode::BAD_GATEWAY => SessionJobsError::UnexpectedResponse,
        _ => SessionJobsError::TemporaryUnavailable("Session jobs unavailable".into()),
    }
}
