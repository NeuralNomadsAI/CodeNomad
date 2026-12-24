//! Minimal OpenCode native HTTP wire contract shared by `worktrees` and `opencode`:
//! daemon endpoint identity, bounded JSON/session-record reads, ID validation, and
//! ordinary-session / schedule-carrier checks.
pub(crate) mod proof_read;

pub(crate) use proof_read::HttpClient;

use std::{sync::Arc, time::Duration};

use axum::{Json, http::StatusCode as Status};
use futures_util::future::BoxFuture;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::{Error, bench, error};
use proof_read::{ProofReadBudget, ReadFailure};

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub url: Url,
    pub password: String,
    pub version: String,
    pub pid: u64,
}

/// Minimal connection handle consumed by `worktrees::inventory` scans so `worktrees`
/// does not depend on the `opencode` proxy/service domain.
pub(crate) trait NativeConnection: Send + Sync {
    fn client(&self) -> &Client;
    fn endpoint(&self) -> Option<Arc<Endpoint>>;
    fn current(&self, endpoint: &Arc<Endpoint>) -> bool;
    fn acquire(&self, deadline: Instant) -> BoxFuture<'_, Result<Arc<Endpoint>, ()>>;
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 514
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[track_caller]
pub fn upstream_error() -> Error {
    error(Status::BAD_GATEWAY, "Workspace instance proxy failed")
}

#[track_caller]
pub fn pre_dispatch_unavailable() -> Error {
    error(Status::BAD_GATEWAY, "opencode_unavailable_before_send")
}

pub(crate) async fn read_bytes(response: reqwest::Response, max: usize) -> Result<Vec<u8>, ()> {
    proof_read::read_bytes(response, max).await.map_err(|_| ())
}

pub async fn read_json(response: reqwest::Response, max: usize) -> Result<Value, ()> {
    proof_read::read_json(response, max).await.map_err(|_| ())
}

pub(crate) fn carrier_denied() -> Error {
    error(Status::FORBIDDEN, "Mission schedule carriers and metadata require owned schedule controls")
}

pub(crate) fn marker(record: &Value) -> bool {
    record["metadata"].get("codenomad.schedule-carrier").is_some()
}

pub(crate) fn is_carrier_session(id: &str, record: &Value) -> bool {
    id.starts_with("ses_cn_schedule_")
        || marker(record)
        || record["model"]["providerID"] == "codenomad-missions-local"
        || record["title"] == "Mission schedule carrier"
}

pub(crate) fn schedule_input(data: &serde_json::Map<String, Value>) -> bool {
    data.get("metadata").and_then(Value::as_object).is_some_and(|metadata| {
        ["schedule", "automation", "codenomad.schedule-carrier"].iter().any(|key| metadata.contains_key(*key))
    })
}

pub(crate) fn check_ordinary_session(
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    fresh: &Value,
) -> Result<(), Error> {
    let fresh_ws_id = fresh["location"].get("workspaceID");
    let ws_id_matches = match workspace_id {
        None => fresh_ws_id.is_none(),
        Some(expected) => fresh_ws_id.and_then(Value::as_str) == Some(expected),
    };
    if fresh["id"] != id
        || fresh["location"]["directory"] != directory
        || !ws_id_matches
        || is_carrier_session(id, fresh)
    {
        return Err(carrier_denied());
    }
    Ok(())
}

pub(crate) enum RecordLookupError {
    BudgetSpent,
    Error(Error),
}

pub(crate) async fn fetch_session_record_raw(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
    max_bytes: usize,
    compact: bool,
) -> Result<(Vec<u8>, Option<tokio::sync::OwnedSemaphorePermit>), RecordLookupError> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut()
        .map_err(|_| RecordLookupError::Error(upstream_error()))?
        .clear()
        .extend(["api", "session", id]);
    static SESSION_PARSE_SLOTS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));
    let (status, raw, parse_permit) = budget
        .get(client, endpoint, url, |response| async move {
            let status = response.status();
            if !status.is_success() {
                bench::route_trace(format_args!("session-record native-status {}", status.as_u16()));
            }
            match status {
                Status::NOT_FOUND => return Ok((status, proof_read::read_bytes(response, 4096).await?, None)),
                Status::BAD_REQUEST => return Ok((status, Vec::new(), None)),
                Status::OK => {}
                _ => return Err(ReadFailure::Invalid),
            }
            if compact {
                let is_json =
                    response.headers().get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(
                        |ct| {
                            let essence = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                            essence == "application/json" || essence.ends_with("+json")
                        },
                    );
                if !is_json {
                    return Err(ReadFailure::Invalid);
                }
            }
            let permit = if max_bytes > 2 * 1024 * 1024 {
                Some(SESSION_PARSE_SLOTS.clone().acquire_owned().await.map_err(|_| ReadFailure::Invalid)?)
            } else {
                None
            };
            Ok((status, proof_read::read_bytes(response, max_bytes).await?, permit))
        })
        .await
        .map_err(|failure| match failure {
            ReadFailure::BudgetSpent => RecordLookupError::BudgetSpent,
            failure => {
                bench::route_trace(format_args!("session-record read failed: {failure:?}"));
                RecordLookupError::Error(upstream_error())
            }
        })?;
    if status == Status::NOT_FOUND {
        let declared = serde_json::from_slice::<Value>(&raw).ok();
        declared
            .filter(|d| d["_tag"] == "SessionNotFoundError" && d["sessionID"] == id)
            .ok_or_else(|| RecordLookupError::Error(upstream_error()))?;
        return Err(RecordLookupError::Error((
            Status::NOT_FOUND,
            Json(json!({"_tag":"SessionNotFoundError","sessionID":id,"message":"Session not found"})),
        )));
    }
    if status == Status::BAD_REQUEST {
        return Err(RecordLookupError::Error(error(Status::BAD_REQUEST, "Invalid session ID")));
    }
    Ok((raw, parse_permit))
}

