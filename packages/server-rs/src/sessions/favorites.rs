//! Session favorites per workspace persisted in `state.yaml` under the `sessionFavorites` owner,
//! shared bidirectionally with the TypeScript server and pruned when the daemon deletes a session.
mod store;
#[cfg(test)]
mod tests;

use crate::{App, Shared, Workspace, auth::Principal, settings::Failure};
use axum::{
    Extension, Json,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::atomic::Ordering::Relaxed, time::Duration};
use store::{MAX_FAVORITES, Snapshot, id_ok, key, patch_favorites, read, store_protects};

async fn belonging(app: &App, session: &Value, workspace: &Workspace) -> bool {
    if session["location"].get("workspaceID").is_some() {
        return false;
    }
    let Some(directory) = session["location"]["directory"].as_str() else {
        return false;
    };
    matches!(crate::worktrees::conversation_proof(app, workspace, directory).await, Ok(Some(_)))
}
fn display(app: &App, state: &Snapshot, key: &str, cached: bool) -> Response {
    let records: BTreeMap<_, [String; 0]> =
        state.get(key).into_iter().flat_map(|rows| rows.keys().map(|id| (id, []))).collect();
    let out = Json(json!({"records":records,"source":app.favorite_source,"revision":state.revision}));
    if cached { ([(header::CACHE_CONTROL, "no-store")], out).into_response() } else { out.into_response() }
}

#[derive(Deserialize)]
pub struct ReadQuery {
    reconcile: Option<String>,
}
pub async fn list(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    Query(query): Query<ReadQuery>,
) -> Result<Response, Status> {
    let workspace = app.workspace(&id).map_err(|_| Status::NOT_FOUND)?;
    let key = key(&workspace);
    let mut store = read(&app)?;
    let response = display(&app, &store, &key, true);
    if query.reconcile.as_deref() == Some("1")
        && let Some(targets) = store.records.remove(&key).filter(|x| !x.is_empty())
        && let Some(endpoint) = app.native.endpoint()
        && let Ok(permit) = app.favorite_scan.clone().try_acquire_owned()
    {
        let revision = store.revision;
        tokio::spawn(async move {
            let _permit = permit;
            let mut deletions = serde_json::Map::new();
            let scan = async {
                for session in targets.keys() {
                    if app.workspace(&id).is_err() || !app.native.current(&endpoint) {
                        break;
                    }
                    if crate::opencode::session_record_with_timeout_at(&app, &endpoint, session, Duration::from_secs(4))
                        .await
                        .is_err_and(|(status, _)| status == Status::NOT_FOUND)
                    {
                        deletions.insert(session.clone(), Value::Null);
                    }
                }
            };
            tokio::select! {
                _=principal.0.cancelled()=>return,
                _=tokio::time::timeout(Duration::from_secs(6),scan)=>{}
            }
            if deletions.is_empty() {
                return;
            }
            let _ = patch_favorites(&app, json!({ &key: deletions }), |current| {
                if principal.0.is_cancelled()
                    || app.workspace(&id).is_err()
                    || !app.native.current(&endpoint)
                    || app.favorite_revision.load(Relaxed) != revision
                    || current.get(&key) != Some(&targets)
                {
                    return Err(Failure::Conflict);
                }
                Ok(())
            });
        });
    }
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    favorite: bool,
}
pub async fn update(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, target)): Path<(String, String)>,
    input: Result<Json<Input>, JsonRejection>,
) -> Result<Response, Status> {
    let Json(input) = input.map_err(|_| Status::BAD_REQUEST)?;
    if !id_ok(&target) {
        return Err(Status::BAD_REQUEST);
    }
    let workspace = app.workspace(&id).map_err(|_| Status::NOT_FOUND)?;
    let key = key(&workspace);
    let operation = async {
        // Ensure `state.yaml` is readable and any one-time legacy import has settled first.
        let store = read(&app)?;
        if input.favorite {
            let mut cleanup_guards = vec![app.session_cleanup.enter_mutation(&target).ok_or(Status::CONFLICT)?];
            let session = crate::opencode::session_record(&app, &target).await.map_err(|(status, _)| status)?;
            if session["id"] != target || !belonging(&app, &session, &workspace).await {
                return Err(Status::FORBIDDEN);
            }
            let mut parents = Vec::new();
            let mut parent = session["parentID"].as_str().map(str::to_owned);
            while let Some(current) = parent {
                if !id_ok(&current) || current == target || parents.contains(&current) || parents.len() == 64 {
                    return Err(Status::CONFLICT);
                }
                cleanup_guards.push(app.session_cleanup.enter_mutation(&current).ok_or(Status::CONFLICT)?);
                let record = crate::opencode::session_record(&app, &current).await.map_err(|(status, _)| status)?;
                if record["id"] != current {
                    return Err(Status::CONFLICT);
                }
                parent = record["parentID"].as_str().map(str::to_owned);
                parents.push(current);
            }
            let latest = crate::opencode::session_record(&app, &target).await.map_err(|(status, _)| status)?;
            if app.workspace(&id).is_err()
                || latest["id"] != target
                || latest["location"]["directory"] != session["location"]["directory"]
                || !belonging(&app, &latest, &workspace).await
                || latest["parentID"] != session["parentID"]
            {
                return Err(Status::CONFLICT);
            }
            let patch = json!({ &key: { &target: parents } });
            let saved = patch_favorites(&app, patch, |current| {
                let count = current.get(&key).map_or(0, BTreeMap::len);
                let exists = current.get(&key).is_some_and(|entries| entries.contains_key(&target));
                if !exists && count >= MAX_FAVORITES { Err(Failure::Conflict) } else { Ok(()) }
            })?;
            drop(cleanup_guards);
            Ok(display(&app, &saved, &key, false))
        } else if store.get(&key).is_some_and(|entries| entries.contains_key(&target)) {
            let saved = patch_favorites(&app, json!({ &key: { &target: Value::Null } }), |_| Ok(()))?;
            Ok(display(&app, &saved, &key, false))
        } else {
            Ok(display(&app, &store, &key, false))
        }
    };
    tokio::select! {
        _=principal.0.cancelled()=>Err(Status::UNAUTHORIZED),
        output=tokio::time::timeout(Duration::from_secs(8),operation)=>output.unwrap_or(Err(Status::SERVICE_UNAVAILABLE)),
    }
}

pub fn is_protected(app: &App, session_id: &str) -> bool {
    let Ok(state) = read(app) else { return true };
    store_protects(&state, session_id)
}

pub fn deleted(app: &App, event: &Value) {
    if event["type"] != "session.deleted" {
        return;
    }
    let Some(target) = event["data"]["sessionID"].as_str().filter(|s| id_ok(s)) else { return };
    let Ok(state) = read(app) else { return };
    let mut patch = serde_json::Map::new();
    for (scope, entries) in state.iter() {
        let mut removed = serde_json::Map::new();
        for (id, parents) in entries {
            if id == target || parents.iter().any(|parent| parent == target) {
                removed.insert(id.clone(), Value::Null);
            }
        }
        if !removed.is_empty() {
            patch.insert(scope.clone(), Value::Object(removed));
        }
    }
    if !patch.is_empty() {
        let _ = patch_favorites(app, Value::Object(patch), |_| Ok(()));
    }
}
