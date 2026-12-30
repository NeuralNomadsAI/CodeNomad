//! Permission receipts: a session's asked and replied permissions, recorded from native events.
mod locks;
mod observers;
mod recovery;
#[cfg(test)]
mod tests;
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
pub(crate) use recovery::Recovery;
use serde::{Deserialize, Serialize};
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path as FsPath, PathBuf},
};

use crate::{
    App, Error, Shared, Workspace, error, not_found,
    opencode::{Endpoint, proof_read, proof_read::ProofReadBudget, session_record_before, upstream_error},
};

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Source {
    message_id: String,
    call_id: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    request_id: String,
    session_id: String,
    resources: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    #[serde(flatten)]
    request: Snapshot,
    decision: String,
    origin: String,
    resolved_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    request: Snapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<Receipt>,
}

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
async fn scope(app: &App, endpoint: &Endpoint, budget: &ProofReadBudget) -> Result<String, Error> {
    let failed = || error(Status::SERVICE_UNAVAILABLE, "Receipt scope unavailable");
    let url = endpoint.url.join("/api/config").map_err(|_| failed())?;
    let config = budget
        .get(&app.native, endpoint, url, |response| async {
            proof_read::read_json(response.error_for_status()?, 2 * 1024 * 1024).await
        })
        .await
        .map_err(|_| failed())?;
    let location = config
        .as_array()
        .ok_or_else(failed)?
        .iter()
        .find(|x| x["type"] == "directory")
        .and_then(|x| x["path"].as_str())
        .filter(|p| FsPath::new(p).is_absolute() && !p.contains('\0'))
        .ok_or_else(failed)?;
    let location = if cfg!(windows) { location.replace('/', "\\").to_lowercase() } else { location.into() };
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    Ok(hash(
        &json!([
            format!("host:{platform}"),
            location,
            hash(&json!(["basic", "opencode", endpoint.password]).to_string())
        ])
        .to_string(),
    ))
}
fn dir(app: &App, scope: &str, session: &str) -> PathBuf {
    app.data.join("permission-receipts").join(scope).join(hash(session))
}
fn is_record_file(name: &str) -> bool {
    name.strip_suffix(".json")
        .is_some_and(|stem| stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9')))
}
fn utf16_len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}
fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|v| !v.is_empty() && utf16_len(v) <= 512)
}
fn text(value: &Value) -> Option<String> {
    let v = value.as_str()?;
    if v.len() <= 4096 {
        return Some(v.to_owned());
    }
    if v.is_ascii() {
        return Some(v[..4096].to_owned());
    }
    let mut units = 0;
    for (idx, ch) in v.char_indices() {
        let next = units + ch.len_utf16();
        if next > 4096 {
            let mut out = String::with_capacity(idx + '\u{FFFD}'.len_utf8());
            out.push_str(&v[..idx]);
            out.push('\u{FFFD}');
            return Some(out);
        }
        if next == 4096 {
            return Some(v[..idx + ch.len_utf8()].to_owned());
        }
        units = next;
    }
    Some(v.to_owned())
}
fn snapshot(value: &Value) -> Option<Snapshot> {
    let source = &value["source"];
    let source = if source["type"] == "tool" {
        Some(Source { message_id: id(&source["messageID"])?.into(), call_id: id(&source["id"])?.into() })
    } else {
        None
    };
    Some(Snapshot {
        request_id: id(&value["id"])?.into(),
        session_id: id(&value["sessionID"])?.into(),
        action: text(&value["action"]),
        request_message: text(&value["message"]),
        source,
        resources: value["resources"].as_array().into_iter().flatten().filter_map(text).take(64).collect(),
    })
}
fn read(file: &FsPath) -> Result<Option<Record>, Error> {
    let failed = || error(Status::INTERNAL_SERVER_ERROR, "Permission receipt unavailable");
    // Two snapshots (64 resources, action, message and four IDs) plus reason,
    // at up to six JSON bytes per UTF-16 unit, fit in 4 MiB.
    const MAX: u64 = 4 << 20;
    match fs::File::open(file) {
        Ok(file) => {
            let meta = file.metadata().ok().filter(|m| m.is_file() && m.len() <= MAX).ok_or_else(failed)?;
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            file.take(MAX + 1).read_to_end(&mut bytes).map_err(|_| failed())?;
            if bytes.len() as u64 > MAX {
                return Err(failed());
            }
            serde_json::from_slice(&bytes).map(Some).map_err(|_| failed())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(failed()),
    }
}
fn persist(file: &FsPath, record: &Record) -> Result<(), Error> {
    fs::create_dir_all(file.parent().unwrap())
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Permission receipt unavailable"))?;
    crate::storage::write(file, &json!(record))
}
fn merge_snapshot(existing: &mut Snapshot, incoming: Snapshot) -> bool {
    let mut changed = false;
    if existing.action.is_none() && incoming.action.is_some() {
        existing.action = incoming.action;
        changed = true;
    }
    if existing.request_message.is_none() && incoming.request_message.is_some() {
        existing.request_message = incoming.request_message;
        changed = true;
    }
    if existing.source.is_none() && incoming.source.is_some() {
        existing.source = incoming.source;
        changed = true;
    }
    if existing.resources.is_empty() && !incoming.resources.is_empty() {
        existing.resources = incoming.resources;
        changed = true;
    }
    changed
}
fn incomplete_snapshot(request: &Snapshot) -> bool {
    request.action.is_none()
        || request.source.is_none()
        || request.request_message.is_none()
        || request.resources.is_empty()
}
fn owning_workspaces(
    app: &App,
    endpoint: &std::sync::Arc<Endpoint>,
    seed: &[Workspace],
    location: Option<&str>,
) -> Vec<Workspace> {
    let mut targets = Vec::new();
    for workspace in seed {
        if app.workspace_current(workspace) && !targets.iter().any(|existing: &Workspace| existing.id == workspace.id) {
            targets.push(workspace.clone());
        }
    }
    if !app.native.current(endpoint) {
        return targets;
    }
    let Some(location) = location else { return targets };
    let open = app.inner.lock().unwrap().workspaces.clone();
    for peer in open {
        if targets.iter().any(|existing| existing.id == peer.id) || !app.workspace_current(&peer) {
            continue;
        }
        let proof = crate::worktrees::ownership::LoadedOwnership::cached(app, &peer, endpoint);
        if proof.owns(app, &peer, location) && proof.valid(app) {
            targets.push(peer);
        }
    }
    targets
}
async fn capture(
    app: &App,
    scope: &str,
    request: Snapshot,
    current: impl FnOnce() -> bool + Send + 'static,
    reanchored: impl FnOnce(Vec<Workspace>, Option<String>, bool) + Send + 'static,
) -> Result<(), Error> {
    let file = dir(app, scope, &request.session_id).join(format!("{}.json", hash(&request.request_id)));
    locks::receipt(file, move |file| {
        if !current() {
            return Err(upstream_error());
        }
        match read(file)? {
            None => {
                persist(file, &Record { request, receipt: None })?;
                Ok(())
            }
            // Enrich an incomplete pending snapshot before settlement.
            Some(mut entry) if entry.receipt.is_none() => {
                if merge_snapshot(&mut entry.request, request) {
                    persist(file, &entry)?;
                }
                Ok(())
            }
            // A native settlement or compact denial can persist before the full snapshot arrives.
            Some(mut entry)
                if entry
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| matches!(receipt.origin.as_str(), "native" | "codenomad")) =>
            {
                let origin_is_native = entry.receipt.as_ref().is_some_and(|receipt| receipt.origin == "native");
                let same_message = entry.request.source.as_ref().is_some_and(|source| {
                    request.source.as_ref().is_some_and(|incoming| incoming.message_id == source.message_id)
                });
                if merge_snapshot(&mut entry.request, request) {
                    entry.receipt.as_mut().unwrap().request = entry.request.clone();
                    persist(file, &entry)?;
                    let message = entry.request.source.as_ref().map(|source| source.message_id.clone());
                    reanchored(observers::take(file), message, true);
                } else if origin_is_native && same_message {
                    let message = entry.request.source.as_ref().map(|source| source.message_id.clone());
                    reanchored(Vec::new(), message, false);
                }
                Ok(())
            }
            Some(_) => Ok(()),
        }
    })
    .await
}

