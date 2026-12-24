//! Session pagination and worktree directory discovery.
use super::{
    Backend, LocationUnavailable, Project, Result, Session, Sessions, inventory, read_json,
    require_success,
};
use std::sync::Arc;

const MAX_WORKTREE_INVENTORY: usize = 4096;
const WORKTREE_INVENTORY_BYTES: usize = 8 * 1024 * 1024;

/// Match Solid `projectSessionFamilies` ("activity"): updated desc, then id desc.
pub(super) fn sort_root_sessions(sessions: &mut [(u64, Session)]) {
    sessions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
}

/// What one stream of conversation pages lists.
#[derive(Clone)]
pub(super) enum Source {
    Directory(String),
    /// Those of a folder of a Git project that OpenCode files under no project.
    Unfiled(String),
    /// The native project's, from one read whatever their folder. Rows outside
    /// its checkouts, or outside the `selected` one, are left out.
    Project {
        id: String,
        checkouts: Arc<[String]>,
        selected: Option<String>,
    },
}

impl Source {
    /// Holds a page to what this stream may list.
    fn check(&self, members: &mut Vec<inventory::Member>) -> Result<()> {
        match self {
            Source::Directory(directory) | Source::Unfiled(directory) => {
                if members
                    .iter()
                    .any(|member| !crate::server_path::same(&member.directory, directory))
                {
                    return Err("foreign session location".into());
                }
            }
            // The server also admits a link to a checkout, so a folder spelled outside
            // the project is left out rather than failing the whole read.
            Source::Project {
                checkouts,
                selected,
                ..
            } => members.retain(|member| {
                // Worktrees can live inside another checkout: the deepest one holds the folder.
                checkouts
                    .iter()
                    .filter(|root| crate::server_path::within(&member.directory, root))
                    .max_by_key(|root| root.len())
                    .is_some_and(|root| {
                        selected
                            .as_deref()
                            .is_none_or(|selected| crate::server_path::same(root, selected))
                    })
            }),
        }
        Ok(())
    }
}

impl Backend {
    pub async fn sessions(&self, project: &Project, cursor: Option<&str>) -> Result<Sessions> {
        self.session_page(project, &project.path, cursor).await
    }

    pub async fn linked_session_directories(&self, project: &Project) -> Result<Vec<String>> {
        Ok(self
            .session_directories(project)
            .await?
            .into_iter()
            .skip(1)
            .collect())
    }

    pub async fn linked_session_page(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
    ) -> Result<Sessions> {
        self.session_page(project, directory, cursor).await
    }

    async fn session_page(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
    ) -> Result<Sessions> {
        // Desktop hosts follow page 1 with a full workspace inventory; web browsers stay on
        // bounded directory pages, so omit `parentID=null` on wasm32 to learn child sessions.
        self.session_page_with_mode(
            project,
            directory,
            cursor,
            cfg!(not(target_arch = "wasm32")),
        )
        .await
    }

    pub(crate) async fn session_page_with_mode(
        &self,
        project: &Project,
        directory: &str,
        cursor: Option<&str>,
        roots_only: bool,
    ) -> Result<Sessions> {
        let archive_read = self.client.begin_session_archive_read();
        let source = Source::Directory(directory.into());
        let page = self
            .read_session_page(project, &source, None, cursor, roots_only, None)
            .await?;
        let mut sessions = vec![];
        for member in &page.members {
            if member.parent.is_none() && !member.session.id.starts_with("ses_cn_schedule_") {
                sessions.push((member.updated, member.session.clone()));
            }
        }
        inventory::record_page_archived(&self.client, &project.id, &page.members, &archive_read);
        inventory::record_page_interrupted(&self.client, &project.id, &page.members, &archive_read);
        inventory::record_page_children(&self.client, &project.id, &page.members, &archive_read);
        inventory::record_page_meta(&self.client, &project.id, &page.members, &archive_read);
        sort_root_sessions(&mut sessions);
        Ok(Sessions {
            rows: sessions.into_iter().map(|(_, row)| row).collect(),
            next: page.next,
        })
    }