pub(crate) async fn parse_full_session_record(
    raw: Vec<u8>,
    id: &str,
    strict_id: bool,
    budget: &ProofReadBudget,
    parse_permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Result<Value, RecordLookupError> {
    let parse = |bytes: Vec<u8>, id: &str, strict_id: bool| -> Result<Value, ()> {
        if !crate::shared::json_bounds::json_node_count_within(&bytes, 100_000) {
            return Err(());
        }
        let mut parsed: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
        let data = match parsed.as_object_mut().and_then(|o| o.remove("data")) {
            Some(inner) => inner,
            None => parsed,
        };
        if !data.is_object() || (strict_id && data["id"] != id) { Err(()) } else { Ok(data) }
    };
    if raw.len() > 32 * 1024 {
        let expected = id.to_owned();
        // Move `parse_permit` into `spawn_blocking` so cancelling the request never releases the
        // slot while the worker still holds the raw JSON buffer or parsed tree.
        tokio::time::timeout_at(
            budget.deadline,
            tokio::task::spawn_blocking(move || {
                let _permit = parse_permit;
                parse(raw, &expected, strict_id)
            }),
        )
        .await
        .map_err(|_| RecordLookupError::Error(upstream_error()))?
        .map_err(|_| RecordLookupError::Error(upstream_error()))?
        .map_err(|_| RecordLookupError::Error(upstream_error()))
    } else {
        parse(raw, id, strict_id).map_err(|_| RecordLookupError::Error(upstream_error()))
    }
}

pub(crate) async fn session_record_before(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
) -> Result<Value, Error> {
    if !valid_id(id) {
        return Err(error(Status::BAD_REQUEST, "Invalid session ID"));
    }
    let (raw, parse_permit) = match fetch_session_record_raw(client, endpoint, id, budget, 2 * 1024 * 1024, false).await
    {
        Ok(fetched) => fetched,
        Err(RecordLookupError::BudgetSpent) => return Err(upstream_error()),
        Err(RecordLookupError::Error(err)) => return Err(err),
    };
    match parse_full_session_record(raw, id, true, budget, parse_permit).await {
        Ok(record) => Ok(record),
        Err(RecordLookupError::BudgetSpent) => Err(upstream_error()),
        Err(RecordLookupError::Error(err)) => Err(err),
    }
}

pub(crate) async fn session_record_at(client: &Client, endpoint: &Endpoint, id: &str) -> Result<Value, Error> {
    session_record_before(client, endpoint, id, &ProofReadBudget::new()).await
}

pub(crate) async fn session_record_with_timeout_at(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    timeout: Duration,
) -> Result<Value, Error> {
    session_record_before(client, endpoint, id, &ProofReadBudget::single(timeout)).await
}

pub(crate) async fn session_record(native: &impl NativeConnection, id: &str) -> Result<Value, Error> {
    let endpoint = native.endpoint().ok_or_else(|| upstream_error())?;
    session_record_with_timeout_at(native.client(), &endpoint, id, Duration::from_secs(4)).await
}

pub(crate) enum GlobalConfigError {
    Connection,
    Authentication,
    Response(&'static str),
}

impl GlobalConfigError {
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::Connection => "unreachable",
            Self::Authentication => "refused",
            Self::Response(detail) => detail,
        }
    }
}