pub async fn observe(
    app: &Shared,
    endpoint: &std::sync::Arc<Endpoint>,
    event: &Value,
    recipients: &[Workspace],
    location: Option<&str>,
) -> Result<(), Error> {
    let kind = event["type"].as_str().unwrap_or_default();
    if !matches!(kind, "permission.asked" | "permission.replied" | "session.deleted") || recipients.is_empty() {
        return Ok(());
    }
    let data = &event["data"];
    let Some(session) = id(&data["sessionID"]) else { return Ok(()) };
    let scope = scope(app, endpoint, &ProofReadBudget::new()).await?;
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    if kind == "permission.asked" {
        if let Some(request) = snapshot(data) {
            let (owner, endpoint) = (app.clone(), endpoint.clone());
            let (dispatch, pinned) = (app.clone(), endpoint.clone());
            let session = request.session_id.clone();
            let recipients = recipients.to_vec();
            let location = location
                .or_else(|| {
                    event["location"]
                        .get("workspaceID")
                        .is_none()
                        .then(|| event["location"]["directory"].as_str())
                        .flatten()
                })
                .map(str::to_owned);
            capture(
                app,
                &scope,
                request,
                move || owner.native.current(&endpoint),
                move |mut previous, message, enriched| {
                    let targets = if enriched {
                        for workspace in recipients {
                            if !previous.iter().any(|w| w.id == workspace.id) {
                                previous.push(workspace);
                            }
                        }
                        owning_workspaces(&dispatch, &pinned, &previous, location.as_deref())
                    } else {
                        previous
                    };
                    invalidate_fallbacks(&dispatch, &pinned, &session, message.as_deref(), targets);
                },
            )
            .await?;
        }
        return Ok(());
    }
    let folder = dir(app, &scope, session);
    let (owner, pinned) = (app.clone(), endpoint.clone());
    if kind == "session.deleted" {
        return locks::session(folder, move |folder| {
            if !owner.native.current(&pinned) {
                return Err(upstream_error());
            }
            match fs::remove_dir_all(folder) {
                Ok(()) => {
                    observers::forget(folder);
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(error(Status::SERVICE_UNAVAILABLE, "Permission receipt unavailable")),
            }
        })
        .await;
    }
    if let (Some(request), Some(decision @ ("once" | "always" | "reject"))) =
        (id(&data["requestID"]), data["reply"].as_str())
    {
        let file = folder.join(format!("{}.json", hash(request)));
        let decision = decision.to_owned();
        let observed = recipients.to_vec();
        let resolved_at = event["created"].as_u64().unwrap_or_else(|| jiff::Timestamp::now().as_millisecond() as u64);
        let fallback = Snapshot {
            request_id: request.into(),
            session_id: session.into(),
            resources: Vec::new(),
            action: None,
            request_message: None,
            source: None,
        };
        let source = locks::receipt(file, move |file| {
            if !owner.native.current(&pinned) {
                return Err(upstream_error());
            }
            let mut saved = read(file)?.unwrap_or(Record { request: fallback, receipt: None });
            if saved.receipt.is_none() {
                saved.receipt = Some(Receipt {
                    request: saved.request.clone(),
                    decision,
                    origin: "native".into(),
                    reason: None,
                    resolved_at,
                });
                persist(file, &saved)?;
            }
            if incomplete_snapshot(&saved.request) {
                observers::remember(file, observed);
            }
            Ok(saved.request.source)
        })
        .await?;
        for workspace in recipients {
            if app.workspace(&workspace.id.to_string()).is_ok() {
                let mut changed =
                    json!({"type":"permission.receiptsChanged","instanceId":workspace.id,"sessionId":session});
                if let Some(source) = &source {
                    changed["messageId"] = json!(source.message_id);
                }
                app.emit(changed);
            }
        }
    }
    Ok(())
}

fn invalidate_fallbacks(
    app: &Shared,
    endpoint: &std::sync::Arc<Endpoint>,
    session: &str,
    message: Option<&str>,
    previous: Vec<Workspace>,
) {
    for workspace in previous {
        if !app.native.current(endpoint) || !app.workspace_current(&workspace) {
            continue;
        }
        let mut change = json!({"type":"permission.receiptsChanged","instanceId":workspace.id,"sessionId":session});
        app.emit(change.clone());
        if let Some(message) = message {
            change["messageId"] = json!(message);
            app.emit(change);
        }
    }
}

pub struct Prepared {
    file: PathBuf,
    decision: String,
    reason: Option<String>,
}

/// Reuse the admitted request and pin the receipt's original storage namespace.
pub async fn prepare(
    app: &App,
    endpoint: &Endpoint,
    request: &Value,
    input: &Value,
    budget: &ProofReadBudget,
) -> Result<Prepared, Error> {
    let request = snapshot(request).ok_or_else(|| upstream_error())?;
    let decision = input["decision"].as_str().ok_or_else(|| upstream_error())?.to_owned();
    let reason = text(&input["message"]);
    let scope = scope(app, endpoint, budget).await?;
    let file = dir(app, &scope, &request.session_id).join(format!("{}.json", hash(&request.request_id)));
    tokio::time::timeout_at(
        budget.deadline,
        locks::receipt(file.clone(), move |file| {
            match read(file)? {
                None => persist(file, &Record { request, receipt: None })?,
                Some(mut existing) if existing.receipt.is_none() => {
                    if merge_snapshot(&mut existing.request, request) {
                        persist(file, &existing)?;
                    }
                }
                Some(_) => {}
            }
            Ok(())
        }),
    )
    .await
    .map_err(|_| upstream_error())??;
    Ok(Prepared { file, decision, reason })
}
impl Prepared {
    /// Upgrade only the same native decision; a removed snapshot stays removed.
    pub async fn confirm(
        self,
        app: &Shared,
        endpoint: &std::sync::Arc<Endpoint>,
        workspace: &Workspace,
        location: &str,
    ) -> Result<(), Error> {
        let (app_task, endpoint_task, workspace_task, location_task) =
            (app.clone(), endpoint.clone(), workspace.clone(), location.to_owned());
        let confirmed = locks::receipt(self.file, move |file| {
            let Some(mut saved) = read(file)? else { return Ok(None) };
            if saved.receipt.as_ref().is_some_and(|r| r.origin != "native" || r.decision != self.decision) {
                return Ok(None);
            }
            let at = saved
                .receipt
                .as_ref()
                .map(|r| r.resolved_at)
                .unwrap_or_else(|| jiff::Timestamp::now().as_millisecond() as u64);
            saved.receipt = Some(Receipt {
                request: saved.request.clone(),
                decision: self.decision,
                origin: "codenomad".into(),
                resolved_at: at,
                reason: self.reason,
            });
            persist(file, &saved)?;
            let notified = owning_workspaces(
                &app_task,
                &endpoint_task,
                std::slice::from_ref(&workspace_task),
                Some(&location_task),
            );
            if incomplete_snapshot(&saved.request) && !notified.is_empty() {
                observers::remember(file, notified.clone());
            }
            Ok(Some((saved.request, notified)))
        })
        .await?;
        let Some((saved, notified)) = confirmed else { return Ok(()) };
        for target in notified {
            let mut change =
                json!({"type":"permission.receiptsChanged","instanceId":target.id,"sessionId":saved.session_id});
            if let Some(source) = &saved.source {
                change["messageId"] = json!(source.message_id);
            }
            app.emit(change);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    message_id: Option<String>,
    unanchored: Option<String>,
    cursor: Option<String>,
    limit: Option<u8>,
}
fn reply(status: Status, data: impl Serialize) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(data)).into_response()
}
fn route_error(status: Status, text: &str) -> Response {
    reply(status, json!({"statusCode":status.as_u16(),"error":status.canonical_reason(),"message":text}))
}
#[cfg(test)]
static LAST_SCAN_THREAD: std::sync::Mutex<Option<std::thread::ThreadId>> = std::sync::Mutex::new(None);

#[derive(Serialize)]
struct ReceiptPage {
    receipts: Vec<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

fn scan_receipts_page(
    folder: &FsPath,
    session: &str,
    message_id: Option<&str>,
    cursor: Option<&str>,
    limit: usize,
) -> Result<ReceiptPage, Error> {
    #[cfg(test)]
    {
        *LAST_SCAN_THREAD.lock().unwrap() = Some(std::thread::current().id());
    }
    let failed = || error(Status::INTERNAL_SERVER_ERROR, "Permission receipt unavailable");
    let mut names = match fs::read_dir(folder) {
        Ok(read) => read
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| is_record_file(n) && cursor.is_none_or(|c| n.as_str() > c))
            .collect::<Vec<_>>(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err(failed()),
    };
    names.sort_unstable();
    // The client admits 6 MiB including the envelope and optional 69-byte filename.
    let mut remaining = (6 << 20) - 128;
    let mut receipts = Vec::with_capacity(limit.min(names.len()));
    let mut scanned = 0;
    let mut path = folder.to_path_buf();
    for name in &names {
        path.push(name);
        let record = read(&path).map_err(|_| failed())?;
        path.pop();
        if let Some(receipt) = record.and_then(|record| record.receipt) {
            if receipt.request.session_id != session {
                return Err(failed());
            }
            if receipt.request.source.as_ref().map(|s| s.message_id.as_str()) == message_id {
                let receipt = to_raw_value(&receipt).map_err(|_| failed())?;
                let bytes = receipt.get().len() + 1; // Include the separator.
                if bytes > remaining {
                    if receipts.is_empty() {
                        return Err(failed());
                    }
                    break;
                }
                remaining -= bytes;
                receipts.push(receipt);
            }
        }
        scanned += 1;
        if receipts.len() >= limit || scanned >= 500 {
            break;
        }
    }
    let next = (scanned < names.len()).then(|| names[scanned - 1].clone());
    Ok(ReceiptPage { receipts, next })
}

pub async fn list(
    State(app): State<Shared>,
    Path((workspace, session)): Path<(String, String)>,
    input: Result<Query<Input>, QueryRejection>,
) -> Response {
    let invalid = || reply(Status::BAD_REQUEST, json!({"error":"Invalid permission receipt query"}));
    let Ok(Query(input)) = input else { return invalid() };
    if !session.starts_with("ses")
        || utf16_len(&session) > 512
        || input.message_id.as_ref().is_some_and(|x| x.is_empty() || utf16_len(x) > 512)
        || input.unanchored.as_deref().is_some_and(|x| x != "true")
        || input.message_id.is_some() == input.unanchored.is_some()
        || input.cursor.as_ref().is_some_and(|x| !is_record_file(x))
        || input.limit.is_some_and(|x| !(1..=100).contains(&x))
    {
        return invalid();
    }
    let Ok(open) = app.workspace(&workspace) else { return route_error(not_found().0, "Workspace not found") };
    let Ok(physical) = same_file::Handle::from_path(&open.path) else {
        return route_error(Status::CONFLICT, "Workspace changed");
    };
    let Some(endpoint) = app.native.endpoint() else {
        return route_error(Status::SERVICE_UNAVAILABLE, "Receipt scope unavailable");
    };
    let budget = ProofReadBudget::new();
    let found = match session_record_before(&app, &endpoint, &session, &budget).await {
        Ok(found) => found,
        Err((Status::NOT_FOUND, _)) => return route_error(Status::NOT_FOUND, "Session not found"),
        Err((status, _)) => return route_error(status, "OpenCode is unavailable"),
    };
    let placement = match tokio::time::timeout_at(
        budget.deadline,
        owned_location(&app, &open, &endpoint, &found["location"]),
    )
    .await
    {
        Ok(Some(placement)) => placement,
        Ok(None) => return route_error(Status::FORBIDDEN, "Session does not belong to workspace"),
        Err(_) => return route_error(Status::BAD_GATEWAY, "OpenCode is unavailable"),
    };
    let Ok(scope) = scope(&app, &endpoint, &budget).await else {
        return route_error(Status::SERVICE_UNAVAILABLE, "Receipt scope unavailable");
    };
    let folder = dir(&app, &scope, &session);
    let (scan_session, scan_message, scan_cursor, scan_limit) =
        (session.clone(), input.message_id.clone(), input.cursor.clone(), usize::from(input.limit.unwrap_or(100)));
    let Ok(Ok(page)) = tokio::task::spawn_blocking(move || {
        scan_receipts_page(&folder, &scan_session, scan_message.as_deref(), scan_cursor.as_deref(), scan_limit)
    })
    .await
    else {
        return route_error(Status::INTERNAL_SERVER_ERROR, "Permission receipt unavailable");
    };
    let live = || {
        app.native.current(&endpoint)
            && app.workspace_current(&open)
            && same_file::Handle::from_path(&open.path).is_ok_and(|path| path == physical)
    };
    if !live()
        || !session_record_before(&app, &endpoint, &session, &budget)
            .await
            .is_ok_and(|current| current["location"] == found["location"] && current["projectID"] == found["projectID"])
        || !live()
        || !placement.live(&app, &open)
        || !app.native.current(&endpoint)
    {
        return route_error(Status::CONFLICT, "Workspace changed");
    }
    reply(Status::OK, page)
}

async fn owned_location(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &std::sync::Arc<Endpoint>,
    location: &Value,
) -> Option<crate::worktrees::ownership::ReceiptLocation> {
    if location.get("workspaceID").is_some() {
        return None;
    }
    let directory = location["directory"].as_str()?;
    crate::worktrees::ownership::receipt_location(app, workspace, endpoint, directory).await
}
