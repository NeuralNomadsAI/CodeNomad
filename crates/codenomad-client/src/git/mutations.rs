use super::{
    GitError, Section, Worktree,
    wire::{INVENTORY_BYTES, acknowledge, exact_path, read},
};
use crate::{
    backend::Backend,
    catalog::{Project, Sessions},
    history::{Result, valid_id},
};
use serde_json::json;

impl Backend {
    pub async fn git_move_paths(
        &self,
        tree: &Worktree,
        from: Section,
        paths: &[String],
    ) -> Result<()> {
        if paths.is_empty() || paths.len() > 8192 {
            return Err(GitError::InvalidRequest.into());
        }
        for path in paths {
            exact_path(path, &tree.directory)?;
        }
        let route = match from {
            Section::Staged => "git-unstage",
            Section::Unstaged => "git-stage",
        };
        // Backends must support literal paths before accepting ambiguous names.
        let route = if paths
            .iter()
            .any(|path| path.contains('\\') || path.trim() != path)
        {
            self.git_tree_route(&tree.slug, &[route, "literal"])?
        } else {
            self.git_tree_route(&tree.slug, &[route])?
        };
        // An acknowledged prefix is never replayed after a failed batch.
        for paths in path_batches(paths) {
            acknowledge(
                self.client
                    .post(route.clone())
                    .json(&json!({"paths": paths})),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn git_commit(&self, slug: &str, message: &str) -> Result<()> {
        let message = message.trim();
        if message.is_empty() || message.len() > 16_384 || message.contains('\0') {
            return Err(GitError::InvalidRequest.into());
        }
        acknowledge(
            self.client
                .post(self.git_tree_route(slug, &["git-commit"])?)
                .json(&json!({"message":message})),
        )
        .await
    }

    pub async fn git_init(&self, directory: &str) -> Result<()> {
        if !crate::absolute_server_path(directory) {
            return Err(GitError::InvalidRequest.into());
        }
        acknowledge(
            self.client
                .post(self.git_route(&["git-init"])?)
                .json(&json!({"directory":directory})),
        )
        .await
    }

    pub async fn git_init_sessions(&self, tree: &Worktree) -> Result<Sessions> {
        if !valid_id(&self.workspace) || tree.slug != "root" {
            return Err(GitError::InvalidRequest.into());
        }
        let directory = tree.service_directory.as_deref().unwrap_or(&tree.directory);
        let location = read(
            self.client
                .get(format!(
                    "{}workspaces/{}/instance/api/location",
                    self.base, self.workspace
                ))
                .query(&[("location[directory]", directory)]),
            INVENTORY_BYTES,
        )
        .await?;
        if !location["directory"]
            .as_str()
            .is_some_and(|path| crate::same_server_path(path, directory))
            || !location["project"]["id"].as_str().is_some_and(valid_id)
        {
            return Err(GitError::UnexpectedResponse.into());
        }
        self.sessions(
            &Project {
                id: self.workspace.clone(),
                path: directory.into(),
                temporary: false,
            },
            None,
        )
        .await
    }
}

pub(super) fn path_batches(mut paths: &[String]) -> impl Iterator<Item = &[String]> {
    std::iter::from_fn(move || {
        let mut bytes = 0;
        let length = paths
            .iter()
            .take(256)
            .take_while(|path| {
                bytes += path.len();
                bytes <= 16_000
            })
            .count();
        if length == 0 {
            return None;
        }
        let (batch, rest) = paths.split_at(length);
        paths = rest;
        Some(batch)
    })
}
