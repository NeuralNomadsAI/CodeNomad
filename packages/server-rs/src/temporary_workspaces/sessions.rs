use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::registry::within;
use crate::{App, Error, error, opencode};

const MAX_SESSION_PAGES: usize = 1000;
const SESSION_PAGE_LIMIT: &str = "200";

pub(super) struct SessionInventory {
    pub(super) in_folder: Vec<Value>,
    pub(super) external_descendants: Vec<Value>,
}

pub(super) async fn list_sessions(
    app: &App,
    endpoint: &Arc<opencode::Endpoint>,
    directory: &str,
) -> Result<SessionInventory, Error> {
    // 1. Unfiltered inventory discovers sessions in `directory` and any subfolder (since OpenCode
    // filters `directory=` by exact equality).
    let mut all_sessions = list_session_pages(app, endpoint, None).await?;
    let mut seen: HashSet<String> =
        all_sessions.iter().filter_map(|row| row["id"].as_str().map(str::to_owned)).collect();

    // 2. Targeted `parentID=` BFS from every session inside `directory` ensures descendants moved
    // outside `directory` whose `time_updated` shifted across global pagination boundaries are
    // still discovered before recursive native removal.
    let mut queue: Vec<String> = all_sessions
        .iter()
        .filter(|row| row["location"]["directory"].as_str().is_some_and(|dir| within(directory, dir)))
        .filter_map(|row| row["id"].as_str().map(str::to_owned))
        .collect();
    let mut expanded: HashSet<String> = queue.iter().cloned().collect();
    while let Some(parent_id) = queue.pop() {
        let children = list_session_pages(app, endpoint, Some(&parent_id)).await?;
        for child in children {
            let sid = child["id"].as_str().ok_or_else(|| opencode::upstream_error())?.to_owned();
            if seen.insert(sid.clone()) {
                all_sessions.push(child);
            }
            if expanded.insert(sid.clone()) {
                queue.push(sid);
            }
        }
    }

    Ok(partition_sessions(all_sessions, directory))
}

async fn list_session_pages(
    app: &App,
    endpoint: &Arc<opencode::Endpoint>,
    parent_id: Option<&str>,
) -> Result<Vec<Value>, Error> {
    let mut sessions = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_cursors = HashSet::new();
    let mut cursor: Option<String> = None;

    for _ in 0..MAX_SESSION_PAGES {
        let url = endpoint.url.join("/api/session").map_err(|_| opencode::upstream_error())?;
        let mut req = app
            .native
            .client
            .get(url)
            .basic_auth("opencode", Some(&endpoint.password))
            .timeout(Duration::from_secs(15));
        if let Some(next) = &cursor {
            req = req.query(&[("cursor", next.as_str()), ("limit", SESSION_PAGE_LIMIT)]);
        } else if let Some(parent) = parent_id {
            // Ascending `time_updated` order keeps concurrent monotonic updates ahead of the
            // cursor anchor so pagination cannot skip unseen sessions or moved descendants.
            req = req.query(&[("parentID", parent), ("order", "asc"), ("limit", SESSION_PAGE_LIMIT)]);
        } else {
            req = req.query(&[("order", "asc"), ("limit", SESSION_PAGE_LIMIT)]);
        }
        let response = req.send().await.map_err(|_| opencode::upstream_error())?;
        if !response.status().is_success() {
            return Err(opencode::upstream_error());
        }
        let page: Value = response.json().await.map_err(|_| opencode::upstream_error())?;
        let rows = page["data"].as_array().ok_or_else(|| opencode::upstream_error())?;
        let cursor_obj = page.get("cursor").and_then(Value::as_object).ok_or_else(|| opencode::upstream_error())?;
        for row in rows {
            let sid = row["id"].as_str().filter(|s| opencode::valid_id(s)).ok_or_else(|| opencode::upstream_error())?;
            let _ = row["location"]["directory"].as_str().ok_or_else(|| opencode::upstream_error())?;
            if seen.insert(sid.to_owned()) {
                sessions.push(row.clone());
            }
        }
        match cursor_obj.get("next") {
            None | Some(Value::Null) => return Ok(sessions),
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && seen_cursors.insert(next.clone()) =>
            {
                cursor = Some(next.clone());
            }
            _ => return Err(opencode::upstream_error()),
        }
    }
    Err(error(Status::INTERNAL_SERVER_ERROR, "Session listing exceeded pagination limit"))
}

