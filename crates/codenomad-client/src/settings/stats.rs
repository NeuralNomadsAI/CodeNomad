use std::{fmt, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    history::{Result, valid_id},
};

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "stats_tests.rs"]
mod tests;

pub const PERIODS: [u32; 4] = [7, 30, 90, 365];
pub const DAY: u64 = 86_400_000;
pub const MAX_SPAN_DAYS: u64 = 366;
pub const MAX_EPOCH_MS: u64 = 8_640_000_000_000_000;
pub const MAX_TEXT_CHARS: usize = 256;
pub const MAX_LIVE_MODELS: usize = 2_000;
pub const MAX_LIVE_TOOLS: usize = 2_000;
/// A 366-day `[from, to)` window starting late in the day and crossing DST can touch 368 local dates.
pub const MAX_LIVE_ACTIVITY_DAYS: usize = 368;
pub const MAX_STATS_BYTES: usize = 8 * 1024 * 1024;
const STATS_HEADROOM_BYTES: usize = 4096;
const READ_TIMEOUT: Duration = Duration::from_secs(180);

pub fn utc_stamp(millis: u64) -> Option<String> {
    let stamp =
        time::OffsetDateTime::from_unix_timestamp(i64::try_from(millis / 1000).ok()?).ok()?;
    Some(format!("{} {}", stamp.date(), stamp.time()))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatsScope {
    #[default]
    Service,
    Project,
}

impl StatsScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Project => "project",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolMode {
    #[default]
    None,
    Summary,
    Detail,
}

impl ToolMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Summary => "summary",
            Self::Detail => "detail",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatsQuery {
    pub from: u64,
    pub to: u64,
    pub scope: StatsScope,
    pub tools: ToolMode,
}

impl StatsQuery {
    pub fn validate(&self) -> std::result::Result<(), StatsError> {
        if self.to > MAX_EPOCH_MS {
            return Err(StatsError::InvalidRequest(
                "Invalid statistics range".into(),
            ));
        }
        let Some(span) = self.to.checked_sub(self.from) else {
            return Err(StatsError::InvalidRequest(
                "Invalid statistics range".into(),
            ));
        };
        if span == 0 || span > MAX_SPAN_DAYS * DAY {
            return Err(StatsError::InvalidRequest(
                "Invalid statistics range".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatsError {
    /// Invalid workspace ID, timezone, or range (e.g. `to <= from` or span `> 366` days).
    InvalidRequest(String),
    /// Authentication required or invalidated (`401`).
    Unauthorized,
    /// Workspace root resolved to shared `"global"` scope; never falls back to service stats.
    GlobalScopeNotAllowed,
    /// Scope or workspace connection refused (`403`).
    Forbidden(String),
    /// Workspace missing or closed (`404`).
    WorkspaceUnavailable,
    /// Stats endpoint unsupported by this server or OpenCode runtime (`501`).
    Unavailable,
    /// Aggregate payload, model count, or tool count exceeded the shared ceiling; never truncated.
    TooLarge,
    /// Temporary upstream or server unavailability (`503`, `429`, other `5xx`).
    TemporaryUnavailable,
    /// Malformed JSON, mismatched scope/range/tools, or invalid project identity (`502` or client check).
    UnexpectedResponse,
    /// Network or transport failure.
    Transport(String),
}

impl fmt::Display for StatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(msg) => write!(f, "stats_invalid_request: {msg}"),
            Self::Unauthorized => f.write_str("stats_unauthorized"),
            Self::GlobalScopeNotAllowed => f.write_str("stats_global_scope_not_allowed"),
            Self::Forbidden(msg) => write!(f, "stats_forbidden: {msg}"),
            Self::WorkspaceUnavailable => f.write_str("stats_workspace_unavailable"),
            Self::Unavailable => f.write_str("stats_unavailable"),
            Self::TooLarge => f.write_str("stats_too_large"),
            Self::TemporaryUnavailable => f.write_str("stats_temporary_unavailable"),
            Self::UnexpectedResponse => f.write_str("stats_unexpected_response"),
            Self::Transport(msg) => write!(f, "stats_transport: {msg}"),
        }
    }
}

impl std::error::Error for StatsError {}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Proof {
    pub owner: Option<String>,
    pub identity: Option<String>,
    pub connection: Option<String>,
}

impl Proof {
    fn live(&self) -> bool {
        self.owner.as_ref().is_some_and(|value| !value.is_empty())
            && self
                .connection
                .as_ref()
                .is_some_and(|value| !value.is_empty())
    }

    pub fn different_owner(&self, next: &Self) -> bool {
        let differs = |a: &Option<String>, b: &Option<String>| {
            a.as_ref().zip(b.as_ref()).is_some_and(|(a, b)| a != b)
        };
        differs(&self.owner, &next.owner) || differs(&self.identity, &next.identity)
    }

    pub fn conflicts(&self, next: &Self) -> bool {
        self.different_owner(next)
            || self.identity.is_none()
                && self
                    .connection
                    .as_ref()
                    .zip(next.connection.as_ref())
                    .is_some_and(|(a, b)| a != b)
    }

    pub fn adopt_identity(&mut self, source: &Self) {
        if self.identity.is_none()
            && self.owner.is_some()
            && self.owner == source.owner
            && self.connection.is_some()
            && self.connection == source.connection
        {
            self.identity.clone_from(&source.identity);
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Cached {
    pub days: u32,
    #[serde(flatten)]
    pub proof: Proof,
    pub snapshot: Option<Snapshot>,
}

#[derive(Debug, Deserialize)]
pub struct Snapshot {
    pub scope: StatsScope,
    #[serde(rename = "projectId", default)]
    pub project_id: Option<String>,
    #[serde(flatten)]
    pub proof: Proof,
    pub stats: Stats,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub range: Range,
    pub sessions: u64,
    pub subagents: u64,
    pub prompts: u64,
    pub steps: u64,
    pub tokens: Tokens,
    pub cost: f64,
    #[serde(default)]
    pub tools: Option<Tools>,
    pub active_days: u64,
    pub streak: u64,
    pub models: Vec<Model>,
    pub activity: Vec<Day>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct ToolTotals {
    pub calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub unfinished: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ToolUsage {
    pub name: String,
    pub calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub unfinished: u64,
    #[serde(rename = "durationP50", default)]
    pub duration_p50_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum Tools {
    None,
    Summary {
        totals: ToolTotals,
    },
    Detail {
        totals: ToolTotals,
        usage: Vec<ToolUsage>,
    },
}

impl Tools {
    pub fn mode(&self) -> ToolMode {
        match self {
            Self::None => ToolMode::None,
            Self::Summary { .. } => ToolMode::Summary,
            Self::Detail { .. } => ToolMode::Detail,
        }
    }

    pub fn totals(&self) -> Option<ToolTotals> {
        match self {
            Self::None => None,
            Self::Summary { totals } | Self::Detail { totals, .. } => Some(*totals),
        }
    }

    pub fn usage(&self) -> Option<&[ToolUsage]> {
        match self {
            Self::Detail { usage, .. } => Some(usage.as_slice()),
            Self::None | Self::Summary { .. } => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Range {
    pub from: u64,
    pub to: u64,
}

#[derive(Debug, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache: CacheTokens,
}

#[derive(Debug, Deserialize)]
pub struct CacheTokens {
    pub read: u64,
    pub write: u64,
}

#[derive(Debug, Deserialize)]
pub struct Model {
    pub model: ModelId,
    pub steps: u64,
    pub tokens: Tokens,
    pub cost: f64,
}

#[derive(Debug, Deserialize)]
pub struct ModelId {
    #[serde(rename = "providerID")]
    pub provider: String,
    pub id: String,
    pub variant: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Day {
    pub date: String,
    pub steps: u64,
}

fn valid_bounded_text(s: &str, allow_empty: bool) -> bool {
    (allow_empty || !s.is_empty())
        && s.chars().count() <= MAX_TEXT_CHARS
        && !s.chars().any(char::is_control)
}

fn valid_date(date: &str) -> bool {
    date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 4 | 7) {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn valid_project_id(pid: &str) -> bool {
    !pid.is_empty()
        && pid == pid.trim()
        && pid != "global"
        && pid.chars().count() <= MAX_TEXT_CHARS
        && !pid.chars().any(char::is_control)
}

fn valid_zone(zone: &str) -> bool {
    !zone.is_empty() && zone.chars().count() <= 128 && !zone.chars().any(char::is_control)
}

fn validate_common_stats(
    stats: &Stats,
    max_activity_days: usize,
) -> std::result::Result<(), StatsError> {
    let Some(span) = stats.range.to.checked_sub(stats.range.from) else {
        return Err(StatsError::UnexpectedResponse);
    };
    if span == 0
        || span > MAX_SPAN_DAYS * DAY
        || stats.range.to > MAX_EPOCH_MS
        || stats.activity.len() > max_activity_days
        || !stats.cost.is_finite()
        || stats.cost < 0.0
    {
        return Err(StatsError::UnexpectedResponse);
    }
    if stats.models.len() > MAX_LIVE_MODELS {
        return Err(StatsError::TooLarge);
    }
    if stats.models.iter().any(|row| {
        !row.cost.is_finite()
            || row.cost < 0.0
            || !valid_bounded_text(&row.model.provider, true)
            || !valid_bounded_text(&row.model.id, true)
            || row
                .model
                .variant
                .as_deref()
                .is_some_and(|v| !valid_bounded_text(v, true))
    }) {
        return Err(StatsError::UnexpectedResponse);
    }
    if stats.activity.iter().any(|row| !valid_date(&row.date)) {
        return Err(StatsError::UnexpectedResponse);
    }
    Ok(())
}

impl Snapshot {
    pub fn days(&self) -> u32 {
        ((self.stats.range.to - self.stats.range.from) / DAY) as u32
    }

    fn validate_default(self, max_activity_days: usize) -> std::result::Result<Self, StatsError> {
        let period = self.stats.range.to.checked_sub(self.stats.range.from);
        if self.scope != StatsScope::Service
            || self.project_id.is_some()
            || !self.proof.live()
            || !PERIODS
                .iter()
                .any(|&days| period == Some(u64::from(days) * DAY))
            || !matches!(self.stats.tools, None | Some(Tools::None))
        {
            return Err(StatsError::UnexpectedResponse);
        }
        validate_common_stats(&self.stats, max_activity_days)?;
        Ok(self)
    }

    fn validate_filtered(self, query: StatsQuery) -> std::result::Result<Self, StatsError> {
        if self.scope != query.scope || !self.proof.live() {
            return Err(StatsError::UnexpectedResponse);
        }
        match query.scope {
            StatsScope::Service => {
                if self.project_id.is_some() {
                    return Err(StatsError::UnexpectedResponse);
                }
            }
            StatsScope::Project => {
                if !self.project_id.as_deref().is_some_and(valid_project_id) {
                    return Err(StatsError::UnexpectedResponse);
                }
            }
        }
        validate_common_stats(&self.stats, MAX_LIVE_ACTIVITY_DAYS)?;
        if self.stats.range.from != query.from || self.stats.range.to != query.to {
            return Err(StatsError::UnexpectedResponse);
        }
        let Some(tools) = &self.stats.tools else {
            return Err(StatsError::UnexpectedResponse);
        };
        if tools.mode() != query.tools {
            return Err(StatsError::UnexpectedResponse);
        }
        if let Tools::Detail { usage, .. } = tools {
            if usage.len() > MAX_LIVE_TOOLS {
                return Err(StatsError::TooLarge);
            }
            if usage.iter().any(|row| {
                !valid_bounded_text(&row.name, false)
                    || row.duration_p50_ms.is_some_and(|d| !d.is_finite())
            }) {
                return Err(StatsError::UnexpectedResponse);
            }
        }
        Ok(self)
    }
}

pub async fn owner(backend: &Backend, workspace: &str) -> Result<Proof> {
    get(backend, workspace, "/owner", &[], Duration::from_secs(15)).await
}

pub async fn cached(
    backend: &Backend,
    workspace: &str,
    zone: &str,
    days: Option<u32>,
) -> Result<Cached> {
    let mut query = vec![("timezone", zone.to_owned())];
    if let Some(days) = days {
        query.push(("days", days.to_string()));
    }
    let mut response: Cached = get(
        backend,
        workspace,
        "/cache",
        &query,
        Duration::from_secs(15),
    )
    .await?;
    if !PERIODS.contains(&response.days) || days.is_some_and(|days| days != response.days) {
        return Err("Invalid cached statistics period".into());
    }
    response.snapshot = response
        .snapshot
        .take()
        .map(|snap| snap.validate_default(366))
        .transpose()?;
    if response.snapshot.as_ref().is_some_and(|value| {
        response.days != value.days()
            || value.stats.models.len() > 256
            || !response.proof.live()
            || response.proof.identity.is_none()
            || response.proof.owner != value.proof.owner
            || response.proof.identity != value.proof.identity
            || response.proof.connection != value.proof.connection
    }) {
        return Err("Invalid cached statistics identity".into());
    }
    Ok(response)
}

pub async fn fresh(
    backend: &Backend,
    workspace: &str,
    zone: &str,
    days: u32,
    to: u64,
    restore: bool,
) -> Result<Snapshot> {
    if !valid_id(workspace) {
        return Err(StatsError::InvalidRequest("Invalid statistics workspace".into()).into());
    }
    if !valid_zone(zone) {
        return Err(StatsError::InvalidRequest("Invalid statistics timezone".into()).into());
    }
    let from = to
        .checked_sub(u64::from(days) * DAY)
        .ok_or_else(|| StatsError::InvalidRequest("Invalid statistics range".into()))?;
    let mut query = vec![
        ("timezone", zone.to_owned()),
        ("from", from.to_string()),
        ("to", to.to_string()),
    ];
    if restore {
        query.push(("restorePeriod", "true".into()));
    }
    let result = fetch_snapshot(backend, workspace, &query)
        .await?
        .validate_default(MAX_LIVE_ACTIVITY_DAYS)?;
    if result.stats.range.to != to || !restore && result.stats.range.from != from {
        return Err(StatsError::UnexpectedResponse.into());
    }
    Ok(result)
}

/// Reads bounded Stats for an explicit `[from, to)` window, scope (`service` or server-resolved
/// `project`), and tool detail mode (`none`, `summary`, or `detail`), bypassing the global display
/// cache and saved default period selection.
pub async fn fresh_filtered(
    backend: &Backend,
    workspace: &str,
    zone: &str,
    query: StatsQuery,
) -> Result<Snapshot> {
    if !valid_id(workspace) {
        return Err(StatsError::InvalidRequest("Invalid statistics workspace".into()).into());
    }
    if !valid_zone(zone) {
        return Err(StatsError::InvalidRequest("Invalid statistics timezone".into()).into());
    }
    query.validate()?;
    let params = [
        ("timezone", zone.to_owned()),
        ("from", query.from.to_string()),
        ("to", query.to.to_string()),
        ("scope", query.scope.as_str().to_owned()),
        ("tools", query.tools.as_str().to_owned()),
    ];
    let snapshot = fetch_snapshot(backend, workspace, &params).await?;
    Ok(snapshot.validate_filtered(query)?)
}

async fn fetch_snapshot(
    backend: &Backend,
    workspace: &str,
    params: &[(&str, String)],
) -> std::result::Result<Snapshot, StatsError> {
    let request = backend
        .client
        .get(format!(
            "{}api/workspaces/{workspace}/service-usage",
            backend.base
        ))
        .query(params)
        .timeout(READ_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request
        .send()
        .await
        .map_err(|_| StatsError::Transport("Statistics request failed".into()))?;
    if !response.status().is_success() {
        let status = response.status();
        let code = if status == reqwest::StatusCode::FORBIDDEN {
            read_error_code(response).await
        } else {
            None
        };
        return Err(classify_status(status, code.as_deref()));
    }
    let value = read_json_limited(response, MAX_STATS_BYTES + STATS_HEADROOM_BYTES)
        .await
        .map_err(|err| {
            if err.is::<OversizedResponse>() {
                StatsError::TooLarge
            } else if err.is::<reqwest::Error>() {
                StatsError::Transport("Statistics response stream failed".into())
            } else {
                StatsError::UnexpectedResponse
            }
        })?;
    serde_json::from_value(value).map_err(|_| StatsError::UnexpectedResponse)
}

async fn read_error_code(response: reqwest::Response) -> Option<String> {
    let body = read_json_limited(response, 16 * 1024).await.ok()?;
    body.get("code")?.as_str().map(str::to_owned)
}

fn classify_status(status: reqwest::StatusCode, code: Option<&str>) -> StatsError {
    match status {
        reqwest::StatusCode::UNAUTHORIZED => StatsError::Unauthorized,
        reqwest::StatusCode::FORBIDDEN if code == Some("global_scope_not_allowed") => {
            StatsError::GlobalScopeNotAllowed
        }
        reqwest::StatusCode::FORBIDDEN => {
            StatsError::Forbidden("Project statistics unavailable".into())
        }
        reqwest::StatusCode::NOT_FOUND => StatsError::WorkspaceUnavailable,
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => StatsError::TooLarge,
        reqwest::StatusCode::NOT_IMPLEMENTED | reqwest::StatusCode::METHOD_NOT_ALLOWED => {
            StatsError::Unavailable
        }
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
            StatsError::InvalidRequest("Invalid statistics query".into())
        }
        reqwest::StatusCode::BAD_GATEWAY => StatsError::UnexpectedResponse,
        _ => StatsError::TemporaryUnavailable,
    }
}

async fn get<T: DeserializeOwned>(
    backend: &Backend,
    workspace: &str,
    suffix: &str,
    query: &[(&str, String)],
    timeout: Duration,
) -> Result<T> {
    if !valid_id(workspace) {
        return Err("Invalid statistics workspace".into());
    }
    let request = backend
        .client
        .get(format!(
            "{}api/workspaces/{workspace}/service-usage{suffix}",
            backend.base
        ))
        .query(query)
        .timeout(timeout);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await?.error_for_status()?;
    // The native broker admits 8 MiB of aggregates before adding the owner envelope.
    let limit = if suffix.is_empty() {
        MAX_STATS_BYTES
    } else {
        1024 * 1024
    };
    Ok(serde_json::from_value(
        read_json_limited(response, limit + STATS_HEADROOM_BYTES).await?,
    )?)
}

pub fn event(kind: &str) -> Option<bool> {
    match kind {
        "session.execution.succeeded"
        | "session.execution.failed"
        | "session.execution.interrupted" => Some(false),
        "session.deleted" | "rpc.codenomad.session-pruning.pruned" | "server.connected" => {
            Some(true)
        }
        _ => None,
    }
}
