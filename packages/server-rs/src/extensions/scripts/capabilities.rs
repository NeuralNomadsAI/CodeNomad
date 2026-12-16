//! Host-side panel script capability handlers: work items, worktree preparation and confirmation,
//! image generation status, and per-package preferences.

use std::sync::Arc;

use axum::{
    Extension,
    extract::{Path, Request, State},
    http::StatusCode as Status,
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::{CONFLICT, DISABLED, Failure, INVALID, LIMIT, MISSING, UNAVAILABLE, payload, response};
use super::{
    call::CALL_TIMEOUT,
    store::{persist, read, with_granted, with_store_lock},
};
use crate::{App, Shared, Workspace, auth::Principal, opencode, opencode_settings};

const PREFERENCES_LIMIT: usize = 4096;

pub(super) async fn work_items(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<opencode::Endpoint>,
    session: Option<&str>,
    method: &str,
    input: Value,
) -> Result<Value, Failure> {
    use crate::worktrees::{fence, ownership};
    const FOREIGN: Failure = (Status::FORBIDDEN, "forbidden");
    let directory = || async {
        match session {
            Some(id) => opencode::session_location_at(app, endpoint, id).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN),
            None => Ok(workspace.path.to_string_lossy().into_owned()),
        }
    };
    opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
    let location = directory().await?;
    let owned =
        ownership::resolve_checked(app, workspace, &location, true).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)?;
    let id = fence::identity(&owned.checkout);
    let _hold = fence::enter(std::slice::from_ref(&id)).ok_or(CONFLICT)?;
    let path = std::path::Path::new(&owned.directory);
    let answer = match method {
        "workItems.open" => crate::git::work_items::open(path, input).await.ok_or(INVALID)?,
        "workItems.list" => crate::git::work_items::list(path, input).await.ok_or(INVALID)?,
        "worktrees.list" => {
            super::super::work_items::panel_work_item_branches(app, workspace, endpoint, &owned.checkout)
                .await
                .map_err(|_| UNAVAILABLE)?
        }
        "worktrees.prepare" => {
            let Some(session) = session else { return Ok(json!({"status":"no-session"})) };
            let target: crate::git::work_items::Target = serde_json::from_value(input).map_err(|_| INVALID)?;
            if !target.valid() {
                return Err(INVALID);
            }
            match super::super::work_items::plan(app, workspace, session, &target).await {
                Ok(plan) => json!({"status":"confirm","plan":plan,"target":target}),
                Err((status, _)) if status == Status::CONFLICT => json!({"status":"conflict"}),
                Err(_) => return Err(UNAVAILABLE),
            }
        }
        _ => return Err(INVALID),
    };
    if directory().await? != location
        || !ownership::resolve_checked(app, workspace, &location, true)
            .await
            .map_err(|_| UNAVAILABLE)?
            .is_some_and(|latest| latest.directory == owned.directory && fence::identity(&latest.checkout) == id)
    {
        return Err(CONFLICT);
    }
    opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
    Ok(answer)
}

pub(super) async fn confirm_worktree(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    use super::super::work_items::{Plan, apply};
    use crate::git::work_items::Target;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Confirmed {
        instance_id: String,
        digest: String,
        session_id: String,
        target: Target,
        plan: Plan,
    }
    let run = async {
        let Confirmed { instance_id, digest, session_id, target, plan } = payload(req, 16 * 1024).await?;
        if !target.valid() || !opencode::valid_id(&session_id) {
            return Err(INVALID);
        }
        let check_grant = move |app: &App| {
            let has_perm = with_granted(app, &id, &digest, |record| {
                Ok(record.manifest.permissions.iter().any(|permission| permission == "repository.worktrees.write"))
            })
            .map_err(|(status, _)| crate::error(status, "Panel worktree grant changed"))?;
            if !has_perm {
                return Err(crate::error(Status::FORBIDDEN, "Panel worktree permission is required"));
            }
            Ok(())
        };
        check_grant(&app).map_err(|_| DISABLED)?;
        let workspace = app.workspace(&instance_id).map_err(|_| MISSING)?;
        let endpoint = app.native.acquire(Instant::now() + CALL_TIMEOUT).await.map_err(|_| UNAVAILABLE)?;
        // A dropped window does not abandon a dispatched Git/worktree mutation.
        match tokio::spawn(apply(app, workspace, endpoint, principal, session_id, target, plan, check_grant))
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            Ok(answer) => Ok(answer),
            Err((status, _)) if status == Status::CONFLICT => Ok(json!({"status":"conflict"})),
            Err(_) => Err(UNAVAILABLE),
        }
    };
    response(run.await)
}

