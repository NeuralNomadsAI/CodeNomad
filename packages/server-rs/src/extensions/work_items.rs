//! Extension panel work-item branch lookup, worktree planning, and confirmed session placement.
use std::{path::Path, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    App, Error, Shared, Workspace,
    auth::Principal,
    git::{self, work_items::Target},
    opencode, opencode_settings,
    worktrees::{
        fence,
        linked::{
            Catalogue, Move, SCAN_TIMEOUT, Tree, catalogue, catalogue_at, conflict, create_owned, directory, owner,
            place_owned,
        },
    },
};

pub(crate) async fn panel_work_item_branches(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<opencode::Endpoint>,
    checkout: &Path,
) -> Result<Value, Error> {
    let (repository, mut links) = git::work_items::linked_branches(checkout).await?;
    if links.is_empty() {
        return Ok(json!({"repository":repository,"links":links}));
    }
    let inventory = catalogue_at(app, workspace, false, Some(endpoint), SCAN_TIMEOUT).await?;
    for row in &mut links {
        let branch = row["branch"].as_str();
        let tree = inventory.trees.iter().find(|tree| tree.branch.as_deref() == branch);
        row["worktree"] = json!(tree.is_some());
        row["current"] = json!(tree.is_some_and(|target| target.registered() == checkout));
    }
    Ok(json!({"repository":repository,"links":links}))
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Plan {
    location: String,
    source_head: String,
    branch_revision: Option<String>,
    branch: String,
    worktree: Option<String>,
}

fn destination<'a>(inventory: &'a Catalogue, branch: &str, revision: Option<&str>) -> Option<&'a Tree> {
    inventory.trees.iter().find(|tree| tree.branch.as_deref() == Some(branch) && tree.head.as_deref() == revision)
}

pub(crate) async fn plan(app: &App, workspace: &Workspace, session: &str, target: &Target) -> Result<Plan, Error> {
    let location = opencode::session_record(app, session).await?;
    let location = directory(&location)?.to_owned();
    let inventory = catalogue(app, workspace, false).await?;
    let source =
        owner(&inventory, &location).ok_or_else(|| conflict("The displayed conversation is outside the workspace"))?;
    let source_head = source.head.clone().ok_or_else(|| conflict("The source worktree has no commit"))?;
    let branch = target.branch();
    let branch_revision = target.revision(source.registered()).await?;
    let worktree = destination(&inventory, &branch, branch_revision.as_deref()).map(|tree| tree.slug.clone());
    Ok(Plan { location, source_head, branch_revision, branch, worktree })
}

pub(crate) async fn apply(
    app: Shared,
    workspace: Workspace,
    endpoint: Arc<opencode::Endpoint>,
    principal: Principal,
    session: String,
    target: Target,
    expected: Plan,
    check_grant: impl Fn(&App) -> Result<(), Error> + Send + Sync,
) -> Result<Value, Error> {
    let check = || {
        principal.live()?;
        opencode_settings::assert_current(&app, &endpoint, &workspace, Some(&principal.0))
            .map_err(|_| conflict("The workspace connection changed"))?;
        check_grant(&app)
    };
    check()?;
    if plan(&app, &workspace, &session, &target).await? != expected {
        return Err(conflict("The work item or its worktree changed"));
    }
    let id = workspace.id.to_string();
    let inventory = catalogue(&app, &workspace, false).await?;
    let source = owner(&inventory, &expected.location).ok_or_else(|| conflict("The source checkout changed"))?;
    let hold = fence::enter(&[fence::identity(source.registered())])
        .ok_or_else(|| conflict("The source worktree is being removed"))?;
    if expected.worktree.as_deref() == Some(source.slug.as_str()) {
        return Ok(json!({"status":"current"}));
    }
    let checkout = source.registered();
    let admit = || async {
        check()?;
        let current = opencode::session_record_at(&app, &endpoint, &session).await?;
        if directory(&current)? != expected.location {
            return Err(conflict("The displayed conversation moved"));
        }
        let head = git::run(checkout, &["rev-parse", "--verify", "HEAD^{commit}"], 1024).await?.ok()?.text();
        if head.trim() != expected.source_head {
            return Err(conflict("The source checkout changed"));
        }
        check()
    };
    let revision = target.ensure_branch(checkout, admit).await?;
    admit().await?;
    // Release the source checkout fence before `create_owned` and `place_owned` so `place_owned`'s
    // repository topology lock cannot AB-BA deadlock with `remove_owned`, which locks topology
    // first and then drains the checkout fence.
    drop(hold);
    let slug = if let Some(tree) = expected.worktree {
        tree
    } else {
        let latest = catalogue(&app, &workspace, false).await?;
        if let Some(tree) = destination(&latest, &expected.branch, Some(&revision)) {
            tree.slug.clone()
        } else {
            let (_, row) = create_owned(
                app.clone(),
                id.clone(),
                expected.branch.clone(),
                Some(source.slug.clone()),
                Some(revision.clone()),
            )
            .await?;
            row["slug"].as_str().ok_or_else(|| conflict("The worktree could not be verified"))?.to_owned()
        }
    };
    let verify_hold = fence::enter(&[fence::identity(source.registered())])
        .ok_or_else(|| conflict("The source worktree is being removed"))?;
    admit().await?;
    drop(verify_hold);
    let _ = place_owned(
        app.clone(),
        id,
        session.clone(),
        Move { worktree_slug: slug },
        principal.clone(),
        Some((expected.branch, revision, expected.location)),
        None,
    )
    .await?;
    Ok(json!({"status":"opened"}))
}
