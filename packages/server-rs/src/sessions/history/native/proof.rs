//! Proof that the resolved file is the database its daemon writes: the daemon stores a fresh random
//! value (`POST /api/experimental/space/write`), which another database or a copy made before the
//! write cannot hold. One key is overwritten, so a database keeps one row and no deletion marker.
//! A proof belongs to its daemon, not to the request that started it: a slow disk delays it, and the
//! requests that stop waiting leave it running for the next one.
use super::{
    BlockingError, InterruptGuard,
    binding::{Candidate, EndpointKey, FileIdentity},
    binding_cache, in_snapshot,
};
use crate::opencode::{Endpoint, Native};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};
use tokio_util::sync::CancellationToken;

const SPACE: &str = "codenomad.database-proof";
const KEY: &str = "database";
/// The longest a window waits for a proof while the plugin can answer it instead.
pub(super) const WINDOW_WAIT: Duration = Duration::from_secs(3);
/// The longest one proof lasts, write and read together: a lost answer or a read stuck on the disk would
/// otherwise keep every later request on it.
pub(super) const PROOF_LIMIT: Duration = Duration::from_secs(30);
pub(super) const NO_ROUTE: &str = "proof_route_missing";

/// The file that holds the value.
type Outcome = Result<PathBuf, &'static str>;
type Files = Vec<(PathBuf, FileIdentity)>;
type Target = (EndpointKey, Files);

/// The proofs under way, one per daemon and files.
static UNDER_WAY: Mutex<Vec<(Target, watch::Receiver<Option<Outcome>>)>> = Mutex::new(Vec::new());

/// Whether [`ensure`] has a proof to wait for.
pub(super) fn waits(endpoint_key: &EndpointKey, path: &Path, file_id: &FileIdentity) -> bool {
    let mut cache = binding_cache().lock().unwrap_or_else(|e| e.into_inner());
    !cache.lacks_proof_route(endpoint_key) && !cache.contains(endpoint_key, path, file_id)
}

/// Binds `path` to this daemon, once per daemon generation and file. `Err` names why the read goes
/// to the plugin. Those who ask while a proof is under way wait for that one, each until its `deadline`.
pub(super) async fn ensure(
    app: &crate::App,
    endpoint: &Arc<Endpoint>,
    endpoint_key: &EndpointKey,
    path: &Path,
    file_id: &FileIdentity,
    deadline: Instant,
) -> Result<(), &'static str> {
    let files = vec![(path.to_path_buf(), file_id.clone())];
    holder(app, endpoint, endpoint_key, files, deadline).await.map(drop)
}

/// Which of `files` this daemon writes: one value stored, then looked for in each.
async fn holder(
    app: &crate::App,
    endpoint: &Arc<Endpoint>,
    endpoint_key: &EndpointKey,
    files: Files,
    deadline: Instant,
) -> Outcome {
    let mut proof = {
        // Held while the cache is read: a proof that ends records itself there before it answers.
        let mut under_way = UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut cache = binding_cache().lock().unwrap_or_else(|e| e.into_inner());
            if cache.lacks_proof_route(endpoint_key) {
                return Err(NO_ROUTE);
            }
            if let Some((path, _)) = files.iter().find(|(path, id)| cache.contains(endpoint_key, path, id)) {
                return Ok(path.clone());
            }
        }
        under_way.retain(|(_, proof)| proof.borrow().is_none() && proof.has_changed().is_ok());
        let target = (endpoint_key.clone(), files);
        match under_way.iter().find(|(known, _)| *known == target) {
            Some((_, proof)) => proof.clone(),
            None => {
                let proof = start(app.native.clone(), Arc::clone(endpoint), target.clone());
                under_way.push((target, proof.clone()));
                proof
            }
        }
    };
    let outcome = match tokio::time::timeout_at(deadline, proof.wait_for(Option::is_some)).await {
        Ok(Ok(outcome)) => outcome.clone().unwrap_or(Err("proof_cancelled")),
        Ok(Err(_)) => Err("proof_cancelled"),
        Err(_) => Err("proof_timeout"),
    };
    outcome
}

/// Of two files that could be this daemon's, the one holding its proof, whatever their order.
/// Without the route to prove either, `usual`.
pub(super) async fn of_two(
    app: &crate::App,
    endpoint: &Arc<Endpoint>,
    endpoint_key: &EndpointKey,
    usual: Candidate,
    named: Candidate,
    deadline: Instant,
) -> Result<Candidate, &'static str> {
    let files = [&usual, &named].map(|file| (file.path.clone(), file.file_id.clone())).to_vec();
    match holder(app, endpoint, endpoint_key, files, deadline).await {
        Ok(path) if path == named.path => Ok(named),
        Ok(_) | Err(NO_ROUTE) => Ok(usual),
        Err(cause) => Err(cause),
    }
}