/// The first directory in the native configuration catalogue is the daemon's global discovery root.
pub(crate) async fn global_config_directory(client: &Client, endpoint: &Endpoint) -> Result<String, GlobalConfigError> {
    config_entries(client, endpoint)
        .await?
        .iter()
        .find(|entry| entry["type"] == "directory")
        .and_then(|entry| entry["path"].as_str())
        .map(str::to_owned)
        .ok_or(GlobalConfigError::Response("no directory"))
}

/// The configuration OpenCode reads, lowest rank first: its documents and folders.
pub(crate) async fn config_entries(client: &Client, endpoint: &Endpoint) -> Result<Vec<Value>, GlobalConfigError> {
    let url = endpoint.url.join("/api/config").map_err(|_| GlobalConfigError::Connection)?;
    let response = client
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| GlobalConfigError::Connection)?;
    if matches!(response.status(), reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN) {
        return Err(GlobalConfigError::Authentication);
    }
    let response = response.error_for_status().map_err(|_| GlobalConfigError::Response("refused"))?;
    match read_json(response, 2 * 1024 * 1024).await {
        Ok(Value::Array(entries)) => Ok(entries),
        _ => Err(GlobalConfigError::Response("unreadable")),
    }
}

pub(crate) async fn verify_ordinary_session_before(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
    budget: &ProofReadBudget,
) -> Result<(), Error> {
    if is_carrier_session(id, record) {
        return Err(carrier_denied());
    }
    let fresh = session_record_before(client, endpoint, id, budget).await?;
    check_ordinary_session(id, directory, workspace_id, &fresh)
}

pub(crate) async fn verify_ordinary_session_at(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
) -> Result<(), Error> {
    verify_ordinary_session_before(client, endpoint, id, directory, workspace_id, record, &ProofReadBudget::new()).await
}

