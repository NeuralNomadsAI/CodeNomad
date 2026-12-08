use super::{
    Catalogue, Tree, announce, blocking_invalidation, catalogue, conflict, native, native_at_deadline, native_error,
    native_get, physical, row_id, topology,
};
use crate::worktrees::fence;
use crate::{App, Error, Shared, Workspace, error, opencode::proxy};
use axum::{
    Extension, Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};

pub async fn sessions(app: &App, project: &str) -> Result<Vec<Value>, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| native_error())?;
    sessions_at(app, &endpoint, project, deadline).await
}

pub(super) async fn sessions_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    project: &str,
    deadline: tokio::time::Instant,
) -> Result<Vec<Value>, Error> {
    let mut result = Vec::new();
    let mut cursor = None::<String>;
    let mut seen = HashSet::new();
    let mut cursors = HashSet::new();
    // Same bounds as the TS evacuation inventory (10 000 pages, 1 000 000 sessions).
    for _ in 0..10_000 {
        let first = [("project", project), ("limit", "100"), ("order", "asc")];
        let next = [("cursor", cursor.as_deref().unwrap_or_default())];
        let query = if cursor.is_some() { &next[..] } else { &first[..] };
        let page =
            native_at_deadline(app, endpoint, Method::GET, "/api/session", query, None, 2 * 1024 * 1024, deadline)
                .await?;
        let rows = page["data"].as_array().filter(|r| r.len() <= 100).ok_or_else(|| native_error())?;
        for row in rows {
            let id = row["id"].as_str().filter(|s| crate::opencode::valid_id(s)).ok_or_else(|| native_error())?;
            if row["projectID"] != project || !seen.insert(id.to_owned()) || !row["location"]["directory"].is_string() {
                return Err(native_error());
            }
            if result.len() >= 1_000_000 {
                return Err(conflict("Session inventory exceeds the placement limit"));
            }
            result.push(row.clone());
        }
        let page_cursor = page["cursor"].as_object().ok_or_else(|| native_error())?;
        cursor = match page_cursor.get("next") {
            None | Some(Value::Null) => return Ok(result),
            Some(Value::String(s))
                if !rows.is_empty() && !s.is_empty() && s.len() <= 8192 && cursors.insert(s.clone()) =>
            {
                Some(s.clone())
            }
            _ => return Err(native_error()),
        };
    }
    Err(conflict("Session inventory exceeds the placement limit"))
}

pub(super) fn directory(row: &Value) -> Result<&str, Error> {
    row["location"]["directory"]
        .as_str()
        .filter(|_| row["location"].get("workspaceID").is_none())
        .ok_or_else(|| native_error())
}

pub fn family(rows: &[Value], session: &str) -> Result<(String, Vec<Value>), Error> {
    let lookup: HashMap<_, _> = rows.iter().filter_map(|r| Some((r["id"].as_str()?, r))).collect();
    let parents = |mut id: String| {
        let mut visited = HashSet::new();
        for depth in 0..64 {
            if !visited.insert(id.clone()) {
                return Err(conflict("Session family contains a cycle"));
            }
            let row = lookup.get(id.as_str()).ok_or_else(|| conflict("Session family is incomplete"))?;
            let Some(parent) = row["parentID"].as_str() else { return Ok((id, depth)) };
            id = parent.into();
        }
        Err(conflict("Session family exceeds the placement limit"))
    };
    if !lookup.contains_key(session) {
        return Err(error(Status::NOT_FOUND, "Session not found in project"));
    }
    let (root, _) = parents(session.to_owned())?;
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for row in rows {
        if let Some(parent) = row["parentID"].as_str() {
            children.entry(parent).or_default().push(row);
        }
    }
    let root_row = lookup.get(root.as_str()).ok_or_else(native_error)?;
    let mut next = std::collections::VecDeque::from([(*root_row, 0)]);
    let mut members = Vec::new();
    while let Some((row, depth)) = next.pop_front() {
        if depth == 64 {
            return Err(conflict("Session family exceeds the placement limit"));
        }
        if let Some(children) = children.remove(row_id(row)?) {
            next.extend(children.into_iter().map(|child| (child, depth + 1)));
        }
        members.push(row.clone());
    }
    Ok((root, members))
}

pub(super) async fn inactive<T: std::borrow::Borrow<Value>>(app: &App, members: &[T]) -> Result<(), Error> {
    let active = native_get(app, "/api/session/active", 256 * 1024).await?;
    let active = active["data"].as_object().ok_or_else(|| native_error())?;
    if members.iter().any(|row| row.borrow()["id"].as_str().is_some_and(|id| active.contains_key(id))) {
        return Err(conflict("Active sessions block this operation"));
    }
    Ok(())
}

pub(super) async fn native_move(app: &App, id: &str, where_to: &str) -> Result<(), Error> {
    let body = Some(json!({"directory": where_to}));
    let _placement_guard = app.begin_session_placement_mutation(Some(id));
    native(app, Method::POST, &format!("/api/session/{id}/move"), &[], body, 16384).await.map(drop)
}

