//! `PUT /api/workspaces/:id/files/content`: conditional atomic writes with change events.
use super::{Input, MAX, links, paths, root, save, select, unavailable, version, workspace_path};
use crate::{Error, Shared, error, fs_util::invalid};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use std::io::Write;

pub(super) fn large() -> Error {
    error(Status::BAD_REQUEST, "Selected file is too large to attach")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    pub(super) contents: String,
    pub(super) expected_version: Option<String>,
}

pub async fn put(
    State(app): State<Shared>,
    Route(id): Route<String>,
    Query(q): Query<Input>,
    headers: HeaderMap,
    Json(body): Json<Save>,
) -> Result<Response, Error> {
    if body.contents.len() > MAX {
        return Err(large());
    }
    let w = select(&app, &id, &q).await?;
    let p = workspace_path(&w.path, q.path.as_deref().ok_or_else(invalid)?, false)?;
    let mut if_match = headers.get_all(axum::http::header::IF_MATCH).iter();
    let expected = match (if_match.next(), if_match.next(), body.expected_version.as_deref()) {
        (Some(_), _, Some(_)) => return Err(error(Status::BAD_REQUEST, "Conflicting version selectors")),
        (Some(_), Some(_), None) => return Err(error(Status::BAD_REQUEST, "Invalid file version")),
        (Some(h), None, None) => {
            let value = h.to_str().map_err(|_| error(Status::BAD_REQUEST, "Invalid file version"))?;
            if value.trim().is_empty() {
                return Err(error(Status::BAD_REQUEST, "Invalid file version"));
            }
            Some(value.to_owned())
        }
        (None, None, Some("")) => return Err(error(Status::BAD_REQUEST, "Invalid file version")),
        (None, None, other) => other.map(str::to_owned),
        (None, Some(_), _) => unreachable!(),
    };
    use crate::worktrees::fence;
    // Both paths overlap deletion of their ancestors. A sibling replacement
    // inside the browsing checkout need not block this save.
    let logical = links::target(&w.path, &p);
    let source = fence::identity(&logical);
    if fence::is_blocked(&source) {
        return Err(error(Status::CONFLICT, "Worktree deletion is in progress"));
    }
    root(&w)?;
    links::guard(&w.path, &p)?;
    let target = links::write_target(logical.clone(), true, expected.is_some())?;
    let key = fence::identity(&target);
    let admitted = fence::admit(&[source, key.clone()])?;
    let write = fence::serialize(format!("file\n{key}")).await;
    // Physical aliases have distinct paths but must share the version check.
    let identity = save::file_identity(&target, expected.is_some())?;
    let aliases = match &identity {
        Some(key) => Some(fence::serialize(format!("file-identity\n{key}")).await),
        None => None,
    };
    app.workspace(&id)?;
    let tag = version(body.contents.as_bytes());
    let emit_app = app.clone();
    let emit_id = w.id;
    let emit_dir = w.path.clone();
    let emit_parent =
        p.rsplit_once('/').map_or(".", |(parent, _)| if parent.is_empty() { "." } else { parent }).to_owned();
    let emit_gitignore_dir = p
        .rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
        .then(|| if emit_parent == "." { emit_dir.clone() } else { emit_dir.join(&emit_parent) });
    tokio::task::spawn_blocking(move || {
        let (_write, _aliases, _admitted) = (write, aliases, admitted);
        let current = || {
            app.workspace(&id)?;
            root(&w)?;
            links::guard(&w.path, &p)?;
            if links::write_target(logical.clone(), true, true)? != target {
                return Err(error(Status::CONFLICT, "File changed on disk"));
            }
            if save::file_identity(&target, expected.is_some())? != identity {
                return Err(error(Status::CONFLICT, "File changed on disk"));
            }
            Ok(())
        };
        current()?;
        save::replace(&target, &app.data, expected.as_deref(), current, |file| file.write_all(body.contents.as_bytes()))
            .inspect(|_| {
                crate::fs_util::ignore::invalidate_path(&logical);
                crate::fs_util::ignore::invalidate_path(&target);
                crate::search::file_saved(&logical, &target);
            })
    })
    .await
    .map_err(|_| unavailable())??;
    {
        let live = emit_app.inner.lock().unwrap();
        if live.workspaces.iter().any(|w| w.id == emit_id) {
            emit_app.emit(json!({
                "type": "workspace.filesChanged",
                "workspaceId": emit_id,
                "changes": [{"directory": emit_dir, "path": emit_parent}],
            }));
        }
        if let Some(gitignore_dir) = emit_gitignore_dir.as_deref() {
            for ws in &live.workspaces {
                if ws.id == emit_id || paths::under(gitignore_dir, &ws.path) {
                    emit_app.emit(json!({
                        "type": "workspace.nativeFilesystemChanged",
                        "workspaceId": ws.id,
                    }));
                }
            }
        }
    }
    Ok((Status::NO_CONTENT, [(axum::http::header::ETAG, tag)]).into_response())
}
