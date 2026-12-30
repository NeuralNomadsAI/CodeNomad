//! The queues of the loaded Locations, from OpenCode's own list routes.
//!
//! Pending requests live in OpenCode's memory only. `/api/debug/location` names the loaded Locations
//! without booting any, and a Location that is not loaded has nothing pending.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::Refusal;
use crate::{
    App,
    opencode::{Endpoint, controls::opencode_request_message},
};

/// One deadline for all the reads of an answer.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// The largest answer the client reads; refused beyond, it splits its batch.
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// A client batch has at most 16 folders, and these are reads of memory.
const LOCATIONS_AT_ONCE: usize = 16;

/// A requested folder with the queues of its loaded Locations, or why it is not covered.
pub(super) type Folder = (String, Result<Vec<Value>, &'static str>);

/// Folder equality: separators normalised, case folded on Windows.
fn key(folder: &str) -> String {
    let path = Path::new(folder).components().collect::<PathBuf>().to_string_lossy().into_owned();
    if cfg!(windows) { path.to_lowercase() } else { path }
}

async fn get(
    app: &App,
    endpoint: &Endpoint,
    path: &str,
    folder: Option<&str>,
    deadline: Instant,
) -> Result<Value, Refusal> {
    let url = endpoint.url.join(path).map_err(|_| Refusal::Unavailable)?;
    let mut request = app.native.client_for(endpoint).get(url).basic_auth("opencode", Some(&endpoint.password));
    if let Some(folder) = folder {
        request = request.query(&[("location[directory]", folder)]);
    }
    let body = async {
        match request.send().await.and_then(reqwest::Response::error_for_status) {
            Ok(response) => crate::opencode::read_json(response, MAX_BYTES).await.ok(),
            Err(_) => None,
        }
    };
    tokio::time::timeout_at(deadline, body).await.map_err(|_| Refusal::Timeout)?.ok_or(Refusal::Unavailable)
}

/// One pending list of a Location, only if OpenCode answered for that Location.
async fn list(app: &App, endpoint: &Endpoint, path: &str, at: &str, deadline: Instant) -> Option<Value> {
    let mut body = get(app, endpoint, path, Some(at), deadline).await.ok()?;
    let answered = body["location"]["directory"].as_str().map(key) == Some(key(at));
    (answered && body["data"].is_array()).then(|| body["data"].take())
}

/// The same message as in the conversation's own list.
fn show_opencode_request(row: &mut Value) {
    if let Some(input) = row["metadata"]["input"].as_object()
        && let Some(message) = opencode_request_message(&row["action"], &row["resources"], &row["message"], input)
    {
        row["message"] = message;
    }
}

async fn location(
    app: &App,
    endpoint: &Endpoint,
    (order, folder): (usize, usize),
    at: String,
    deadline: Instant,
) -> (usize, usize, Option<Value>) {
    let (forms, permissions) = tokio::join!(
        list(app, endpoint, "/api/form", &at, deadline),
        list(app, endpoint, "/api/permission/request", &at, deadline),
    );
    let queues = forms.zip(permissions).map(|(forms, mut permissions)| {
        permissions.as_array_mut().into_iter().flatten().for_each(show_opencode_request);
        json!({"location": {"directory": at}, "forms": forms, "permissions": permissions})
    });
    (order, folder, queues)
}

/// The answer contract, field by field, and 1,024 requests per folder and kind.
fn valid(folder: &str, locations: &[Value]) -> bool {
    let count = |kind: &str| locations.iter().map(|l| l[kind].as_array().map_or(0, Vec::len)).sum::<usize>();
    count("forms") <= 1024
        && count("permissions") <= 1024
        && crate::sessions::history::pending_valid(&json!({"output": {"originDirectory": folder,
            "data": [{"directory": folder, "status": "complete", "locations": locations}]}}))
}

pub(super) async fn read(
    app: &App,
    endpoint: &Endpoint,
    folders: &[String],
    deadline: Instant,
) -> Result<Vec<Folder>, Refusal> {
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let deadline = deadline.min(Instant::now() + READ_TIMEOUT);
    let loaded = get(app, endpoint, "/api/debug/location", None, deadline).await?;
    // Every row must read: an unknown shape must not pass for a closed folder.
    let loaded = loaded
        .as_array()
        .and_then(|rows| rows.iter().map(|row| row["directory"].as_str()).collect::<Option<Vec<_>>>())
        .ok_or(Refusal::Unavailable)?;
    let mut answers: Vec<Folder> = Vec::new();
    let mut reads = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        let wanted = key(folder);
        let mut refs: Vec<&str> = Vec::new();
        let mut answer = Ok(Vec::new());
        for at in loaded.iter().copied().filter(|at| key(at) == wanted) {
            // Identical rows differ by a workspace selector, which the list routes cannot name.
            if refs.contains(&at) {
                answer = Err("not-owned");
            }
            refs.push(at);
        }
        if answer.is_ok() {
            for at in refs {
                reads.push(location(app, endpoint, (reads.len(), index), at.to_owned(), deadline));
            }
        }
        answers.push((folder.clone(), answer));
    }
    if reads.len() > 64 {
        return Err(Refusal::Unavailable);
    }
    // Unordered, so that a slow folder does not hold back the start of the others.
    let mut done: Vec<(usize, usize, Option<Value>)> =
        stream::iter(reads).buffer_unordered(LOCATIONS_AT_ONCE).collect().await;
    done.sort_by_key(|(order, ..)| *order);
    for (_, folder, queues) in done {
        match (queues, &mut answers[folder].1) {
            (Some(queues), Ok(locations)) => locations.push(queues),
            (None, answer) => *answer = Err("unavailable"),
            _ => {}
        }
    }
    let mut size = 0;
    for (folder, answer) in &mut answers {
        if answer.as_ref().is_ok_and(|locations| !valid(folder, locations)) {
            *answer = Err("unavailable");
        }
        if let Ok(locations) = answer {
            size += serde_json::to_vec(locations).map_or(MAX_BYTES, |bytes| bytes.len());
        }
    }
    if size > MAX_BYTES {
        return Err(Refusal::Unavailable);
    }
    Ok(answers)
}