/// Runs one proof apart from the requests that wait for it, until its daemon goes away or [`PROOF_LIMIT`].
fn start(native: Native, daemon: Arc<Endpoint>, target: Target) -> watch::Receiver<Option<Outcome>> {
    let (done, proof) = watch::channel(None);
    tokio::spawn(async move {
        let (endpoint_key, files) = target;
        let outcome = tokio::select! {
            biased;
            _ = native.wait_retired(&daemon) => Err("proof_cancelled"),
            outcome = tokio::time::timeout(PROOF_LIMIT, prove(&native, &daemon, &files)) => {
                outcome.unwrap_or(Err("proof_expired"))
            }
        };
        {
            let mut cache = binding_cache().lock().unwrap_or_else(|e| e.into_inner());
            match &outcome {
                Ok(path) => {
                    if let Some((path, file_id)) = files.into_iter().find(|(file, _)| file == path) {
                        cache.insert(endpoint_key, path, file_id);
                    }
                }
                Err(cause) if *cause == NO_ROUTE => cache.set_lacks_proof_route(endpoint_key),
                Err(_) => {}
            }
        }
        let _ = done.send(Some(outcome));
    });
    proof
}

/// Accepts a file only when it holds the value just written, at the revision OpenCode gave it.
async fn prove(native: &Native, daemon: &Arc<Endpoint>, files: &Files) -> Outcome {
    let mut overtaken = false;
    loop {
        let value = uuid::Uuid::new_v4().to_string();
        let revision = write(native, daemon, KEY, &value).await?;
        let (mut newer, mut failed) = (false, None);
        for (path, file_id) in files {
            match read(native, daemon, path, file_id).await {
                Ok(Some((Some(found), at))) if at == revision && found == value => return Ok(path.clone()),
                Ok(Some((_, at))) => newer |= at > revision,
                Ok(None) => {}
                Err(cause) => failed = failed.or(Some(cause)),
            }
        }
        // Written after ours: another server proving on this daemon at the same moment.
        if !(newer && !std::mem::replace(&mut overtaken, true)) {
            return Err(failed.unwrap_or("database_not_proven"));
        }
    }
}

/// The proof's row in this file.
async fn read(
    native: &Native,
    daemon: &Arc<Endpoint>,
    path: &Path,
    file_id: &FileIdentity,
) -> Result<Option<(Option<String>, i64)>, &'static str> {
    let (connection, endpoint) = (native.clone(), Arc::clone(daemon));
    let (file, id) = (path.to_path_buf(), file_id.clone());
    let cancel = CancellationToken::new();
    let interrupt = Arc::default();
    // A dropped proof stops its read.
    let _guard = InterruptGuard { cancel: cancel.clone(), handle: Arc::clone(&interrupt) };
    tokio::task::spawn_blocking(move || {
        in_snapshot(&connection, &endpoint, &file, &id, &cancel, &interrupt, |conn| Ok(stored(conn, KEY)))
    })
    .await
    .map_err(|_| "proof_join")?
    .map_err(|error| match error {
        BlockingError::Fallback(cause) => cause,
        BlockingError::Cancelled => "proof_cancelled",
    })
}
/// Has the daemon store `value` under `key` in its database, and returns the revision it gave it.
pub(super) async fn write(native: &Native, endpoint: &Endpoint, key: &str, value: &str) -> Result<i64, &'static str> {
    const FAILED: &str = "proof_write_failed";
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|()| FAILED)?.clear().extend(["api", "experimental", "space", "write"]);
    let response = native
        .client_for(endpoint)
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .json(&json!({ "changes": [{ "space": SPACE, "key": key, "value": value }] }))
        .send()
        .await
        .map_err(|_| FAILED)?;
    if matches!(response.status().as_u16(), 404 | 405) {
        return Err(NO_ROUTE);
    }
    if !response.status().is_success() {
        return Err(FAILED);
    }
    let reply: Value = response.json().await.map_err(|_| FAILED)?;
    reply["spaces"][0]["revision"].as_i64().ok_or(FAILED)
}

fn stored(conn: &rusqlite::Connection, key: &str) -> Option<(Option<String>, i64)> {
    conn.query_row(
        r#"SELECT "value", "revision" FROM "space" WHERE "space" = ?1 AND "key" = ?2"#,
        [SPACE, key],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .ok()
}

/// Whether a later [`write`] of `key` replaced the value stored at `revision`.
pub(super) fn replaced(conn: &rusqlite::Connection, key: &str, revision: i64) -> bool {
    stored(conn, key).is_some_and(|(_, at)| at > revision)
}

/// Whether `conn` holds what [`write`] had stored.
pub(super) fn holds(conn: &rusqlite::Connection, key: &str, value: &str, revision: i64) -> bool {
    stored(conn, key).is_some_and(|(found, at)| at == revision && found.as_deref() == Some(value))
}
