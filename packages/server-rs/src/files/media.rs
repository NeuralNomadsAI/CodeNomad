//! Seekable playback uses the same opened files as the document reader. Never load a film
//! into the JSON preview or hold the reader permit while a player is paused.
use super::{Input, content, links, root, select, unavailable, workspace_path};
use crate::{Error, Shared, fs_util::invalid};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use std::{
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Seek, SeekFrom},
    ops::Range,
};
use tokio::io::AsyncReadExt;

#[derive(serde::Deserialize)]
pub(super) struct Media {
    #[serde(flatten)]
    file: Input,
    version: Option<String>,
}

pub(super) async fn workspace(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<Media>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let w = select(&app, &id, &q.file).await?;
    let name = q.file.path.ok_or_else(invalid)?;
    let path = workspace_path(&w.path, &name, false)?;
    let _slot = app.file_reader.acquire().await.map_err(|_| unavailable())?;
    let response = tokio::task::spawn_blocking(move || {
        root(&w)?;
        let file = links::open(&w.path, &path, usize::MAX)?.ok_or_else(unavailable)?;
        serve(file, &name, q.version, &headers).map_err(|_| unavailable())
    })
    .await
    .map_err(|_| unavailable())??;
    app.workspace(&id)?;
    Ok(response)
}

pub(super) async fn host(
    State(app): State<Shared>,
    Query(q): Query<Media>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let name = q.file.path.ok_or_else(invalid)?;
    let _slot = app.file_reader.acquire().await.map_err(|_| unavailable())?;
    let owner = app.clone();
    tokio::task::spawn_blocking(move || match content::open_host(&owner, &name, usize::MAX) {
        Ok(file) => serve(file, &name, q.version, &headers).map_err(|_| unavailable()),
        Err(response) => Ok(response),
    })
    .await
    .map_err(|_| unavailable())?
}

fn serve(mut file: File, path: &str, version: Option<String>, headers: &HeaderMap) -> io::Result<Response> {
    let meta = file.metadata()?;
    let len = meta.len();
    // Pin successive seeks to the opened file and revision without hashing gigabytes.
    let mut tag = DefaultHasher::new();
    same_file::Handle::from_file(file.try_clone()?)?.hash(&mut tag);
    (len, meta.modified()?).hash(&mut tag);
    let tag = format!("\"{:x}\"", tag.finish());
    if version.is_some_and(|expected| expected != tag) {
        return Ok(Status::PRECONDITION_FAILED.into_response());
    }
    if headers.get(header::IF_NONE_MATCH).is_some_and(|value| value == tag.as_str()) {
        return Ok((Status::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    let mut response = Response::builder()
        .header(header::ETAG, tag)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::CONTENT_TYPE, mime(path))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox");
    let range = if let Some(value) = headers.get(header::RANGE) {
        let Some(range) = value.to_str().ok().and_then(|v| byte_range(v, len)) else {
            return Ok(
                (Status::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{len}"))]).into_response()
            );
        };
        response = response
            .status(Status::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {}-{}/{len}", range.start, range.end - 1));
        file.seek(SeekFrom::Start(range.start))?;
        range
    } else {
        0..len
    };
    let size = range.end - range.start;
    let stream = tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(size), 64 * 1024);
    response.header(header::CONTENT_LENGTH, size).body(Body::from_stream(stream)).map_err(io::Error::other)
}

fn byte_range(value: &str, len: u64) -> Option<Range<u64>> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let start = if a.is_empty() { len.saturating_sub(b.parse().ok()?) } else { a.parse().ok()? };
    let end = if a.is_empty() || b.is_empty() { len } else { b.parse::<u64>().ok()?.saturating_add(1).min(len) };
    (start < end).then_some(start..end)
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "ogv" => "video/ogg",
        "mpeg" | "mpg" => "video/mpeg",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "3gp" | "3gpp" => "video/3gpp",
        _ => "application/octet-stream",
    }
}
