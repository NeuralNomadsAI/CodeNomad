//! Session filtering across a project's checkouts and search result publication.
use super::{Backend, LocationUnavailable, Member, Project, Result, inventory, sessions::Source};

const FILTER_DIRECTORY_CONCURRENCY: usize = 8;
const FILTER_MAX_BATCHES_PER_CALL: usize = 32;
/// Cursors one stream may follow: a whole project needs more than one of its folders.
const FOLDER_PAGES: usize = 128;
const PROJECT_PAGES: usize = 999;

#[derive(Clone)]
pub struct FilterCursor {
    sources: std::collections::VecDeque<Source>,
    pending_cursors: std::collections::VecDeque<(Source, String)>,
    cursor: Option<String>,
    seen: std::collections::HashSet<String>,
}

impl FilterCursor {
    #[doc(hidden)]
    pub fn fixture_next() -> Self {
        Self {
            sources: std::collections::VecDeque::new(),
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
        source: &Source,
        wave_fresh_dirs: &mut Option<Vec<String>>,
    ) -> bool {
        let Source::Directory(directory) = source else {
            return false;
        };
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

    /// The streams that hold the project's conversations, or those of the `directory` checkout.
    async fn search_sources(
        &self,
        project: &Project,
        directory: Option<&str>,
    ) -> Result<std::collections::VecDeque<Source>> {
        let (checkouts, git) = self.checkouts(project, false).await?;
        let native = if git {
            self.native_project(project).await?
        } else {
            None
        };
        Ok(match (native, directory) {
            // One project-wide read reaches every checkout and its subfolders; the other
            // adds what OpenCode files under no project, as the project list does.
            (Some(id), _) => [
                Source::Unfiled(directory.unwrap_or(&project.path).into()),
                Source::Project {
                    id,
                    checkouts: checkouts.into(),
                    selected: directory.map(str::to_owned),
                },
            ]
            .into(),
            (None, Some(directory)) => [Source::Directory(directory.into())].into(),
            (None, None) => checkouts.into_iter().map(Source::Directory).collect(),
        })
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
                sources: self.search_sources(project, directory).await?,
                pending_cursors: std::collections::VecDeque::new(),
                cursor: None,
                seen: HashSet::new(),
            },
        };
        let project_wide = matches!(next.sources.back(), Some(Source::Project { .. }));
        let max_steps = if scoped_directory && !project_wide {
            10
        } else {
            FILTER_MAX_BATCHES_PER_CALL
        };
        for _ in 0..max_steps {
            if next.cursor.is_none()
                && next.sources.is_empty()
                && let Some((source, cursor)) = next.pending_cursors.pop_front()
            {
                next.sources.push_front(source);
                next.seen.clear();
                next.seen.insert(cursor.clone());
                next.cursor = Some(cursor);
            }
            if next.sources.is_empty() {
                break;
            }
            if !scoped_directory && next.cursor.is_none() && next.sources.len() > 2 {
                let mut batch = Vec::with_capacity(FILTER_DIRECTORY_CONCURRENCY);
                while batch.len() < FILTER_DIRECTORY_CONCURRENCY {
                    let Some(source) = next.sources.pop_front() else {
                        break;
                    };
                    batch.push(source);
                }
                let fetches: Vec<_> = batch
                    .iter()
                    .map(|source| {
                        self.read_session_page(project, source, query, None, false, archived)
                    })
                    .collect();
                let pages = crate::runtime::join_all(fetches).await;
                let mut wave_fresh_dirs: Option<Vec<String>> = None;
                for (source, result) in batch.into_iter().zip(pages) {
                    let page = match result {
                        Ok(page) => page,
                        Err(err)
                            if err.is::<LocationUnavailable>()
                                && self
                                    .confirm_linked_directory_removed(
                                        project,
                                        &source,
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
                        next.pending_cursors.push_back((source, cursor));
                    }
                }
                if rows.len() >= 200 {
                    break;
                }
                continue;
            }
            let Some(source) = next.sources.front().cloned() else {
                break;
            };
            let page = match self
                .read_session_page(
                    project,
                    &source,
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
                            .confirm_linked_directory_removed(project, &source, &mut None)
                            .await =>
                {
                    next.sources.pop_front();
                    next.seen.clear();
                    next.cursor = None;
                    continue;
                }
                Err(_) if next.cursor.is_none() && matches!(source, Source::Unfiled(_)) => {
                    // As the project list does: read the whole folder if this is refused.
                    if let Some(Source::Unfiled(dir)) = next.sources.pop_front() {
                        next.sources.push_front(Source::Directory(dir));
                    }
                    continue;
                }
                Err(err) => return Err(err),
            };
            rows.extend(page.members.into_iter().filter(|r| {
                !r.session.id.starts_with("ses_cn_schedule_") && ids.insert(r.session.id.clone())
            }));
            if let Some(cursor) = page.next {
                let pages = match source {
                    Source::Project { .. } => PROJECT_PAGES,
                    _ => FOLDER_PAGES,
                };
                if next.seen.len() >= pages || !next.seen.insert(cursor.clone()) {
                    return Err("invalid or excessive session search cursors".into());
                }
                next.cursor = Some(cursor);
            } else {
                next.sources.pop_front();
                next.seen.clear();
                next.cursor = None;
            }
            if !scoped_directory && !project_wide && rows.len() >= 200 && next.cursor.is_none() {
                break;
            }
        }
        Ok(FilterPage {
            rows,
            next: (!next.sources.is_empty() || !next.pending_cursors.is_empty()).then_some(next),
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
