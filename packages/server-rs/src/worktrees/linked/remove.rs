use super::placement::{
    FamilyIndex, MoveOutcome, directory, inactive, member_owner, move_members, native_move, rollback_cascade, sessions,
    sessions_at, within,
};
use super::{
    Catalogue, DeleteError, Tree, announce, blocking_invalidation, catalogue, conflict, delete_worktree_at, git,
    invalid, native_at_deadline, native_error, repo_common, row_id,
};
use crate::worktrees::{fence, inventory};
use crate::{App, Error, Shared, error};
use axum::{
    Extension,
    extract::{Path as Route, Query, State},
    http::{Method, StatusCode as Status},
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

pub(super) async fn no_blockers(
    app: &App,
    target: &Tree,
    catalogue: &Catalogue,
    allow_owned: bool,
) -> Result<Vec<Value>, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| native_error())?;
    no_blockers_at(app, &endpoint, target, catalogue, allow_owned, deadline).await
}

async fn no_blockers_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    target: &Tree,
    catalogue: &Catalogue,
    allow_owned: bool,
    deadline: tokio::time::Instant,
) -> Result<Vec<Value>, Error> {
    // Check every native location and project without artificial daemon-wide count caps,
    // matching TS `routes/worktrees.ts:309-354`, pinned to one daemon endpoint and one overall deadline.
    let locations =
        native_at_deadline(app, endpoint, Method::GET, "/api/debug/location", &[], None, 4 * 1024 * 1024, deadline)
            .await?;
    let rows = locations.as_array().ok_or_else(|| native_error())?;
    let mut seen_directories = HashSet::new();
    let mut directories: Vec<String> = Vec::with_capacity(rows.len() + 1);
    if seen_directories.insert(target.service.clone()) {
        directories.push(target.service.clone());
    }
    for row in rows {
        // Match TS `location.ts:25` (`Unsupported workspace selector`): refuse deletion when
        // a remote workspace selector is present rather than sending an unqualified query.
        if matches!(row.get("workspaceID"), Some(v) if !v.is_null()) {
            return Err(conflict("Unsupported native location"));
        }
        let dir = row["directory"].as_str().ok_or_else(|| native_error())?.to_owned();
        if seen_directories.insert(dir.clone()) {
            directories.push(dir);
        }
    }
    for chunk in directories.chunks(16) {
        let checks = chunk.iter().map(|directory| async move {
            let query = [("location[directory]", directory.as_str())];
            let (shells, ptys) = tokio::try_join!(
                native_at_deadline(app, endpoint, Method::GET, "/api/shell", &query, None, 1024 * 1024, deadline),
                native_at_deadline(app, endpoint, Method::GET, "/api/pty", &query, None, 1024 * 1024, deadline),
            )?;
            for list in [shells, ptys] {
                let list = list["data"].as_array().ok_or_else(|| native_error())?;
                for row in list {
                    if row["status"] == "running" && within(target, row["cwd"].as_str().ok_or_else(|| native_error())?)
                    {
                        return Err(conflict("A running terminal blocks deletion"));
                    }
                }
            }
            Ok::<(), Error>(())
        });
        futures_util::future::try_join_all(checks).await?;
    }
    let projects =
        native_at_deadline(app, endpoint, Method::GET, "/api/project", &[], None, 4 * 1024 * 1024, deadline).await?;
    let projects = projects.as_array().ok_or_else(|| native_error())?;
    let mut project_ids = HashSet::from([catalogue.project.as_str()]);
    for row in projects {
        project_ids
            .insert(row["id"].as_str().filter(|r| crate::opencode_wire::valid_id(r)).ok_or_else(|| native_error())?);
    }
    let project_list: Vec<&str> = project_ids.into_iter().collect();
    let mut session_ids = Vec::new();
    let mut current_project_rows = Vec::new();
    for chunk in project_list.chunks(8) {
        let reads = chunk.iter().map(|&project| async move {
            let rows = sessions_at(app, endpoint, project, deadline).await?;
            Ok::<(&str, Vec<Value>), Error>((project, rows))
        });
        for (project, rows) in futures_util::future::try_join_all(reads).await? {
            for row in &rows {
                let dir = row["location"]["directory"].as_str().ok_or_else(|| native_error())?;
                if within(target, dir) && !(allow_owned && project == catalogue.project) {
                    return Err(conflict("A session still owns the checkout"));
                }
                session_ids.push(row_id(row)?.to_owned());
            }
            if project == catalogue.project {
                current_project_rows = rows;
            }
        }
    }
    for chunk in session_ids.chunks(16) {
        let checks = chunk.iter().map(|id| async move {
            let path = format!("/api/experimental/session/{id}/terminal");
            let ptys = native_at_deadline(app, endpoint, Method::GET, &path, &[], None, 1024 * 1024, deadline).await?;
            for pty in ptys["data"].as_array().ok_or_else(|| native_error())? {
                if pty["status"] == "running" && within(target, pty["cwd"].as_str().ok_or_else(|| native_error())?) {
                    return Err(conflict("A running persistent terminal blocks deletion"));
                }
            }
            Ok::<(), Error>(())
        });
        futures_util::future::try_join_all(checks).await?;
    }
    Ok(current_project_rows)
}