/// OpenCode 2.4.2+ cascades `Session.move` to same-location descendants (`project-session-families.ts`).
/// Partition a family into same-location subtrees rooted at each member whose parent is absent or
/// sits at a different directory, preserving `members` ancestry order inside every group.
pub(super) fn same_location_groups<'a>(members: &'a [Value]) -> Result<Vec<(&'a Value, Vec<&'a Value>)>, Error> {
    let mut by_id = HashMap::with_capacity(members.len());
    for member in members {
        by_id.insert(row_id(member)?, directory(member)?);
    }
    let mut groups = Vec::new();
    for root in members {
        let root_dir = directory(root)?;
        let parent_same_dir = root["parentID"]
            .as_str()
            .and_then(|parent| by_id.get(parent).copied())
            .is_some_and(|parent_dir| parent_dir == root_dir);
        if parent_same_dir {
            continue;
        }
        let mut covered = HashSet::from([row_id(root)?]);
        loop {
            let mut grew = false;
            for member in members {
                let id = row_id(member)?;
                if !covered.contains(id)
                    && directory(member)? == root_dir
                    && member["parentID"].as_str().is_some_and(|parent| covered.contains(parent))
                {
                    covered.insert(id);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        let group =
            members.iter().filter(|member| row_id(member).ok().is_some_and(|id| covered.contains(id))).collect();
        groups.push((root, group));
    }
    Ok(groups)
}

pub(super) enum MoveOutcome {
    Moved(String, Vec<Value>),
    Retry,
}

fn family_signature(members: &[Value]) -> Result<Vec<(String, Option<String>, String)>, Error> {
    let mut sig = members
        .iter()
        .map(|row| {
            Ok((row_id(row)?.to_owned(), row["parentID"].as_str().map(str::to_owned), directory(row)?.to_owned()))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    sig.sort();
    Ok(sig)
}

pub(super) async fn move_members(
    app: &App,
    w: &Workspace,
    cat: &Catalogue,
    evacuating: Option<&Tree>,
    requested_session: Option<&str>,
    members: &[Value],
    target: &Tree,
    principal: &crate::auth::Principal,
) -> Result<MoveOutcome, Error> {
    let keys = members.iter().map(|row| row_id(row).map(fence::session)).collect::<Result<Vec<_>, _>>()?;
    let _placing = fence::try_block(&keys).ok_or_else(|| conflict("A session request is in progress"))?;
    inactive(app, members).await?;
    let (verified_root, active_members) = if evacuating.is_none() {
        let expected = family_signature(members)?;
        let fresh_rows = sessions(app, &cat.project).await?;
        let anchor = requested_session.unwrap_or(row_id(&members[0])?);
        let (fresh_root, fresh_members) = family(&fresh_rows, anchor)?;
        if family_signature(&fresh_members)? != expected {
            return Ok(MoveOutcome::Retry);
        }
        (fresh_root, fresh_members)
    } else {
        (row_id(&members[0])?.to_owned(), members.to_vec())
    };
    for member in &active_members {
        let from = directory(member)?;
        if member_owner(cat, evacuating, from).is_none() {
            return Err(conflict("Session worktree is not owned"));
        }
        proxy::verify_mutation(app, row_id(member)?, from, member).await?;
    }
    let checked = catalogue(app, w, false).await?;
    if checked.get(&target.slug)? != target {
        return Err(conflict("Worktree changed before the session move"));
    }
    let groups = same_location_groups(&active_members)?;
    let _family_placement_guards: Vec<_> = active_members
        .iter()
        .filter_map(|row| row_id(row).ok())
        .map(|sid| app.begin_session_placement_mutation(Some(sid)))
        .collect();
    let mut attempted = false;
    let mut invalidation = None;
    let operation = async {
        for (root, group) in &groups {
            inactive(app, group).await?;
            principal.live()?;
            if !crate::sessions::permission_mode::workspace_current(app, w) {
                return Err(conflict("Workspace changed"));
            }
            if directory(root)? == target.service {
                continue;
            }
            invalidation.get_or_insert_with(|| blocking_invalidation(app));
            attempted = true;
            native_move(app, row_id(root)?, &target.service).await?;
            for member in group {
                let id = row_id(member)?;
                let now = crate::opencode::session_record(app, id).await?;
                if now["projectID"] != cat.project || directory(&now)? != target.service {
                    return Err(conflict("Session move could not be verified"));
                }
            }
        }
        let current = sessions(app, &cat.project).await?;
        let anchor = requested_session.unwrap_or(row_id(&active_members[0])?);
        let (now_root, now) = family(&current, anchor)?;
        let now_ids: HashSet<&str> = now.iter().filter_map(|row| row["id"].as_str()).collect();
        if now_root != verified_root
            || now.len() != active_members.len()
            || !active_members.iter().all(|member| member["id"].as_str().is_some_and(|id| now_ids.contains(id)))
            || now.iter().any(|r| directory(r).ok() != Some(target.service.as_str()))
        {
            return Err(conflict("Session family changed during the move"));
        }
        Ok(())
    }
    .await;
    if let Err(e) = operation {
        if attempted {
            // Restore in ancestry order (parent before child) so each restored ancestor is never
            // disturbed by later child moves, and any same-location descendant cascaded by an
            // ancestor is either already restored or repaired cleanly on its own turn.
            let mut allowed_from = HashSet::from([target.service.as_str()]);
            for member in &active_members {
                let id = row_id(member)?;
                let old = directory(member)?;
                let now = crate::opencode::session_record(app, id).await?;
                let current_dir = directory(&now)?;
                if current_dir == old {
                    continue;
                }
                let verified = catalogue(app, w, false).await?;
                let verified_evac = evacuating.and_then(|t| verified.get(&t.slug).ok().filter(|v| *v == t));
                let original_owner = member_owner(cat, evacuating, old);
                let verified_owner = member_owner(&verified, verified_evac, old);
                if now["projectID"] != cat.project
                    || !allowed_from.contains(current_dir)
                    || verified_owner.is_none()
                    || verified_owner != original_owner
                {
                    return Err(conflict("Session move requires manual recovery"));
                }
                native_move(app, id, old).await?;
                allowed_from.insert(old);
                if directory(&crate::opencode::session_record(app, id).await?)? != old {
                    return Err(conflict("Session rollback could not be verified"));
                }
            }
        }
        return Err(e);
    }
    if let Some(guard) = invalidation {
        guard.disarm();
    }
    Ok(MoveOutcome::Moved(verified_root, active_members))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Move {
    pub(super) worktree_slug: String,
}

pub async fn place(
    State(app): State<Shared>,
    Route((id, session)): Route<(String, String)>,
    Extension(principal): Extension<crate::auth::Principal>,
    Json(input): Json<Move>,
) -> Result<Json<Value>, Error> {
    // Keep the verification/rollback obligation if the HTTP observer goes
    // away after dispatch. Revocation still blocks the next native move.
    tokio::spawn(place_owned(app, id, session, input, principal, None)).await.map_err(|_| native_error())?
}

pub(super) async fn place_owned(
    app: Shared,
    id: String,
    session: String,
    input: Move,
    principal: crate::auth::Principal,
    expected: Option<(String, String, String)>,
) -> Result<Json<Value>, Error> {
    let (w, _guard) = topology(&app, &id, Status::CONFLICT).await?;
    principal.live()?;
    let cat = catalogue(&app, &w, true).await?;
    let target = cat.get(input.worktree_slug.trim())?;
    if let Some((branch, revision, _)) = &expected
        && (target.branch.as_ref() != Some(branch) || target.head.as_ref() != Some(revision))
    {
        return Err(conflict("The work item checkout changed"));
    }
    for _ in 0..3 {
        let (_, members) = family(&sessions(&app, &cat.project).await?, &session)?;
        if let Some((_, _, from)) = &expected
            && members.iter().find(|row| row["id"] == session).map(directory).transpose()? != Some(from.as_str())
        {
            return Err(conflict("The displayed conversation moved"));
        }
        let mut paths = vec![fence::identity(target.registered())];
        for member in &members {
            let tree = owner(&cat, directory(member)?).ok_or_else(|| conflict("Session worktree is not owned"))?;
            paths.push(fence::identity(tree.registered()));
        }
        let _admitted = fence::enter(&paths).ok_or_else(|| conflict("A session worktree is being removed"))?;
        if let MoveOutcome::Moved(root, moved_members) =
            move_members(&app, &w, &cat, None, Some(&session), &members, target, &principal).await?
        {
            announce(&app, &w);
            let ids: Vec<_> = moved_members.iter().map(|m| &m["id"]).collect();
            return Ok(Json(json!({"rootSessionId": root, "sessionIds": ids, "worktreeSlug": target.slug})));
        }
    }
    Err(conflict("Session family changed before the session move"))
}

pub(super) fn within(target: &Tree, candidate: &str) -> bool {
    let path = Path::new(candidate);
    path.starts_with(target.registered()) || dunce::canonicalize(path).is_ok_and(|p| p.starts_with(target.registered()))
}

pub(super) fn owner<'a>(cat: &'a Catalogue, dir: &str) -> Option<&'a Tree> {
    if let Some(exact) = cat.by_directory(dir) {
        return Some(exact);
    }
    let resolved = physical(dir)?;
    cat.trees.iter().filter(|tree| tree.contains_live(&resolved)).max_by_key(|tree| tree.path.as_os_str().len())
}

pub(super) fn member_owner<'a>(cat: &'a Catalogue, evacuating: Option<&'a Tree>, dir: &str) -> Option<&'a Tree> {
    owner(cat, dir).or_else(|| evacuating.filter(|tree| within(tree, dir)))
}
