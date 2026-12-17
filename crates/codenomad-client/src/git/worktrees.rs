use super::{
    GitError, Repository, Worktree, Worktrees,
    wire::{INVENTORY_BYTES, field, flag, optional, read, rows, sha, valid_slug},
};
use crate::{
    backend::Backend,
    history::{Result, valid_id},
};
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::HashSet;

fn placement_members(value: &Value, session: &str) -> Result<Vec<String>> {
    let root = value["rootSessionId"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or(GitError::UnexpectedResponse)?;
    let mut seen = HashSet::new();
    let members = value["sessionIds"]
        .as_array()
        .ok_or(GitError::UnexpectedResponse)?
        .iter()
        .map(|id| {
            id.as_str()
                .filter(|id| valid_id(id) && seen.insert(*id))
                .map(str::to_owned)
                .ok_or_else(|| GitError::UnexpectedResponse.into())
        })
        .collect::<Result<Vec<_>>>()?;
    if !seen.contains(root) || !seen.contains(session) {
        return Err(GitError::UnexpectedResponse.into());
    }
    Ok(members)
}

impl Backend {
    pub async fn placement_activity(&self, directory: &str) -> Result<Value> {
        let mut query = Url::parse(&self.base)?;
        query.query_pairs_mut().append_pair("directory", directory);
        self.control_get(&format!(
            "session/active?{}",
            query.query().unwrap_or_default()
        ))
        .await
    }

    pub async fn place_session(&self, slug: &str) -> Result<Vec<String>> {
        if !valid_id(&self.session) || !valid_slug(slug) {
            return Err(GitError::InvalidRequest.into());
        }
        let result = read(
            self.client
                .post(self.git_route(&["sessions", &self.session, "worktree"])?)
                .json(&json!({"worktreeSlug":slug})),
            256 * 1024,
        )
        .await?;
        if result["worktreeSlug"] != slug {
            return Err(GitError::UnexpectedResponse.into());
        }
        placement_members(&result, &self.session)
    }

    /// Resolve the checkout for a local host action; displayed inventory is not authority.
    pub async fn workspace_checkout(&self, slug: &str) -> Result<String> {
        if slug == "root" {
            let data = read(self.client.get(self.git_route(&[])?), 64 * 1024).await?;
            let path = field(&data, "path")?;
            if crate::absolute_server_path(&path) {
                return Ok(path);
            }
        } else if valid_slug(slug)
            && let Some(tree) = self
                .git_worktrees(true)
                .await?
                .trees
                .into_iter()
                .find(|tree| tree.slug == slug && !tree.missing)
        {
            return Ok(tree.directory);
        }
        Err(GitError::CheckoutUnavailable.into())
    }

    pub async fn git_worktrees(&self, fresh: bool) -> Result<Worktrees> {
        let data = read(
            self.client
                .get(self.git_route(&["worktrees"])?)
                .query(&[("fresh", if fresh { "true" } else { "false" })]),
            INVENTORY_BYTES,
        )
        .await?;
        let repository = match (data["gitAvailable"].as_bool(), data["isGitRepo"].as_bool()) {
            (Some(false), _) => Repository::NoGit,
            (_, Some(true)) => Repository::Git,
            (_, Some(false)) => Repository::Uninitialized,
            _ => Repository::Unknown,
        };
        let mut seen = HashSet::new();
        let mut non_removable = HashSet::new();
        let trees = rows(&data["worktrees"], 4096)?
            .iter()
            .map(|row| {
                let slug = field(row, "slug")?;
                let directory = field(row, "directory")?;
                if !valid_slug(&slug)
                    || !crate::absolute_server_path(&directory)
                    || !seen.insert(slug.clone())
                {
                    return Err(GitError::UnexpectedResponse.into());
                }
                let service_directory = optional(row, "serviceDirectory")?;
                if service_directory
                    .as_deref()
                    .is_some_and(|d| !crate::absolute_server_path(d))
                {
                    return Err(GitError::UnexpectedResponse.into());
                }
                let head = optional(row, "head")?;
                if let Some(head) = &head {
                    sha(head, GitError::UnexpectedResponse)?;
                }
                if row["removable"].as_bool() == Some(false) {
                    non_removable.insert(slug.clone());
                }
                Ok(Worktree {
                    slug,
                    label: optional(row, "label")?,
                    directory,
                    service_directory,
                    branch: optional(row, "branch")?,
                    head,
                    missing: flag(row, "nestedFolderMissing")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if !seen.contains("root") {
            return Err(GitError::UnexpectedResponse.into());
        }
        let default_directory =
            optional(&data, "defaultDirectory")?.filter(|dir| crate::absolute_server_path(dir));
        Ok(Worktrees {
            repository,
            trees,
            default_directory,
            non_removable,
        })
    }
}
