//! Server-side OpenCode project identity resolution for `scope=project` Stats reads.
//! Always binds to the workspace root Location (never a caller-supplied `projectID`),
//! accepts ordinary non-VCS folders with their per-directory OpenCode `project.id`,
//! and refuses unknown, empty, or literal `"global"` project scopes without falling back.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::http::{Method, StatusCode as Status};
use serde_json::Value;
use tokio::time::Instant;

use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    worktrees::{self, OwnedProof},
};

use super::{coded_error, read_native_body, run_guarded};

const MAX_LOCATION_BYTES: usize = 128 * 1024;
const MAX_ID_CHARS: usize = 256;

pub(super) struct ResolvedRootProject {
    pub id: String,
    pub canonical: PathBuf,
    pub proof: OwnedProof,
    pub shared_git_paths: Option<(PathBuf, PathBuf)>,
}

fn canonicalize_scoped_path(scope: &Path, ws_path: &Path, raw: &str) -> Option<PathBuf> {
    let normalized = crate::fs_util::paths::normalize_git_output(raw);
    if !crate::fs_util::paths::admits_scoped_for(scope, ws_path, normalized.as_ref()) {
        return None;
    }
    let canonical = crate::bench::checked_fixture_path(Path::new(normalized.as_ref()))
        .and_then(crate::fs_util::paths::canonicalize)
        .ok()?;
    if !scope.as_os_str().is_empty() && !canonical.starts_with(scope) {
        return None;
    }
    Some(canonical)
}

fn valid_project_id(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?;
    if s.is_empty() || s != s.trim() || s.chars().count() > MAX_ID_CHARS || s.chars().any(char::is_control) {
        return None;
    }
    Some(s.to_owned())
}

pub(super) async fn resolve_root_project(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    deadline: Instant,
) -> Result<ResolvedRootProject, Error> {
    let opened = workspace.location["directory"]
        .as_str()
        .filter(|s| !s.is_empty() && crate::fs_util::paths::workspace_absolute(s))
        .ok_or_else(|| error(Status::SERVICE_UNAVAILABLE, "Project statistics unavailable"))?
        .to_owned();

    let proof_res = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        worktrees::owns_proof(app, workspace, &opened),
    )
    .await?;
    let proof = match proof_res {
        Ok(Some(proof)) => proof,
        Ok(None) => return Err(error(Status::FORBIDDEN, "Location does not belong to workspace")),
        Err(()) => return Err(error(Status::SERVICE_UNAVAILABLE, "Project statistics unavailable")),
    };
    let (directory, canonical, expected_project) = match &proof {
        OwnedProof::Root { directory, path, .. } => (directory.clone(), path.clone(), None),
        OwnedProof::Linked { tree, project, .. } => (tree.service.clone(), tree.path.clone(), Some(project.clone())),
    };

    let mut url = endpoint
        .url
        .join("/api/location")
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Project statistics unavailable"))?;
    url.query_pairs_mut().append_pair("location[directory]", &directory);
    let request =
        app.native.client_for(endpoint).request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = match run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        opencode::send_idempotent_with_retry(request),
    )
    .await?
    {
        Ok(resp) => resp,
        Err(err) => {
            app.native.handle_transport_error(endpoint, &err);
            return Err(error(Status::SERVICE_UNAVAILABLE, "Project statistics location unavailable"));
        }
    };
    if !response.status().is_success() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Project statistics location unavailable"));
    }

    let bytes =
        read_native_body(app, workspace, endpoint, principal, response, MAX_LOCATION_BYTES, deadline, false).await?;
    let invalid_loc = || error(Status::BAD_GATEWAY, "Invalid project statistics location response");
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_loc())?;
    if !body.is_object() || body.get("workspaceID").is_some_and(|v| !v.is_null()) {
        return Err(invalid_loc());
    }
    let returned_dir = body["directory"].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid_loc)?.to_owned();
    let project_dir_raw = body
        .pointer("/project/directory")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_loc)?
        .to_owned();
    let project_canon_raw = body
        .pointer("/project/canonical")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_loc)?
        .to_owned();

    let scope = app.scope.clone();
    let ws_path = workspace.path.clone();
    let (dir_canon, project_dir, project_canon) = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        tokio::task::spawn_blocking(move || {
            (
                canonicalize_scoped_path(&scope, &ws_path, &returned_dir),
                canonicalize_scoped_path(&scope, &ws_path, &project_dir_raw),
                canonicalize_scoped_path(&scope, &ws_path, &project_canon_raw),
            )
        }),
    )
    .await?
    .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Project statistics unavailable"))?;

    if dir_canon.as_ref() != Some(&canonical) {
        return Err(error(Status::BAD_GATEWAY, "Project statistics location directory mismatch"));
    }
    let (Some(project_dir), Some(project_canon)) = (project_dir, project_canon) else {
        return Err(error(Status::BAD_GATEWAY, "Project statistics location project mismatch"));
    };

    let shared_git_paths = if project_dir == canonical && project_canon == canonical {
        None
    } else {
        if !canonical.starts_with(&project_dir) {
            return Err(error(Status::BAD_GATEWAY, "Project statistics location project mismatch"));
        }
        let dir_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&canonical, &project_dir),
        )
        .await?;
        let canon_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&canonical, &project_canon),
        )
        .await?;
        if dir_shared != Ok(true) || canon_shared != Ok(true) {
            return Err(error(Status::BAD_GATEWAY, "Project statistics location project mismatch"));
        }
        Some((project_dir, project_canon))
    };

    let Some(project_id) = valid_project_id(body.pointer("/project/id")) else {
        return Err(error(Status::BAD_GATEWAY, "Project statistics project identity unavailable"));
    };
    if let Some(expected) = expected_project.as_deref()
        && project_id != expected
    {
        return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
    }
    if project_id == "global" {
        return Err(coded_error(
            Status::FORBIDDEN,
            "Project statistics are not available for shared global scope",
            "global_scope_not_allowed",
        ));
    }

    Ok(ResolvedRootProject { id: project_id, canonical, proof, shared_git_paths })
}

pub(super) async fn revalidate_root_project(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    resolved: ResolvedRootProject,
    deadline: Instant,
) -> Result<(), Error> {
    let app_check = app.clone();
    let proof = resolved.proof;
    let still_live = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        tokio::task::spawn_blocking(move || proof.live(&app_check)),
    )
    .await?
    .unwrap_or(false);
    if !still_live {
        return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
    }
    if let Some((project_dir, project_canon)) = resolved.shared_git_paths {
        let dir_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&resolved.canonical, &project_dir),
        )
        .await?;
        let canon_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&resolved.canonical, &project_canon),
        )
        .await?;
        if dir_shared != Ok(true) || canon_shared != Ok(true) {
            return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
        }
    }
    Ok(())
}