    pub(super) async fn read_session_page(
        &self,
        project: &Project,
        source: &Source,
        search: Option<&str>,
        cursor: Option<&str>,
        roots_only: bool,
        archived: Option<bool>,
    ) -> Result<inventory::InventoryPage> {
        let request = self.client.get(format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        ));
        let request = match cursor {
            Some(cursor) => {
                let request = request.query(&[("cursor", cursor), ("limit", "200")]);
                match source {
                    // The proxy authorizes the location before forwarding the cursor.
                    Source::Directory(directory) | Source::Unfiled(directory)
                        if !crate::server_path::same(directory, &project.path) =>
                    {
                        request.query(&[("directory", directory)])
                    }
                    _ => request,
                }
            }
            None => {
                let request = match source {
                    Source::Directory(directory) => request.query(&[("directory", directory)]),
                    Source::Unfiled(directory) => {
                        request.query(&[("project", "global"), ("directory", directory)])
                    }
                    Source::Project { id, .. } => request.query(&[("project", id)]),
                };
                let request = match search {
                    Some(search) => {
                        request.query(&[("limit", "200"), ("order", "desc"), ("search", search)])
                    }
                    None if roots_only => {
                        request.query(&[("parentID", "null"), ("limit", "200"), ("order", "desc")])
                    }
                    None => request.query(&[("limit", "200"), ("order", "desc")]),
                };
                match archived {
                    Some(archived) => request.query(&[("archived", archived)]),
                    None => request,
                }
            }
        };
        let mark = self.client.sse_hub().begin_undo_read();
        let response = request.send().await?;
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(LocationUnavailable.into());
        }
        let data = read_json(response).await?;
        let mut page = inventory::decode_page(&data)?;
        source.check(&mut page.members)?;
        inventory::record_page_undo(&self.client, &project.id, &data, mark);
        Ok(page)
    }

    pub(super) async fn session_directories(&self, project: &Project) -> Result<Vec<String>> {
        self.session_directories_with_fresh(project, false).await
    }

    pub(super) async fn session_directories_with_fresh(
        &self,
        project: &Project,
        fresh: bool,
    ) -> Result<Vec<String>> {
        Ok(self.checkouts(project, fresh).await?.0)
    }

    /// The folders of the project's checkouts, and whether Git lists them.
    pub(super) async fn checkouts(
        &self,
        project: &Project,
        fresh: bool,
    ) -> Result<(Vec<String>, bool)> {
        let url = if fresh {
            format!(
                "{}api/workspaces/{}/worktrees?fresh=true",
                self.base, project.id
            )
        } else {
            format!("{}api/workspaces/{}/worktrees", self.base, project.id)
        };
        let data = crate::backend::read_json_limited(
            require_success(self.client.get(url).send().await?)?,
            WORKTREE_INVENTORY_BYTES,
        )
        .await?;
        if fresh
            && (data["isGitRepo"].as_bool() != Some(true)
                || data["gitAvailable"].as_bool() == Some(false))
        {
            return Err("inconclusive worktree inventory".into());
        }
        let trees = data["worktrees"]
            .as_array()
            .filter(|trees| trees.len() <= MAX_WORKTREE_INVENTORY)
            .ok_or("invalid worktree inventory")?;
        let mut directories = vec![project.path.clone()];
        for tree in trees {
            if tree["nestedFolderMissing"].as_bool() == Some(true) {
                continue;
            }
            let directory = tree["serviceDirectory"]
                .as_str()
                .or_else(|| tree["directory"].as_str())
                .filter(|d| crate::server_path::absolute(d))
                .ok_or("invalid worktree directory")?;
            if !directories
                .iter()
                .any(|d| crate::server_path::same(d, directory))
            {
                directories.push(directory.into());
            }
        }
        let git = data["isGitRepo"].as_bool() == Some(true)
            && data["gitAvailable"].as_bool() != Some(false);
        Ok((directories, git))
    }
}
