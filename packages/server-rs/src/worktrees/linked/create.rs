use super::{
    DeleteError, announce, blocking_invalidation, conflict, delete_worktree_at, git, host, invalid, native_at,
    native_error, physical_git,
};
use crate::worktrees::{exclude, fence, inventory};
use crate::{Error, Shared, fs_util};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Create {
    pub(super) slug: String,
    pub(super) branch: Option<String>,
    pub(super) from_slug: Option<String>,
}

pub async fn create(
    State(app): State<Shared>,
    Route(id): Route<String>,
    Json(input): Json<Create>,
) -> Result<(Status, Json<Value>), Error> {
    let branch = input.slug.trim();
    if branch == "root"
        || branch.starts_with('-')
        || branch.len() > 120
        || !crate::opencode_wire::valid_id(branch)
            && !branch.bytes().all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_' | b'.' | b'/'))
        || input.branch.as_deref().is_some_and(|s| s.trim() != branch)
    {
        return Err(invalid("Invalid worktree branch"));
    }
    // Detach the mutation so an HTTP client disconnect mid-flight cannot leave a
    // half-created detached checkout or skip rollback/announcement.
    tokio::spawn(create_owned(app, id, branch.to_owned(), input.from_slug, None)).await.map_err(|_| native_error())?
}

