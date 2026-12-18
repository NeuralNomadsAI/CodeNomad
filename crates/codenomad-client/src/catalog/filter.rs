//! Multi-directory session filtering and search result publication.
use super::{Backend, LocationUnavailable, Member, Project, Result, inventory};

const FILTER_DIRECTORY_CONCURRENCY: usize = 8;
const FILTER_MAX_BATCHES_PER_CALL: usize = 32;

#[derive(Clone)]
pub struct FilterCursor {
    directories: std::collections::VecDeque<String>,
    pending_cursors: std::collections::VecDeque<(String, String)>,
    cursor: Option<String>,
    seen: std::collections::HashSet<String>,
}

impl FilterCursor {
    #[doc(hidden)]
    pub fn fixture_next() -> Self {
        Self {
            directories: std::collections::VecDeque::new(),
            pending_cursors: std::collections::VecDeque::new(),
            cursor: Some("fixture-next".into()),
            seen: std::collections::HashSet::new(),
        }
    }
}

pub struct FilterPage {
    pub rows: Vec<Member>,
    pub next: Option<FilterCursor>,
}

impl Backend {
    async fn confirm_linked_directory_removed(
        &self,
        project: &Project,
        directory: &str,
        wave_fresh_dirs: &mut Option<Vec<String>>,
    ) -> bool {
        if crate::server_path::same(directory, &project.path) {
            return false;
        }
        let fresh = match wave_fresh_dirs {
            Some(dirs) => dirs,
            None => match self.session_directories_with_fresh(project, true).await {
                Ok(dirs) => wave_fresh_dirs.insert(dirs),
                Err(_) => return false,
            },
        };
        !fresh
            .iter()
            .any(|known| crate::server_path::same(known, directory))
    }

    pub async fn filter_sessions(
        &self,
        project: &Project,
        query: Option<&str>,
        directory: Option<&str>,
        archived: Option<bool>,
        continuation: Option<FilterCursor>,
    ) -> Result<FilterPage> {
        use std::collections::HashSet;
        if query.is_some_and(|query| query.is_empty() || query.len() > 4096) {
            return Err("invalid session search query".into());
        }
        let scoped_directory = directory.is_some();
        let mut rows = Vec::new();
        let mut ids = HashSet::new();
        let mut next = match continuation {
            Some(cursor) => cursor,
            None => FilterCursor {
                directories: match directory {
                    Some(directory) => vec![directory.to_owned()],
                    None => self.session_directories(project).await?,
                }
                .into(),
                pending_cursors: std::collections::VecDeque::new(),
                cursor: None,
                seen: HashSet::new(),
            },
        };
        let max_steps = if scoped_directory {
            10
        } else {
            FILTER_MAX_BATCHES_PER_CALL
        };
        for _ in 0..max_steps {
            if next.cursor.is_none()
                && next.directories.is_empty()
                && let Some((dir, cursor)) = next.pending_cursors.pop_front()
            {
                next.directories.push_front(dir);
                next.seen.clear();
                next.seen.insert(cursor.clone());
                next.cursor = Some(cursor);
            }
            if next.directories.is_empty() {
                break;
            }
            if !scoped_directory && next.cursor.is_none() && next.directories.len() > 2 {
                let mut batch = Vec::with_capacity(FILTER_DIRECTORY_CONCURRENCY);
                while batch.len() < FILTER_DIRECTORY_CONCURRENCY {
                    let Some(dir) = next.directories.pop_front() else {
                        break;
                    };
                    batch.push(dir);
                }
                let fetches: Vec<_> = batch
                    .iter()
                    .map(|dir| self.read_session_page(project, dir, query, None, false, archived))
                    .collect();
                let pages = crate::runtime::join_all(fetches).await;
                let mut wave_fresh_dirs: Option<Vec<String>> = None;
                for (dir, result) in batch.into_iter().zip(pages) {
                    let page = match result {
                        Ok(page) => page,
                        Err(err)
                            if err.is::<LocationUnavailable>()
                                && self
                                    .confirm_linked_directory_removed(
                                        project,
                                        &dir,
                                        &mut wave_fresh_dirs,
                                    )
                                    .await =>
                        {
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    rows.extend(page.members.into_iter().filter(|r| {
                        !r.session.id.starts_with("ses_cn_schedule_")
                            && ids.insert(r.session.id.clone())
                    }));
                    if let Some(cursor) = page.next {
                        next.pending_cursors.push_back((dir, cursor));
                    }
                }
                if rows.len() >= 200 {
                    break;
                }
                continue;
            }
            let Some(dir) = next.directories.front().cloned() else {
                break;
            };
            let page = match self
                .read_session_page(
                    project,
                    &dir,
                    query,
                    next.cursor.as_deref(),
                    false,
                    archived,
                )
                .await
            {
                Ok(page) => page,
                Err(err)
                    if !scoped_directory
                        && err.is::<LocationUnavailable>()
                        && self
                            .confirm_linked_directory_removed(project, &dir, &mut None)
                            .await =>
                {
                    next.directories.pop_front();
                    next.seen.clear();
                    next.cursor = None;
                    continue;
                }
                Err(err) => return Err(err),
            };
            rows.extend(page.members.into_iter().filter(|r| {
                !r.session.id.starts_with("ses_cn_schedule_") && ids.insert(r.session.id.clone())
            }));
            if let Some(cursor) = page.next {
                if next.seen.len() >= 128 || !next.seen.insert(cursor.clone()) {
                    return Err("invalid or excessive session search cursors".into());
                }
                next.cursor = Some(cursor);
            } else {
                next.directories.pop_front();
                next.seen.clear();
                next.cursor = None;
            }
            if !scoped_directory && rows.len() >= 200 && next.cursor.is_none() {
                break;
            }
        }
        Ok(FilterPage {
            rows,
            next: (!next.directories.is_empty() || !next.pending_cursors.is_empty())
                .then_some(next),
        })
    }

    /// Publish metadata only after the search owner accepts this query's complete result.
    pub fn publish_session_search(
        &self,
        project_id: &str,
        rows: &[inventory::Member],
        archive_read: &crate::http::SessionArchiveRead,
    ) {
        inventory::record_page_archived(&self.client, project_id, rows, archive_read);
        inventory::record_page_children(&self.client, project_id, rows, archive_read);
        inventory::record_page_meta(&self.client, project_id, rows, archive_read);
    }
}
