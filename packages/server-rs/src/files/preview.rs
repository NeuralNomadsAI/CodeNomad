//! `GET /api/workspaces/:id/files/preview`: base64 file contents and version ETag.
use super::{Input, MAX, links, root, select, unavailable, version, workspace_path};
use crate::{Error, Shared, fs_util::invalid};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

/// `GET files/preview`: the base64 contents and version of a project file.
pub async fn preview(
    State(app): State<Shared>,
    Route(id): Route<String>,
    Query(q): Query<Input>,
) -> Result<Response, Error> {
    let w = select(&app, &id, &q).await?;
    let key = q.path.as_deref().ok_or_else(invalid)?;
    let p = workspace_path(&w.path, key, false)?;
    let _slot = app.file_reader.acquire().await.unwrap();
    let w_read = w.clone();
    let p_read = p.clone();
    let (tag, contents) = tokio::task::spawn_blocking(move || -> Result<(String, String), Error> {
        root(&w_read)?;
        let bytes = links::read(&w_read.path, &p_read, MAX)?.ok_or_else(unavailable)?;
        let tag = version(&bytes);
        let contents = STANDARD.encode(&bytes);
        Ok((tag, contents))
    })
    .await
    .map_err(|_| unavailable())??;
    app.workspace(&id)?;
    Ok((
        [(axum::http::header::ETAG, tag.clone())],
        Json(json!({"workspaceId":id,"relativePath":key,"contents":contents,"encoding":"base64","version":tag})),
    )
        .into_response())
}