#[derive(Deserialize)]
pub struct Removal {
    force: Option<String>,
}

pub async fn remove(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Query(query): Query<Removal>,
    Extension(principal): Extension<crate::auth::Principal>,
) -> Result<Status, Error> {
    if slug == "root" {
        return Err(invalid("Invalid worktree slug"));
    }
    let force = query.force.is_some_and(|force| force.eq_ignore_ascii_case("true"));
    tokio::spawn(remove_owned(app, id, slug, force, principal)).await.map_err(|_| native_error())?
}

pub(super) async fn remove_owned(
    app: Shared,
    id: String,
    slug: String,
    force: bool,
    principal: crate::auth::Principal,
) -> Result<Status, Error> {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let trace = |stage: &str| {
        if *TRACE.get_or_init(|| std::env::var_os("CNRS_MUTATION_FENCE_TRACE").is_some()) {
            eprintln!("mutation-fence DELETE {slug}: {stage}");
        }
    };
    let w = app.workspace(&id)?;
    let common = repo_common(&w.path, Status::BAD_REQUEST).await?;
    trace("read catalogue");
    principal.live()?;
    let mut cat = catalogue(&app, &w, true).await?;
    let preliminary = {
        let target = cat.get(&slug)?;
        if !target.removable {
            return Err(conflict("Worktree is locked or not removable"));
        }
        target.clone()
    };
    let preliminary_root = preliminary.registered();
    let _deleting = fence::reserve_deletion_root(&fence::identity(preliminary_root)).map_err(conflict)?;
    let _invalidate = blocking_invalidation(&app);
    if app
        .inner
        .lock()
        .unwrap()
        .workspaces
        .iter()
        .any(|other| other.id != w.id && other.path.starts_with(preliminary_root))
    {
        return Err(conflict("Worktree is open in another workspace"));
    }
    trace("wait for topology");
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("topology reservation", "wait");
    let (_guard, waited) = fence::serialize_checked(format!("worktree\n{}", fence::identity(&common))).await;
    principal.live()?;
    if !app.workspace_current(&w) {
        return Err(conflict("Workspace changed"));
    }
    if waited {
        cat = catalogue(&app, &w, false).await?;
        let target = cat.get(&slug).map_err(|_| conflict("Worktree changed before deletion"))?;
        if !target.same_physical_checkout(&preliminary) {
            return Err(conflict("Worktree changed before deletion"));
        }
        if !target.removable {
            return Err(conflict("Worktree is locked or not removable"));
        }
    }
    if app
        .inner
        .lock()
        .unwrap()
        .workspaces
        .iter()
        .any(|other| other.id != w.id && other.path.starts_with(preliminary_root))
    {
        return Err(conflict("Worktree is open in another workspace"));
    }
    if !force {
        clean(cat.get(&slug)?).await?;
    }
    trace("first native blocker inventory");
    let rows = no_blockers(&app, cat.get(&slug)?, &cat, true).await?;
    trace("read evacuation sessions");
    let mut families = evacuation_families(&rows, cat.get(&slug)?)?;
    let mut admitted = match evacuation_paths(&cat, cat.get(&slug)?, &families) {
        Ok(paths) => paths,
        Err(_) => {
            cat = catalogue(&app, &w, false).await?;
            let target = cat.get(&slug).map_err(|_| conflict("Worktree changed before deletion"))?;
            if !target.same_physical_checkout(&preliminary) {
                return Err(conflict("Worktree changed before deletion"));
            }
            families = evacuation_families(&rows, target)?;
            evacuation_paths(&cat, target, &families)?
        }
    };
    let target = cat.get(&slug)?;
    let root = cat.get("root")?;
    if root.nested_missing {
        return Err(conflict("Evacuation destination is missing"));
    }
    // `worktreeDeletionFence.run`: the target and the evacuation destination stay blocked
    // through evacuation, removal and rollback (consulted by `subagent-depth` writes).
    // A drain timeout is not a `ProjectSessionError`: `asProjectError` answers 502.
    admitted.extend([fence::identity(target.registered()), fence::identity(root.registered())]);
    let paths: Vec<_> = admitted.iter().cloned().collect();
    trace("enter fence drain");
    let _fence = fence::block(&paths).await.map_err(|message| error(Status::BAD_GATEWAY, message))?;
    #[cfg(test)]
    let _trace = crate::worktrees::fence_test_trace::held("checkout fence");
    trace("fence drained");
    if !app.workspace_current(&w) {
        return Err(conflict("Workspace changed"));
    }
    if app
        .inner
        .lock()
        .unwrap()
        .workspaces
        .iter()
        .any(|other| other.id != w.id && other.path.starts_with(target.registered()))
    {
        return Err(conflict("Worktree is open in another workspace"));
    }
    let (fresh, endpoint) = inventory::catalogue_with_endpoint(&app, &w, false).await?;
    if fresh.project != cat.project
        || !fresh.get(&slug).is_ok_and(|r| r.same_destination(target) && r.removable)
        || !fresh.get("root").is_ok_and(|r| r.same_destination(root) && !r.nested_missing)
    {
        return Err(conflict("Worktree changed before deletion"));
    }
    let cat = fresh;
    let target = cat.get(&slug)?;
    let root = cat.get("root")?;
    let rows = sessions(&app, &cat.project).await?;
    let families = evacuation_families(&rows, target)?;
    let needed = evacuation_paths(&cat, target, &families)?;
    if !fence::covered(&admitted, &needed) {
        return Err(conflict("Session worktrees changed before deletion"));
    }
    if !families.is_empty() {
        let _ = no_blockers(&app, target, &cat, true).await?;
    }
    let mut moved = Vec::new();
    let mut moved_owners = Vec::new();
    let mut delete_uncertain = false;
    let removal = async {
        for members in &families {
            principal.live()?;
            let owners = members
                .iter()
                .map(|member| {
                    member_owner(&cat, Some(target), directory(member)?)
                        .ok_or_else(|| conflict("Session worktree is not owned"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if let MoveOutcome::Retry =
                move_members(&app, &endpoint, &w, &cat, Some(target), members, root, false, &principal, &mut None)
                    .await?
            {
                return Err(conflict("Session family changed before the session move"));
            }
            moved.extend(members.iter());
            moved_owners.extend(owners);
        }
        let final_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let _ = no_blockers_at(&app, &endpoint, target, &cat, false, final_deadline).await?;
        let remaining = final_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(native_error());
        }
        let now = tokio::time::timeout_at(
            final_deadline,
            inventory::catalogue_at(&app, &w, false, Some(&endpoint), remaining),
        )
        .await
        .map_err(|_| native_error())??;
        if now.project != cat.project || !now.get(&slug).is_ok_and(|r| r.same_destination(target) && r.removable) {
            return Err(conflict("Worktree changed before deletion"));
        }
        if !force {
            tokio::time::timeout_at(final_deadline, clean(target)).await.map_err(|_| native_error())??;
        }
        if !app.workspace_current(&w) {
            return Err(conflict("Workspace changed"));
        }
        principal.live()?;
        trace("issue native deletion");
        match delete_worktree_at(&app, &endpoint, &cat.project, &target.service_root, force, final_deadline).await {
            Ok(()) => Ok(()),
            Err(DeleteError::ConfirmedNoDelete(err)) => Err(err),
            Err(DeleteError::Uncertain(err)) => {
                delete_uncertain = true;
                Err(err)
            }
        }
    }
    .await;
    if let Err(err) = removal {
        if !moved.is_empty() {
            if delete_uncertain {
                return Err(conflict("Deletion unconfirmed; sessions remain at the main checkout"));
            }
            let session_keys =
                moved.iter().map(|row| row_id(row).map(fence::session)).collect::<Result<Vec<_>, _>>()?;
            let _placing =
                fence::try_block(&session_keys).ok_or_else(|| conflict("A session request is in progress"))?;
            let _family_placement_guards: Vec<_> = moved
                .iter()
                .filter_map(|row| row_id(row).ok())
                .map(|sid| app.begin_session_placement_mutation(Some(sid)))
                .collect();
            let verified = inventory::settlement_catalogue(&app, &w, &endpoint, &cat)
                .await
                .map_err(|_| conflict("Deletion unconfirmed; sessions remain at the main checkout"))?;
            if !verified.get(&slug).is_ok_and(|r| r.same_destination(target)) {
                return Err(conflict("Checkout changed; sessions remain at the safe destination"));
            }
            inactive(&app, &moved).await?;
            // Every evacuated member was verified at root. Only a live rollback cascade
            // can change the expected source for a later member.
            let mut expected = moved
                .iter()
                .map(|member| Ok((row_id(member)?.to_owned(), root.service.as_str())))
                .collect::<Result<HashMap<_, _>, Error>>()?;
            for (member, original_owner) in moved.iter().zip(&moved_owners) {
                let id = row_id(member)?;
                let original = directory(member)?;
                let session =
                    crate::opencode_wire::session_record_at(app.native.client_for(&endpoint), &endpoint, id).await?;
                let current_dir = directory(&session)?;
                if current_dir == original {
                    continue;
                }
                let verified_owner = member_owner(&verified, verified.get(&slug).ok(), original);
                if session["projectID"] != cat.project
                    || verified.project != cat.project
                    || expected.get(id).copied() != Some(current_dir)
                    || !verified_owner.is_some_and(|current| original_owner.same_destination(current))
                {
                    return Err(conflict("Evacuation rollback requires manual reconciliation"));
                }
                inactive(&app, &moved).await?;
                let cascade = rollback_cascade(&app, &endpoint, &cat.project, &moved, id, current_dir)
                    .await?
                    .ok_or_else(|| conflict("Evacuation rollback requires manual reconciliation"))?;
                if cascade.iter().any(|child| expected.get(child).copied() != Some(current_dir)) {
                    return Err(conflict("Evacuation rollback requires manual reconciliation"));
                }
                native_move(&app, &endpoint, id, original).await?;
                expected.extend(cascade.into_iter().map(|child| (child, original)));
                if directory(
                    &crate::opencode_wire::session_record_at(app.native.client_for(&endpoint), &endpoint, id).await?,
                )? != original
                {
                    return Err(conflict("Evacuation rollback could not be verified"));
                }
            }
        }
        return Err(err);
    }
    let post = inventory::settlement_catalogue(&app, &w, &endpoint, &cat).await?;
    if target.registered().exists() || post.get(&slug).is_ok() {
        return Err(native_error());
    }
    app.file_watches.lock().unwrap().forget_under(target.registered());
    announce(&app, &w);
    Ok(Status::NO_CONTENT)
}

fn evacuation_families(rows: &[Value], target: &Tree) -> Result<Vec<Vec<Value>>, Error> {
    let index = FamilyIndex::new(rows);
    let mut families = Vec::new();
    let mut found = HashSet::new();
    for row in rows {
        if within(target, directory(row)?) {
            let id = index.root_of(row_id(row)?)?;
            if found.insert(id.clone()) {
                families.push(index.collect_from_root(&id)?);
            }
        }
    }
    Ok(families)
}

pub(super) fn evacuation_paths(
    cat: &Catalogue,
    target: &Tree,
    families: &[Vec<Value>],
) -> Result<HashSet<String>, Error> {
    families
        .iter()
        .flatten()
        .map(|row| {
            let dir = directory(row)?;
            let tree = member_owner(cat, Some(target), dir).ok_or_else(|| conflict("Session worktree is not owned"))?;
            Ok(fence::identity(tree.registered()))
        })
        .collect()
}

pub(super) async fn clean(target: &Tree) -> Result<(), Error> {
    let filter_flags = crate::git_exec::filter_disables(target.registered()).await?;
    let mut args: Vec<&str> = filter_flags.iter().map(String::as_str).collect();
    args.extend(["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=dirty"]);
    let status = git(target.registered(), &args).await?;
    if status.is_empty() { Ok(()) } else { Err(conflict("Worktree has uncommitted changes")) }
}