pub(crate) async fn create_owned(
    app: Shared,
    id: String,
    branch: String,
    from_slug: Option<String>,
    expected_revision: Option<String>,
) -> Result<(Status, Json<Value>), Error> {
    let branch = branch.as_str();
    let w = app.workspace(&id)?;
    let endpoint =
        app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(30)).await.map_err(|_| native_error())?;
    let from_slug = from_slug.as_deref().unwrap_or("root");
    let catalogue = inventory::catalogue_at(&app, &w, true, Some(&endpoint), inventory::SCAN_TIMEOUT).await?;
    let from = catalogue.get(from_slug)?;
    if !from.creatable_source() {
        return Err(invalid("Source worktree not found"));
    }
    let mut paths: Vec<_> = catalogue.trees.iter().map(|tree| fence::identity(tree.registered())).collect();
    paths.push(fence::identity(&catalogue.parent));
    let _admitted = fence::enter(&paths).ok_or_else(|| conflict("A worktree is being removed"))?;
    let confirmed = inventory::catalogue_at(&app, &w, false, Some(&endpoint), inventory::SCAN_TIMEOUT).await?;
    if confirmed.get(from_slug).ok() != Some(from) || !from.source_live() {
        return Err(conflict("Source worktree changed"));
    }
    git(&w.path, &["check-ref-format", "--branch", branch]).await.map_err(|_| invalid("Invalid worktree branch"))?;
    let branch_ref = format!("refs/heads/{branch}");
    if git(&w.path, &["worktree", "list", "--porcelain", "-z"])
        .await?
        .split('\0')
        .any(|s| s == format!("branch {branch_ref}"))
    {
        return Err(invalid("Branch is already checked out"));
    }
    let branch_object =
        crate::git_exec::run(&w.path, &["rev-parse", "--verify", "--quiet", &format!("{branch_ref}^{{commit}}")], 1024)
            .await?;
    let existing = branch_object.code == 0;
    if let Some(expected) = &expected_revision
        && (!existing || branch_object.text().trim() != expected)
    {
        return Err(conflict("The work item branch changed"));
    }
    let rev = if existing {
        branch_object.text().trim().to_owned()
    } else {
        from.head.clone().ok_or_else(|| invalid("Source worktree has no commit"))?
    };
    if !crate::git_exec::sha(&rev) {
        return Err(native_error());
    }
    let relative = from.source_relative(&w.path, catalogue.get("root")?.registered()).ok_or_else(|| native_error())?;
    if !relative.as_os_str().is_empty() {
        let relative = host(&relative)?;
        #[cfg(windows)]
        let relative = relative.replace('\\', "/");
        let kind = git(from.registered(), &["cat-file", "-t", &format!("{rev}:{relative}")]).await.ok();
        if kind.as_deref().map(str::trim) != Some("tree") {
            let body = json!({"code": "nested_folder_unavailable",
                "error": "The starting commit does not track the workspace folder"});
            return Err((Status::CONFLICT, Json(body)));
        }
    }
    {
        let _exclude = fence::serialize(format!("worktree-exclude\n{}", fence::identity(&catalogue.main))).await;
        let mut main_workspace = w.clone();
        main_workspace.path = catalogue.main.clone();
        let into = fs_util::root(&main_workspace)?;
        for dir in [".codenomad", ".codenomad/worktrees"] {
            fs_util::contained(&into, dir, true)?;
            if !into.is_dir(dir) {
                into.create_dir(dir).map_err(|_| conflict("Unable to create worktree directory"))?;
            }
            if into.canonicalize(dir).ok().as_deref() != Some(Path::new(dir)) {
                return Err(conflict("Worktree parent was replaced"));
            }
        }
        // A repository Git cannot name or read is left as it is; only a failed append stops the creation.
        exclude::add(&catalogue.main, &w.path, ".codenomad/worktrees/").await?;
    }
    let name = branch.replace('/', "-");
    let body = json!({"projectID": catalogue.project, "from": from.service_root, "branch": rev,
        "directory": catalogue.parent, "name": name});
    if !app.workspace_current(&w) {
        return Err(conflict("Workspace changed"));
    }
    let _invalidate = blocking_invalidation(&app);
    let created = native_at(&app, &endpoint, Method::POST, "/api/worktree", &[], Some(body), 64 * 1024).await?;
    let service = created["directory"].as_str().ok_or_else(|| native_error())?;
    let inside = |d: &PathBuf| *d != catalogue.parent && d.starts_with(&catalogue.parent);
    let created_root = physical_git(&app.scope, &catalogue.parent, service).filter(inside).ok_or_else(native_error)?;
    if catalogue.trees.iter().any(|tree| tree.registered() == created_root) {
        return Err(native_error());
    }
    let created_id = fs_util::directory_identity(&created_root).map_err(|_| native_error())?;
    let read_catalogue_once_retry = || async {
        match inventory::settlement_catalogue(&app, &w, &endpoint, &catalogue).await {
            Ok(cat) => Ok(cat),
            Err(err) if err.1["error"].as_str() == Some(inventory::CONFIG_CHANGED_ERROR) => {
                inventory::settlement_catalogue(&app, &w, &endpoint, &catalogue).await
            }
            Err(err) => Err(err),
        }
    };
    let confirmed = read_catalogue_once_retry().await?;
    let checkout = confirmed
        .by_registered(service)
        .filter(|t| {
            t.slug != "root"
                && t.registered() == created_root
                && fs_util::directory_identity(&created_root).as_ref().ok() == Some(&created_id)
                && t.head.as_deref() == Some(&rev)
        })
        .ok_or_else(|| native_error())?;
    #[cfg(test)]
    super::tests::start_after_inventory(checkout.registered());
    // A start command can attach HEAD after Git listed it as detached. Verify the commit again below.
    let head = crate::git_exec::run(checkout.registered(), &["symbolic-ref", "--quiet", "HEAD"], 4096).await?;
    let detached = match head.code {
        1 if checkout.branch.is_none() => true,
        0 if head.text().trim() == branch_ref && checkout.branch.as_deref().is_none_or(|b| b == branch) => false,
        _ => return Err(conflict("Unable to attach the branch")),
    };
    let args = if existing { vec!["switch", "--", branch] } else { vec!["switch", "-c", branch] };
    if detached && git(checkout.registered(), &args).await.is_err() {
        let current = read_catalogue_once_retry().await?;
        if !current.by_registered(service).is_some_and(|tree| {
            tree.removable
                && tree.same_physical_checkout(checkout)
                && tree.head == checkout.head
                && tree.branch.is_none()
        }) {
            return Err(conflict("Unable to attach the branch"));
        }
        let rollback_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        delete_worktree_at(&app, &endpoint, &catalogue.project, service, false, rollback_deadline)
            .await
            .map_err(DeleteError::into_error)?;
        return Err(conflict("Unable to attach the branch"));
    }
    // Retry the final inventory read once ONLY on `WorktreeConfigChangedError` so a newly created
    // and attached worktree is not falsely reported as failed (TS `native-worktrees.ts:256-264`).
    let updated = read_catalogue_once_retry().await?;
    let row = updated
        .by_registered(service)
        .filter(|r| {
            r.same_physical_checkout(checkout) && r.branch.as_deref() == Some(branch) && r.head == checkout.head
        })
        .ok_or_else(|| native_error())?
        .public();
    announce(&app, &w);
    Ok((Status::CREATED, Json(row)))
}