pub(super) async fn images_status(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<opencode::Endpoint>,
    session: Option<&str>,
    deadline: Instant,
) -> Result<Value, Failure> {
    use crate::worktrees::ownership::resolve_checked;
    const FOREIGN: Failure = (Status::FORBIDDEN, "forbidden");
    let current = || opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE);
    let session_directory = |id| async move {
        opencode::session_location_at(app, endpoint, id).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)
    };
    current()?;
    let directory = match session {
        Some(id) => session_directory(id).await?,
        None => workspace.location["directory"]
            .as_str()
            .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned),
    };
    let location = resolve_checked(app, workspace, &directory, true).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)?;
    current()?;
    let revalidate = || async {
        current()?;
        if let Some(id) = session
            && session_directory(id).await? != directory
        {
            return Err(CONFLICT);
        }
        let latest = resolve_checked(app, workspace, &directory, true).await.map_err(|_| UNAVAILABLE)?;
        if latest.is_none_or(|latest| latest.directory != location.directory || latest.checkout != location.checkout) {
            return Err(FOREIGN);
        }
        current()
    };
    let settings = match opencode_settings::image_settings(app, workspace, endpoint, &location.directory).await {
        Ok(settings) => Some(settings),
        Err(crate::subagent_depth::Fail::Status(Status::FORBIDDEN, _)) => return Err(FOREIGN),
        Err(_) => None,
    };
    revalidate().await?;
    let agents = opencode_settings::native_get(
        app,
        endpoint,
        "/api/agent",
        &[("location[directory]", location.directory.as_str())],
        deadline.saturating_duration_since(Instant::now()),
        4 * 1024 * 1024,
    )
    .await
    .map_err(|()| UNAVAILABLE)?;
    revalidate().await?;

    let generation = settings.as_ref().map(|settings| &settings["generation"]).filter(|group| !group.is_null());
    let design = agents["data"].as_array().and_then(|agents| agents.iter().find(|agent| agent["id"] == "design"));
    let version = design
        .and_then(|agent| agent["system"].as_str()?.strip_prefix("codenomad-design-content: "))
        .and_then(|rest| rest.lines().next()?.parse::<u32>().ok());
    Ok(json!({
        "generation": match generation {
            None => "unsupported",
            Some(group) if group["effective"] == false => "disabled",
            Some(_) => "available",
        },
        "imageModels": generation.and_then(|group| group["models"].as_array()).is_some_and(|models| !models.is_empty()),
        "designAgent": match (design, version) {
            (None, _) => "absent",
            (Some(_), Some(_)) => "present",
            (Some(_), None) => "user",
        },
        "contentVersion": version,
        "chatModelSeesImages": null,
    }))
}

pub(super) async fn preferences_set(app: &Shared, id: String, exact: String, input: Value) -> Result<Value, Failure> {
    if !input.is_object() {
        return Ok(json!("invalid"));
    }
    if input.to_string().len() > PREFERENCES_LIMIT {
        return Ok(json!("too-large"));
    }
    with_store_lock(app, move |app| {
        let mut data = read(app)?;
        let position = data.iter().position(|row| row.manifest.id == id && row.digest == exact).ok_or(MISSING)?;
        if !data[position].enabled {
            return Err(DISABLED);
        }
        data[position].preferences = input;
        match persist(app, &data) {
            Err(failure) if failure == LIMIT => Ok(json!("too-large")),
            result => result.map(|()| json!("saved")),
        }
    })
    .await
}
