//! `GET /api/workspaces/{id}/files/content-search`: physically confined, budgeted
//! single-line Unicode literal content search inside a workspace or owned worktree.
mod matcher;
mod scan;
#[cfg(test)]
mod tests;

use super::{Input, root, select, unavailable};
use crate::{Error, Shared, error};
use axum::{
    Json,
    extract::{Path as Route, RawQuery, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    borrow::Cow,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Semaphore;

pub(super) const MAX_QUERY_BYTES: usize = 512;
pub(super) const DEFAULT_LIMIT: usize = 100;
pub(super) const MAX_LIMIT: usize = 200;
pub(super) const MAX_CONCURRENT_SEARCHES: usize = 4;

static SEARCH_SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_SEARCHES)));

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedQuery {
    directory: Option<String>,
    worktree: Option<String>,
    q: String,
    case_sensitive: bool,
    limit: usize,
}

fn bad_request(message: &str) -> Error {
    error(Status::BAD_REQUEST, message)
}

fn decode_form_value(raw: &str) -> Option<String> {
    let replaced = if raw.contains('+') { Cow::Owned(raw.replace('+', " ")) } else { Cow::Borrowed(raw) };
    crate::shared::decode_component(&replaced)
}

fn parse_query(raw: Option<&str>) -> Result<ParsedQuery, Error> {
    let raw = raw.ok_or_else(|| bad_request("Query parameter 'q' is required"))?;
    let mut directory: Option<String> = None;
    let mut worktree: Option<String> = None;
    let mut q: Option<String> = None;
    let mut case_sensitive: Option<bool> = None;
    let mut limit: Option<usize> = None;

    for segment in raw.split('&') {
        if segment.is_empty() {
            continue;
        }
        let (key_raw, val_raw) = segment.split_once('=').unwrap_or((segment, ""));
        let key = decode_form_value(key_raw).ok_or_else(|| bad_request("Invalid query encoding"))?;
        match key.as_str() {
            "q" => {
                if q.is_some() {
                    return Err(bad_request("Duplicate query parameter 'q'"));
                }
                q = Some(decode_form_value(val_raw).ok_or_else(|| bad_request("Invalid query encoding"))?);
            }
            "directory" => {
                if directory.is_some() {
                    return Err(bad_request("Duplicate query parameter 'directory'"));
                }
                directory = Some(decode_form_value(val_raw).ok_or_else(|| bad_request("Invalid query encoding"))?);
            }
            "worktree" => {
                if worktree.is_some() {
                    return Err(bad_request("Duplicate query parameter 'worktree'"));
                }
                worktree = Some(decode_form_value(val_raw).ok_or_else(|| bad_request("Invalid query encoding"))?);
            }
            "case_sensitive" => {
                if case_sensitive.is_some() {
                    return Err(bad_request("Duplicate query parameter 'case_sensitive'"));
                }
                let val = decode_form_value(val_raw).ok_or_else(|| bad_request("Invalid query encoding"))?;
                case_sensitive = Some(match val.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(bad_request("Invalid 'case_sensitive' parameter")),
                });
            }
            "limit" => {
                if limit.is_some() {
                    return Err(bad_request("Duplicate query parameter 'limit'"));
                }
                let val = decode_form_value(val_raw).ok_or_else(|| bad_request("Invalid query encoding"))?;
                if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad_request("Invalid 'limit' parameter"));
                }
                let parsed = val.parse::<usize>().map_err(|_| bad_request("Invalid 'limit' parameter"))?;
                if parsed == 0 || parsed > MAX_LIMIT {
                    return Err(bad_request("Parameter 'limit' must be between 1 and 200"));
                }
                limit = Some(parsed);
            }
            _ => {}
        }
    }

    let q = q.ok_or_else(|| bad_request("Query parameter 'q' is required"))?;
    if q.is_empty() {
        return Err(bad_request("Query parameter 'q' must not be empty"));
    }
    if q.len() > MAX_QUERY_BYTES {
        return Err(bad_request("Query parameter 'q' is too long"));
    }
    if q.contains(['\r', '\n', '\0']) {
        return Err(bad_request("Query parameter 'q' must be a single line"));
    }

    Ok(ParsedQuery {
        directory,
        worktree,
        q,
        case_sensitive: case_sensitive.unwrap_or(false),
        limit: limit.unwrap_or(DEFAULT_LIMIT),
    })
}

/// `GET /api/workspaces/{id}/files/content-search`
pub async fn route(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(raw): RawQuery,
) -> Result<Response, Error> {
    let parsed = parse_query(raw.as_deref())?;
    let input = Input { path: None, directory: parsed.directory, worktree: parsed.worktree };
    let w = select(&app, &id, &input).await?;
    let Ok(permit) = Arc::clone(&SEARCH_SLOTS).try_acquire_owned() else {
        return Ok((
            Status::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
            Json(json!({ "error": "Content search is busy" })),
        )
            .into_response());
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel_guard = CancelOnDrop(Arc::clone(&cancelled));
    let w_scan = w.clone();
    let app_scan = app.clone();
    let q_scan = parsed.q;
    let case_sensitive = parsed.case_sensitive;
    let limit = parsed.limit;
    let response = tokio::task::spawn_blocking(move || -> Result<scan::ContentSearchResponse, Error> {
        let _permit = permit;
        root(&w_scan)?;
        let root_real = crate::fs_util::paths::canonicalize(&w_scan.path).map_err(|_| unavailable())?;
        let respect_gitignore = app_scan.settings.respect_gitignore();
        Ok(scan::search_root(
            &root_real,
            &q_scan,
            case_sensitive,
            limit,
            respect_gitignore,
            &cancelled,
            scan::Limits::DEFAULT,
        ))
    })
    .await
    .map_err(|_| unavailable())??;
    app.workspace(&id)?;
    Ok(Json(response).into_response())
}
