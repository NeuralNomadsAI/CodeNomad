use super::{
    Change, Commit, CommitFile, Details, GitError, Page, Status, StatusInventory, Worktree,
    wire::{
        INVENTORY_BYTES, field, flag, optional, original_path, read, read_response,
        response_relative, rows, sha,
    },
};
use crate::{backend::Backend, history::Result};
use serde_json::Value;
use std::collections::HashSet;

impl Backend {
    pub async fn git_hide_whitespace(&self) -> Result<bool> {
        let data = read(
            self.client
                .get(format!("{}api/storage/config/ui", self.base)),
            INVENTORY_BYTES,
        )
        .await?;
        match &data["settings"]["hideDiffWhitespaceChanges"] {
            Value::Bool(hide) => Ok(*hide),
            Value::Null => Ok(true),
            _ => Err(GitError::UnexpectedResponse.into()),
        }
    }

    pub async fn git_status(
        &self,
        tree: &Worktree,
        hide_whitespace: bool,
    ) -> Result<StatusInventory> {
        let mut request = self
            .client
            .get(self.git_tree_route(&tree.slug, &["git-status"])?);
        if hide_whitespace {
            request = request.query(&[("hideWhitespace", "1")]);
        }
        let response = request.send().await?;
        let truncated = response
            .headers()
            .contains_key("x-codenomad-git-status-truncated");
        let data = read_response(response, INVENTORY_BYTES).await?;
        let mut seen = HashSet::new();
        let rows = rows(&data, 8192)?
            .iter()
            .map(|row| {
                let path = field(row, "path")?;
                response_relative(&path, &tree.directory)?;
                if !seen.insert(path.clone()) {
                    return Err(GitError::UnexpectedResponse.into());
                }
                let staged = change(row, "stagedStatus", "stagedAdditions", "stagedDeletions")?;
                let unstaged = change(
                    row,
                    "unstagedStatus",
                    "unstagedAdditions",
                    "unstagedDeletions",
                )?;
                let whitespace_only = flag(row, "unstagedWhitespaceOnly")?
                    && unstaged
                        .as_ref()
                        .is_some_and(|value| value.kind == "modified")
                    && staged.as_ref().is_none_or(|value| value.kind != "unmerged");
                Ok(Status {
                    path,
                    original_path: original_path(row, &tree.directory)?,
                    staged,
                    unstaged,
                    whitespace_only,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(StatusInventory { rows, truncated })
    }

    pub async fn git_history(&self, slug: &str, previous: Option<(&str, usize)>) -> Result<Page> {
        let mut request = self
            .client
            .get(self.git_tree_route(slug, &["git-history"])?);
        request = if let Some((head, offset)) = previous {
            sha(head, GitError::InvalidRequest)?;
            request.query(&[("offset", offset.to_string().as_str()), ("head", head)])
        } else {
            request.query(&[("offset", "0")])
        };
        let data = read(request, INVENTORY_BYTES).await?;
        let head = optional(&data, "head")?;
        if let Some(head) = &head {
            sha(head, GitError::UnexpectedResponse)?;
        }
        let mut ids = HashSet::new();
        let commits = rows(&data["commits"], 50)?
            .iter()
            .map(|row| {
                let id = field(row, "id")?;
                sha(&id, GitError::UnexpectedResponse)?;
                if !ids.insert(id.clone()) {
                    return Err(GitError::UnexpectedResponse.into());
                }
                Ok(Commit {
                    id,
                    subject: field(row, "subject")?,
                    author: field(row, "author")?,
                    date: field(row, "date")?,
                    refs: field(row, "refs")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let has_more = data["hasMore"]
            .as_bool()
            .ok_or(GitError::UnexpectedResponse)?;
        if (head.is_none() && (!commits.is_empty() || has_more))
            || has_more && commits.is_empty()
            || previous.is_some_and(|(anchor, _)| head.as_deref() != Some(anchor))
            || previous.is_none() && commits.first().map(|item| &item.id) != head.as_ref()
        {
            return Err(GitError::UnexpectedResponse.into());
        }
        Ok(Page {
            head,
            commits,
            has_more,
        })
    }

    pub async fn git_commit_details(&self, tree: &Worktree, commit: &str) -> Result<Details> {
        sha(commit, GitError::InvalidRequest)?;
        let data = read(
            self.client
                .get(self.git_tree_route(&tree.slug, &["git-history", commit])?),
            INVENTORY_BYTES,
        )
        .await?;
        if data["id"].as_str() != Some(commit) {
            return Err(GitError::UnexpectedResponse.into());
        }
        let mut seen = HashSet::new();
        let files = rows(&data["files"], 8192)?
            .iter()
            .map(|row| {
                let path = field(row, "path")?;
                response_relative(&path, &tree.directory)?;
                if !seen.insert(path.clone()) {
                    return Err(GitError::UnexpectedResponse.into());
                }
                Ok(CommitFile {
                    path,
                    original_path: original_path(row, &tree.directory)?,
                    kind: field(row, "status")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Details {
            id: commit.into(),
            message: field(&data, "message")?,
            files,
        })
    }
}

fn change(row: &Value, field: &str, additions: &str, deletions: &str) -> Result<Option<Change>> {
    let Some(kind) = optional(row, field)? else {
        return Ok(None);
    };
    if !matches!(
        kind.as_str(),
        "added" | "modified" | "deleted" | "renamed" | "copied" | "untracked" | "unmerged"
    ) {
        return Err(GitError::UnexpectedResponse.into());
    }
    Ok(Some(Change {
        kind,
        additions: row[additions]
            .as_u64()
            .ok_or(GitError::UnexpectedResponse)?,
        deletions: row[deletions]
            .as_u64()
            .ok_or(GitError::UnexpectedResponse)?,
    }))
}
