use super::{GitError, Refusal};
use crate::http::RequestBuilder;
use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    files::git_relative,
    history::{Result, valid_id},
};
use reqwest::Url;
use serde_json::Value;

pub(super) const INVENTORY_BYTES: usize = 8 * 1024 * 1024;
pub(super) const DIFF_BYTES: usize = 32 * 1024 * 1024;

impl Backend {
    pub(super) fn git_route(&self, segments: &[&str]) -> Result<Url> {
        if !valid_id(&self.workspace) {
            return Err(GitError::InvalidRequest.into());
        }
        let mut url = Url::parse(&self.base).map_err(|_| GitError::InvalidRequest)?;
        url.path_segments_mut()
            .map_err(|_| GitError::InvalidRequest)?
            .pop_if_empty()
            .extend(["api", "workspaces", &self.workspace])
            .extend(segments.iter().copied());
        Ok(url)
    }

    pub(super) fn git_tree_route(&self, slug: &str, tail: &[&str]) -> Result<Url> {
        if !valid_slug(slug) {
            return Err(GitError::InvalidRequest.into());
        }
        let mut url = self.git_route(&["worktrees", slug])?;
        url.path_segments_mut()
            .map_err(|_| GitError::InvalidRequest)?
            .extend(tail.iter().copied());
        Ok(url)
    }
}

pub(super) async fn read(request: RequestBuilder, limit: usize) -> Result<Value> {
    read_response(request.send().await?, limit).await
}

pub(super) async fn read_response(response: reqwest::Response, limit: usize) -> Result<Value> {
    if response.status().is_success() {
        return read_json_limited(response, limit).await.map_err(|error| {
            if error.is::<OversizedResponse>() {
                GitError::OversizedContent.into()
            } else if error.is::<serde_json::Error>() {
                GitError::UnexpectedResponse.into()
            } else {
                error
            }
        });
    }
    let status = response.status().as_u16();
    let data = read_json_limited(response, 64 * 1024)
        .await
        .unwrap_or(Value::Null);
    let message = data["error"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| {
            data["message"]
                .as_str()
                .map(str::trim)
                .filter(|m| !m.is_empty())
        })
        .map(str::to_owned);
    Err(Refusal::new(status, data["code"].as_str().map(str::to_owned), message).into())
}

pub(super) async fn acknowledge(request: RequestBuilder) -> Result<()> {
    let value = read(request, 64 * 1024).await.map_err(|error| {
        if matches!(
            error.downcast_ref::<GitError>(),
            Some(GitError::OversizedContent | GitError::UnexpectedResponse)
        ) {
            GitError::UnconfirmedMutation.into()
        } else {
            error
        }
    })?;
    if value["ok"] == true {
        Ok(())
    } else {
        Err(GitError::UnconfirmedMutation.into())
    }
}

pub(super) fn valid_slug(slug: &str) -> bool {
    !matches!(slug, "" | "." | "..") && slug.len() <= 200 && !slug.chars().any(char::is_control)
}

pub(super) fn sha(value: &str, error: GitError) -> Result<()> {
    if matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(())
    } else {
        Err(error.into())
    }
}

pub(crate) fn exact_path(path: &str, directory: &str) -> Result<()> {
    git_relative(path, directory).map_err(|_| GitError::InvalidRequest.into())
}

pub(super) fn response_relative(path: &str, directory: &str) -> Result<()> {
    git_relative(path, directory).map_err(|_| GitError::UnexpectedResponse.into())
}

pub(super) fn rows(value: &Value, limit: usize) -> Result<&[Value]> {
    value
        .as_array()
        .filter(|items| items.len() <= limit)
        .map(Vec::as_slice)
        .ok_or_else(|| GitError::UnexpectedResponse.into())
}

pub(super) fn field(value: &Value, name: &str) -> Result<String> {
    optional(value, name)?.ok_or_else(|| GitError::UnexpectedResponse.into())
}

pub(super) fn optional(value: &Value, name: &str) -> Result<Option<String>> {
    match &value[name] {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value.clone())),
        _ => Err(GitError::UnexpectedResponse.into()),
    }
}

pub(super) fn flag(value: &Value, name: &str) -> Result<bool> {
    match &value[name] {
        Value::Null => Ok(false),
        Value::Bool(value) => Ok(*value),
        _ => Err(GitError::UnexpectedResponse.into()),
    }
}

pub(super) fn original_path(row: &Value, directory: &str) -> Result<Option<String>> {
    let path = optional(row, "originalPath")?;
    if let Some(path) = &path {
        response_relative(path, directory)?;
    }
    Ok(path)
}
