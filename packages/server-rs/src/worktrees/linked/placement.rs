use super::{
    Catalogue, Tree, announce, blocking_invalidation, conflict, native_at, native_at_deadline, native_error,
    native_get, physical_git, row_id, topology,
};
use crate::worktrees::{fence, inventory};
use crate::{App, Error, Shared, Workspace, error, opencode_wire};
use axum::{
    Extension, Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub async fn sessions(app: &App, project: &str) -> Result<Vec<Value>, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| native_error())?;
    sessions_at(app, &endpoint, project, deadline).await
}

pub(super) async fn sessions_at(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    project: &str,
    deadline: tokio::time::Instant,
) -> Result<Vec<Value>, Error> {
    session_pages(app, endpoint, project, None, deadline).await
}

async fn session_pages(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    project: &str,
    parent: Option<&str>,
    deadline: tokio::time::Instant,
) -> Result<Vec<Value>, Error> {
    let mut result = Vec::new();
    let mut cursor = None::<String>;
    let mut seen = HashSet::new();
    let mut cursors = HashSet::new();
    let mut first = vec![("project", project), ("limit", "100"), ("order", "asc")];
    if let Some(parent) = parent {
        first.push(("parentID", parent));
    }
    // Same bounds as the TS evacuation inventory (10 000 pages, 1 000 000 sessions).
    for _ in 0..10_000 {
        let next = [("cursor", cursor.as_deref().unwrap_or_default())];
        let query = if cursor.is_some() { &next[..] } else { &first[..] };
        let page =
            native_at_deadline(app, endpoint, Method::GET, "/api/session", query, None, 2 * 1024 * 1024, deadline)
                .await?;
        let rows = page["data"].as_array().filter(|r| r.len() <= 100).ok_or_else(|| native_error())?;
        for row in rows {
            let id = row["id"].as_str().filter(|s| opencode_wire::valid_id(s)).ok_or_else(|| native_error())?;
            if row["projectID"] != project
                || !seen.insert(id.to_owned())
                || !row["location"]["directory"].is_string()
                || parent.is_some_and(|parent| row["parentID"] != parent)
            {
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

pub(crate) fn directory(row: &Value) -> Result<&str, Error> {
    row["location"]["directory"]
        .as_str()
        .filter(|_| row["location"].get("workspaceID").is_none())
        .ok_or_else(|| native_error())
}

pub(super) struct FamilyIndex<'a> {
    lookup: HashMap<&'a str, &'a Value>,
    children: HashMap<&'a str, Vec<&'a Value>>,
}

impl<'a> FamilyIndex<'a> {
    pub(super) fn new(rows: &'a [Value]) -> Self {
        let mut lookup = HashMap::with_capacity(rows.len());
        let mut children: HashMap<&'a str, Vec<&'a Value>> = HashMap::new();
        for row in rows {
            if let Some(id) = row["id"].as_str() {
                lookup.insert(id, row);
            }
            if let Some(parent) = row["parentID"].as_str() {
                children.entry(parent).or_default().push(row);
            }
        }
        Self { lookup, children }
    }

    pub(super) fn root_of(&self, session: &str) -> Result<String, Error> {
        if !self.lookup.contains_key(session) {
            return Err(error(Status::NOT_FOUND, "Session not found in project"));
        }
        let mut id = session;
        let mut visited = HashSet::new();
        for _ in 0..64 {
            if !visited.insert(id) {
                return Err(conflict("Session family contains a cycle"));
            }
            let row = self.lookup.get(id).ok_or_else(|| conflict("Session family is incomplete"))?;
            let Some(parent) = row["parentID"].as_str() else { return Ok(id.to_owned()) };
            id = parent;
        }
        Err(conflict("Session family exceeds the placement limit"))
    }

    pub(super) fn collect_from_root(&self, root: &str) -> Result<Vec<Value>, Error> {
        let root_row = self.lookup.get(root).ok_or_else(native_error)?;
        let mut next = std::collections::VecDeque::from([(*root_row, 0)]);
        let mut seen = HashSet::from([root]);
        let mut members = Vec::new();
        while let Some((row, depth)) = next.pop_front() {
            if depth == 64 {
                return Err(conflict("Session family exceeds the placement limit"));
            }
            if let Some(kids) = self.children.get(row_id(row)?) {
                for &child in kids {
                    let cid = row_id(child)?;
                    if seen.insert(cid) {
                        next.push_back((child, depth + 1));
                    }
                }
            }
            members.push(row.clone());
        }
        Ok(members)
    }
}

pub fn family(rows: &[Value], session: &str) -> Result<(String, Vec<Value>), Error> {
    let index = FamilyIndex::new(rows);
    let root = index.root_of(session)?;
    let members = index.collect_from_root(&root)?;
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

pub(super) async fn native_move(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    id: &str,
    where_to: &str,
) -> Result<(), Error> {
    let body = Some(json!({"directory": where_to}));
    let _placement_guard = app.begin_session_placement_mutation(Some(id));
    native_at(app, endpoint, Method::POST, &format!("/api/session/{id}/move"), &[], body, 16384).await?;
    app.native.current(endpoint).then_some(()).ok_or_else(native_error)
}

/// OpenCode 2.4.2+ cascades `Session.move` to same-location descendants (`project-session-families.ts`).
/// Partition a family into same-location subtrees rooted at each member whose parent is absent or
/// sits at a different directory, preserving `members` ancestry order inside every group.
pub(super) fn same_location_groups<'a>(members: &'a [Value]) -> Result<Vec<(&'a Value, Vec<&'a Value>)>, Error> {
    let mut by_id = HashMap::with_capacity(members.len());
    let mut children: HashMap<&'a str, Vec<(usize, &'a str, &'a str)>> = HashMap::new();
    for (idx, member) in members.iter().enumerate() {
        let id = row_id(member)?;
        let dir = directory(member)?;
        by_id.insert(id, dir);
        if let Some(parent) = member["parentID"].as_str() {
            children.entry(parent).or_default().push((idx, id, dir));
        }
    }
    let mut groups = Vec::new();
    for (root_idx, root) in members.iter().enumerate() {
        let root_id = row_id(root)?;
        let root_dir = directory(root)?;
        let parent_same_dir = root["parentID"]
            .as_str()
            .and_then(|parent| by_id.get(parent).copied())
            .is_some_and(|parent_dir| parent_dir == root_dir);
        if parent_same_dir {
            continue;
        }
        let mut indices = vec![root_idx];
        let mut stack = vec![root_id];
        let mut covered = HashSet::from([root_id]);
        while let Some(current) = stack.pop() {
            if let Some(kids) = children.get(current) {
                for &(kid_idx, kid_id, kid_dir) in kids {
                    if kid_dir == root_dir && covered.insert(kid_id) {
                        indices.push(kid_idx);
                        stack.push(kid_id);
                    }
                }
            }
        }
        indices.sort_unstable();
        let group = indices.into_iter().map(|i| &members[i]).collect();
        groups.push((root, group));
    }
    Ok(groups)
}

pub(super) enum MoveOutcome {
    Moved(String, Vec<Value>),
    Retry,
}

#[derive(Clone, Copy)]
enum PlacementCheck<'a> {
    Original,
    PendingGroup(&'a str),
    Placed(&'a str),
}

/// Recheck the known family's exact edges, including previously childless members.
/// A point read alone cannot detect an extra descendant that a native move would cascade.
async fn family_matches<T: std::borrow::Borrow<Value>>(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    project: &str,
    members: &[T],
    check: PlacementCheck<'_>,
) -> Result<bool, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    if !app.native.current(endpoint) {
        return Err(native_error());
    }
    let mut children = HashMap::<&str, HashMap<&str, &Value>>::new();
    for row in members.iter().skip(1) {
        let row = row.borrow();
        let parent = row["parentID"].as_str().ok_or_else(native_error)?;
        children.entry(parent).or_default().insert(row_id(row)?, row);
    }
    let matches = |expected: &Value, current: &Value| -> Result<bool, Error> {
        let id = row_id(expected)?;
        let original = directory(expected)?;
        let expected_directory = match check {
            PlacementCheck::Placed(target) => target,
            _ => original,
        };
        if current["id"] != id
            || current["projectID"] != project
            || current["parentID"] != expected["parentID"]
            || directory(current)? != expected_directory
        {
            return Ok(false);
        }
        opencode_wire::check_ordinary_session(id, original, None, expected)?;
        opencode_wire::check_ordinary_session(id, expected_directory, None, current)?;
        Ok(true)
    };
    let root = members[0].borrow();
    let live_root = opencode_wire::session_record_with_timeout_at(
        app.native.client_for(endpoint),
        endpoint,
        row_id(root)?,
        Duration::from_secs(15),
    )
    .await?;
    if !matches(root, &live_root)? {
        return Ok(false);
    }
    for batch in members.chunks(8) {
        let mut pending = FuturesUnordered::new();
        for member in batch {
            let id = row_id(member.borrow())?;
            let expected = children.get(id);
            pending.push(async move {
                let mut actual = session_pages(app, endpoint, project, Some(id), deadline).await?;
                if let PlacementCheck::PendingGroup(source) = check {
                    // Only children still at the group's source participate in the native cascade.
                    actual.retain(|row| row["location"]["directory"] == source);
                }
                let Some(by_id) = expected else { return Ok(actual.is_empty()) };
                if actual.len() != by_id.len() {
                    return Ok(false);
                }
                for row in &actual {
                    let Some(expected) = by_id.get(row_id(row)?) else { return Ok(false) };
                    if !matches(expected, row)? {
                        return Ok(false);
                    }
                }
                Ok::<_, Error>(true)
            });
        }
        while let Some(verified) = pending.next().await {
            if !verified? {
                return Ok(false);
            }
        }
    }
    app.native.current(endpoint).then_some(true).ok_or_else(native_error)
}

/// Identify the live same-location cascade, refusing any child outside the admitted family.
pub(super) async fn rollback_cascade<T: std::borrow::Borrow<Value>>(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    project: &str,
    members: &[T],
    root: &str,
    dir: &str,
) -> Result<Option<HashSet<String>>, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let known: HashSet<&str> = members.iter().map(|m| row_id(m.borrow())).collect::<Result<_, _>>()?;
    let mut children = HashMap::new();
    for batch in members.chunks(8) {
        let mut pending = FuturesUnordered::new();
        for member in batch {
            let id = row_id(member.borrow())?;
            pending.push(async move {
                let actual = session_pages(app, endpoint, project, Some(id), deadline).await?;
                Ok::<_, Error>((id, actual))
            });
        }
        while let Some(result) = pending.next().await {
            let (id, actual) = result?;
            for row in &actual {
                if directory(row)? == dir {
                    let child = row_id(row)?;
                    if !known.contains(child) {
                        return Ok(None);
                    }
                    children.entry(id).or_insert_with(Vec::new).push(child.to_owned());
                }
            }
        }
    }
    let mut cascade = HashSet::new();
    let mut stack = vec![root.to_owned()];
    while let Some(id) = stack.pop() {
        if let Some(descendants) = children.remove(id.as_str()) {
            stack.extend(descendants);
        }
        cascade.insert(id);
    }
    // Child listings cannot confirm that the session we are about to move is still at the source.
    let current = tokio::time::timeout_at(
        deadline,
        opencode_wire::session_record_at(app.native.client_for(endpoint), endpoint, root),
    )
    .await
    .map_err(|_| native_error())??;
    Ok((current["id"] == root && current["projectID"] == project && directory(&current)? == dir).then_some(cascade))
}

pub(super) async fn move_members(
    app: &App,
    endpoint: &std::sync::Arc<opencode_wire::Endpoint>,
    w: &Workspace,
    cat: &Catalogue,
    evacuating: Option<&Tree>,
    members: &[Value],
    target: &Tree,
    pin_target_revision: bool,
    principal: &crate::auth::Principal,
    dispatch: &mut Option<oneshot::Sender<()>>,
) -> Result<MoveOutcome, Error> {
    let keys = members.iter().map(|row| row_id(row).map(fence::session)).collect::<Result<Vec<_>, _>>()?;
    let _placing = fence::try_block(&keys).ok_or_else(|| conflict("A session request is in progress"))?;
    let verified_root = row_id(&members[0])?;
    let original_owners = members
        .iter()
        .map(|member| {
            let directory = directory(member)?;
            member_owner(cat, evacuating, directory).ok_or_else(|| conflict("Session worktree is not owned"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if evacuating.is_some() {
        for member in members {
            let live_endpoint = app.native.endpoint().ok_or_else(opencode_wire::upstream_error)?;
            opencode_wire::verify_ordinary_session_at(
                app.native.client_for(&live_endpoint),
                &live_endpoint,
                row_id(member)?,
                directory(member)?,
                None,
                member,
            )
            .await?;
        }
    }
    if !family_matches(app, endpoint, &cat.project, members, PlacementCheck::Original).await? {
        return Ok(MoveOutcome::Retry);
    }
    let groups = same_location_groups(members)?;
    let _family_placement_guards: Vec<_> = members
        .iter()
        .filter_map(|row| row_id(row).ok())
        .map(|sid| app.begin_session_placement_mutation(Some(sid)))
        .collect();
    let mut dispatched = HashMap::new();
    let mut invalidation = None;
    let target_matches = |checked: &Catalogue| {
        checked.project == cat.project
            && checked.get(&target.slug).is_ok_and(|current| {
                target.same_destination(current)
                    && (!pin_target_revision || (target.branch == current.branch && target.head == current.head))
            })
    };
    let operation = async {
        for (index, (root, group)) in groups.iter().enumerate() {
            let root_already_placed = directory(root)? == target.service;
            if index > 0 && root_already_placed {
                continue;
            }
            let checked = inventory::catalogue_at(app, w, false, Some(endpoint), inventory::SCAN_TIMEOUT).await?;
            if !target_matches(&checked)
                || evacuating.is_none()
                    && members.iter().zip(&original_owners).any(|(member, initial)| {
                        let Ok(dir) = directory(member) else { return true };
                        !owner(&checked, dir).is_some_and(|current| initial.same_destination(current))
                    })
            {
                return Err(conflict("Worktree changed before the session move"));
            }
            if index == 0 {
                inactive(app, members).await?;
            } else {
                inactive(app, group).await?;
                let check = PlacementCheck::PendingGroup(directory(root)?);
                if !family_matches(app, endpoint, &cat.project, group, check).await? {
                    return Err(conflict("Session family changed during the move"));
                }
            }
            principal.live()?;
            if !app.workspace_current(w) {
                return Err(conflict("Workspace changed"));
            }
            if root_already_placed {
                continue;
            }
            invalidation.get_or_insert_with(|| blocking_invalidation(app));
            // A failed response can still follow a native move of the entire group.
            for member in group {
                dispatched.insert(row_id(member)?.to_owned(), target.service.as_str());
            }
            if let Some(started) = dispatch.take() {
                let _ = started.send(());
            }
            native_move(app, endpoint, row_id(root)?, &target.service).await?;
            if index + 1 == groups.len() {
                // The family verification immediately below covers this final group.
                break;
            }
            for member in group {
                let id = row_id(member)?;
                let now = opencode_wire::session_record_at(app.native.client_for(endpoint), endpoint, id).await?;
                if now["projectID"] != cat.project || directory(&now)? != target.service {
                    return Err(conflict("Session move could not be verified"));
                }
            }
        }
        if !family_matches(app, endpoint, &cat.project, members, PlacementCheck::Placed(&target.service)).await? {
            return Err(conflict("Session family changed during the move"));
        }
        if !dispatched.is_empty() && !target_matches(&inventory::settlement_catalogue(app, w, endpoint, cat).await?) {
            return Err(conflict("Worktree changed during the session move"));
        }
        Ok(())
    }
    .await;
    if let Err(e) = operation {
        if !dispatched.is_empty() {
            // Restore in ancestry order (parent before child) so each restored ancestor is never
            // disturbed by later child moves, and any same-location descendant cascaded by an
            // ancestor is either already restored or repaired cleanly on its own turn.
            inactive(app, members).await?;
            let originals =
                members.iter().map(|m| Ok((row_id(m)?, directory(m)?))).collect::<Result<HashMap<_, _>, Error>>()?;
            for (member, original_owner) in members.iter().zip(&original_owners) {
                let id = row_id(member)?;
                let Some(&expected) = dispatched.get(id) else { continue };
                let old = directory(member)?;
                let now = opencode_wire::session_record_at(app.native.client_for(endpoint), endpoint, id).await?;
                let current_dir = directory(&now)?;
                if current_dir == old {
                    continue;
                }
                let verified = inventory::settlement_catalogue(app, w, endpoint, cat).await?;
                let verified_evac =
                    evacuating.and_then(|t| verified.get(&t.slug).ok().filter(|v| t.same_destination(v)));
                let verified_owner = member_owner(&verified, verified_evac, old);
                if now["projectID"] != cat.project
                    || verified.project != cat.project
                    || expected != current_dir
                    || !verified_owner.is_some_and(|current| original_owner.same_destination(current))
                {
                    return Err(conflict("Session move requires manual recovery"));
                }
                inactive(app, members).await?;
                let cascade = rollback_cascade(app, endpoint, &cat.project, members, id, current_dir)
                    .await?
                    .ok_or_else(|| conflict("Session move requires manual recovery"))?;
                // An unsent child may be swept along only from its original location.
                if cascade.iter().any(|child| {
                    dispatched.get(child).or_else(|| originals.get(child.as_str())).copied() != Some(current_dir)
                }) {
                    return Err(conflict("Session move requires manual recovery"));
                }
                native_move(app, endpoint, id, old).await?;
                dispatched.extend(cascade.into_iter().map(|child| (child, old)));
                if directory(&opencode_wire::session_record_at(app.native.client_for(endpoint), endpoint, id).await?)?
                    != old
                {
                    return Err(conflict("Session rollback could not be verified"));
                }
            }
        }
        return Err(e);
    }
    if let Some(guard) = invalidation {
        guard.disarm();
    }
    Ok(MoveOutcome::Moved(verified_root.to_owned(), members.to_vec()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Move {
    pub(crate) worktree_slug: String,
}

pub async fn place(
    State(app): State<Shared>,
    Route((id, session)): Route<(String, String)>,
    Extension(principal): Extension<crate::auth::Principal>,
    Json(input): Json<Move>,
) -> Result<Json<Value>, Error> {
    // Drop abandoned admission, but keep the verification/rollback obligation from first dispatch.
    let observer = CancellationToken::new();
    let _cancel = observer.clone().drop_guard();
    let (dispatch, mut started) = oneshot::channel();
    let work = place_owned(app, id, session, input, principal, None, Some(dispatch));
    tokio::spawn(async move {
        tokio::pin!(work);
        tokio::select! {
            biased;
            Ok(()) = &mut started => work.await,
            _ = observer.cancelled() => Err(conflict("Session move was cancelled")),
            result = &mut work => result,
        }
    })
    .await
    .map_err(|_| native_error())?
}

pub(crate) async fn place_owned(
    app: Shared,
    id: String,
    session: String,
    input: Move,
    principal: crate::auth::Principal,
    expected: Option<(String, String, String)>,
    mut dispatch: Option<oneshot::Sender<()>>,
) -> Result<Json<Value>, Error> {
    let (w, _topology) = topology(&app, &id, Status::CONFLICT).await?;
    principal.live()?;
    let (cat, endpoint) = inventory::catalogue_with_endpoint(&app, &w, true).await?;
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
        if let MoveOutcome::Moved(root, moved_members) = move_members(
            &app,
            &endpoint,
            &w,
            &cat,
            None,
            &members,
            target,
            expected.is_some(),
            &principal,
            &mut dispatch,
        )
        .await?
        {
            announce(&app, &w);
            let ids: Vec<_> = moved_members.iter().map(|m| &m["id"]).collect();
            return Ok(Json(json!({"rootSessionId": root, "sessionIds": ids, "worktreeSlug": target.slug})));
        }
    }
    Err(conflict("Session family changed before the session move"))
}

pub(super) fn within(target: &Tree, candidate: &str) -> bool {
    let normalized = crate::fs_util::paths::normalize_git_output(candidate);
    if !crate::fs_util::paths::admits_for(Path::new(""), target.registered(), &normalized) {
        return false;
    }
    let path = Path::new(normalized.as_ref());
    path.starts_with(target.registered())
        || crate::fs_util::paths::canonicalize(path).is_ok_and(|p| p.starts_with(target.registered()))
}

pub(crate) fn owner<'a>(cat: &'a Catalogue, dir: &str) -> Option<&'a Tree> {
    if let Some(exact) = cat.by_directory(dir) {
        return Some(exact);
    }
    let resolved = physical_git(Path::new(""), &cat.main, dir)?;
    cat.trees.iter().filter(|tree| tree.contains_live(&resolved)).max_by_key(|tree| tree.path.as_os_str().len())
}

pub(super) fn member_owner<'a>(cat: &'a Catalogue, evacuating: Option<&'a Tree>, dir: &str) -> Option<&'a Tree> {
    owner(cat, dir).or_else(|| evacuating.filter(|tree| within(tree, dir)))
}