fn partition_sessions(all_sessions: Vec<Value>, directory: &str) -> SessionInventory {
    let mut children_by_parent: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut in_folder_idx = HashSet::new();
    for (idx, row) in all_sessions.iter().enumerate() {
        if let Some(parent) = row["parentID"].as_str() {
            children_by_parent.entry(parent).or_default().push(idx);
        }
        if row["location"]["directory"].as_str().is_some_and(|dir| within(directory, dir)) {
            in_folder_idx.insert(idx);
        }
    }
    let mut queue: Vec<usize> = in_folder_idx.iter().copied().collect();
    let mut visited = in_folder_idx.clone();
    let mut external_idx = HashSet::new();
    while let Some(idx) = queue.pop() {
        let Some(sid) = all_sessions[idx]["id"].as_str() else {
            continue;
        };
        if let Some(children) = children_by_parent.get(sid) {
            for &child in children {
                if visited.insert(child) {
                    if !in_folder_idx.contains(&child) {
                        external_idx.insert(child);
                    }
                    queue.push(child);
                }
            }
        }
    }
    let mut in_folder = Vec::new();
    let mut external_descendants = Vec::new();
    for (idx, row) in all_sessions.into_iter().enumerate() {
        if in_folder_idx.contains(&idx) {
            in_folder.push(row);
        } else if external_idx.contains(&idx) {
            external_descendants.push(row);
        }
    }
    SessionInventory { in_folder, external_descendants }
}

pub(super) async fn active_sessions(app: &App, endpoint: &Arc<opencode::Endpoint>) -> Result<HashSet<String>, Error> {
    let url = endpoint.url.join("/api/session/active").map_err(|_| opencode::upstream_error())?;
    let response = app
        .native
        .client
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| opencode::upstream_error())?;
    if !response.status().is_success() {
        return Err(opencode::upstream_error());
    }
    let body: Value = response.json().await.map_err(|_| opencode::upstream_error())?;
    let map = body.get("data").and_then(Value::as_object).ok_or_else(|| opencode::upstream_error())?;
    Ok(map.keys().cloned().collect())
}

pub(super) fn deepest_first(sessions: &[Value]) -> Vec<&Value> {
    let by_id: HashMap<&str, Option<&str>> =
        sessions.iter().filter_map(|s| Some((s["id"].as_str()?, s["parentID"].as_str()))).collect();
    let depth = |session: &Value| -> usize {
        let mut count = 0usize;
        let mut parent = session["parentID"].as_str();
        while let Some(pid) = parent {
            if !by_id.contains_key(pid) || count >= sessions.len() {
                break;
            }
            count += 1;
            parent = by_id.get(pid).copied().flatten();
        }
        count
    };
    let mut ordered: Vec<&Value> = sessions.iter().collect();
    ordered.sort_by_key(|session| Reverse(depth(session)));
    ordered
}

pub(super) async fn remove_session(
    app: &App,
    endpoint: &Arc<opencode::Endpoint>,
    session_id: &str,
) -> Result<(), Error> {
    let url = endpoint.url.join(&format!("/api/session/{session_id}")).map_err(|_| opencode::upstream_error())?;
    let response = app
        .native
        .client
        .delete(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| opencode::upstream_error())?;
    let status = response.status();
    if status.is_success() || status == Status::NOT_FOUND {
        return Ok(());
    }
    let body: Value = response.json().await.unwrap_or_default();
    if is_session_not_found(&body) {
        return Ok(());
    }
    Err(opencode::upstream_error())
}

fn is_session_not_found(body: &Value) -> bool {
    let matches_tag = |v: &Value| matches!(v.as_str(), Some("SessionNotFoundError" | "NotFoundError"));
    matches_tag(&body["_tag"])
        || matches_tag(&body["name"])
        || matches_tag(&body["error"]["_tag"])
        || matches_tag(&body["error"]["name"])
}