/// Validates full RFC 8259 JSON syntax on a native `GET /api/session/:id` response and extracts
/// only `id`, `projectID`, `location.{directory,workspaceID}`, and `revert` without allocating a
/// `serde_json::Value` tree over ignored fields.
pub(crate) fn extract_session_record(raw: &[u8], id: &str, strict_id: bool) -> Result<Value, ()> {
    use crate::shared::{
        json_bounds::json_node_count_within,
        json_scan::{for_each_json_object_field, parse_string},
        json_syntax::JsonSyntax,
    };

    let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
    let text = std::str::from_utf8(raw).map_err(|_| ())?;
    let mut syntax = JsonSyntax::new();
    syntax.feed(raw);
    if !syntax.is_valid_eof() {
        return Err(());
    }
    let mut has_data = false;
    let mut data_raw: Option<&str> = None;
    for_each_json_object_field(text, |k, v| {
        if k == "data" {
            has_data = true;
            data_raw = Some(v);
        }
    })
    .ok_or(())?;
    let obj_raw = if has_data { data_raw.ok_or(())?.trim() } else { text.trim() };
    if !obj_raw.starts_with('{') {
        return Err(());
    }
    let (mut id_raw, mut project_raw, mut location_raw, mut revert_raw, mut time_raw) = (None, None, None, None, None);
    for_each_json_object_field(obj_raw, |k, v| match k {
        "id" => id_raw = Some(v),
        "projectID" => project_raw = Some(v),
        "location" => location_raw = Some(v),
        "revert" => revert_raw = Some(v),
        "time" => time_raw = Some(v),
        _ => {}
    })
    .ok_or(())?;
    let mut out = serde_json::Map::new();
    if let Some(v) = id_raw {
        if !json_node_count_within(v.as_bytes(), 16) {
            return Err(());
        }
        let val: Value = serde_json::from_str(v).map_err(|_| ())?;
        if strict_id && val.as_str() != Some(id) {
            return Err(());
        }
        out.insert("id".into(), val);
    } else if strict_id {
        return Err(());
    }
    if let Some(v) = project_raw {
        if !json_node_count_within(v.as_bytes(), 16) {
            return Err(());
        }
        out.insert("projectID".into(), serde_json::from_str(v).map_err(|_| ())?);
    }
    if let Some(loc) = location_raw {
        let loc = loc.trim();
        if loc.starts_with('{') {
            let (mut dir_raw, mut ws_raw) = (None, None);
            for_each_json_object_field(loc, |k, v| match k {
                "directory" => dir_raw = Some(v),
                "workspaceID" => ws_raw = Some(v),
                _ => {}
            })
            .ok_or(())?;
            let mut loc_map = serde_json::Map::new();
            if let Some(v) = dir_raw {
                if !json_node_count_within(v.as_bytes(), 16) {
                    return Err(());
                }
                loc_map.insert("directory".into(), serde_json::from_str(v).map_err(|_| ())?);
            }
            if let Some(v) = ws_raw {
                let kept = if v.len() <= 2048
                    && let Some(s) = parse_string(v)
                    && s.len() <= 514
                {
                    Value::String(s)
                } else {
                    Value::Null
                };
                loc_map.insert("workspaceID".into(), kept);
            }
            out.insert("location".into(), Value::Object(loc_map));
        } else if json_node_count_within(loc.as_bytes(), 16) {
            out.insert("location".into(), serde_json::from_str(loc).map_err(|_| ())?);
        }
    }
    if let Some(rev) = revert_raw {
        if !json_node_count_within(rev.as_bytes(), 65_536) {
            return Err(());
        }
        out.insert("revert".into(), serde_json::from_str(rev).map_err(|_| ())?);
    }
    if let Some(t) = time_raw {
        let t = t.trim();
        if t.starts_with('{') && t.len() <= 2048 {
            let (mut created_raw, mut updated_raw) = (None, None);
            if for_each_json_object_field(t, |k, v| match k {
                "created" => created_raw = Some(v),
                "updated" => updated_raw = Some(v),
                _ => {}
            })
            .is_some()
            {
                let mut time_map = serde_json::Map::new();
                if let Some(v) = created_raw
                    && let Ok(n) = serde_json::from_str::<i64>(v.trim())
                {
                    time_map.insert("created".into(), Value::Number(n.into()));
                }
                if let Some(v) = updated_raw
                    && let Ok(n) = serde_json::from_str::<i64>(v.trim())
                {
                    time_map.insert("updated".into(), Value::Number(n.into()));
                }
                if !time_map.is_empty() {
                    out.insert("time".into(), Value::Object(time_map));
                }
            }
        }
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};

    #[test]
    fn check_ordinary_session_rejects_carriers_and_mismatched_locations() {
        let valid = json!({"id": "ses_1", "location": {"directory": "/repo"}});
        assert!(check_ordinary_session("ses_1", "/repo", None, &valid).is_ok());

        let carrier_meta = json!({
            "id": "ses_1",
            "location": {"directory": "/repo"},
            "metadata": {"codenomad.schedule-carrier": true}
        });
        assert_eq!(check_ordinary_session("ses_1", "/repo", None, &carrier_meta).unwrap_err().0, Status::FORBIDDEN);
        assert_eq!(
            check_ordinary_session(
                "ses_cn_schedule_1",
                "/repo",
                None,
                &json!({"id":"ses_cn_schedule_1","location":{"directory":"/repo"}})
            )
            .unwrap_err()
            .0,
            Status::FORBIDDEN
        );

        let moved = json!({"id": "ses_1", "location": {"directory": "/other"}});
        assert_eq!(check_ordinary_session("ses_1", "/repo", None, &moved).unwrap_err().0, Status::FORBIDDEN);

        let with_ws = json!({"id": "ses_1", "location": {"directory": "/repo", "workspaceID": "ws_1"}});
        assert_eq!(check_ordinary_session("ses_1", "/repo", None, &with_ws).unwrap_err().0, Status::FORBIDDEN);
        assert!(check_ordinary_session("ses_1", "/repo", Some("ws_1"), &with_ws).is_ok());
    }

    #[tokio::test]
    async fn verify_ordinary_session_at_rechecks_live_record() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let routes = Router::new()
            .route(
                "/api/session/ses_ok",
                get(|| async { Json(json!({"data": {"id": "ses_ok", "location": {"directory": "/repo"}}})) }),
            )
            .route(
                "/api/session/ses_carrier",
                get(|| async {
                    Json(json!({
                        "data": {
                            "id": "ses_carrier",
                            "location": {"directory": "/repo"},
                            "title": "Mission schedule carrier"
                        }
                    }))
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let endpoint = Endpoint { url, password: "pw".into(), version: String::new(), pid: 0 };

        let ok_row = json!({"id": "ses_ok", "location": {"directory": "/repo"}});
        assert!(verify_ordinary_session_at(&client, &endpoint, "ses_ok", "/repo", None, &ok_row).await.is_ok());

        let disguised = json!({"id": "ses_carrier", "location": {"directory": "/repo"}});
        assert_eq!(
            verify_ordinary_session_at(&client, &endpoint, "ses_carrier", "/repo", None, &disguised)
                .await
                .unwrap_err()
                .0,
            Status::FORBIDDEN
        );
        server.abort();
    }
}
