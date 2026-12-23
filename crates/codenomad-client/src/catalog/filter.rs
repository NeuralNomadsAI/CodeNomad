//! Session filtering across a project's checkouts, one read per call, and search result publication.
use super::{Backend, LocationUnavailable, Member, Project, Result, inventory, sessions::Source};
use std::collections::{HashSet, VecDeque};

const FILTER_DIRECTORY_CONCURRENCY: usize = 8;
/// Next pages one search may follow.
const FILTER_MAX_PAGES: usize = 999;

/// The streams left to read, each with the cursor of its next page.
type Streams = VecDeque<(Source, Option<String>)>;

#[derive(Clone, Default)]
pub struct FilterCursor {
    streams: Streams,
    /// Set after the first folder: the project's other streams are still to be worked out.
    expand: bool,
    seen: HashSet<String>,
}

impl FilterCursor {
    #[doc(hidden)]
    pub fn fixture_next() -> Self {
        Self::default()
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

    /// What is left to read once the first folder's page is in: `first` is its next one.
    async fn other_streams(
        &self,
        project: &Project,
        directory: Option<&str>,
        first: Option<(Source, Option<String>)>,
    ) -> Result<Streams> {
        let (checkouts, git) = self.checkouts(project, false).await?;
        let native = if git {
            self.native_project(project).await?
        } else {
            None
        };
        let folder = directory.unwrap_or(&project.path);
        let Some(id) = native else {
            let others = checkouts
                .into_iter()
                .filter(|other| directory.is_none() && !crate::server_path::same(other, folder));
            let others = others.map(|other| (Source::Directory(other), None));
            return Ok(others.chain(first).collect());
        };
        // One project-wide read reaches every checkout and its subfolders. It holds the
        // rest of the first folder, but for what OpenCode files under no project, which
        // it does not hold for any other checkout either: those are read last.
        let elsewhere: Vec<_> = checkouts
            .iter()
            .filter(|other| directory.is_none() && !crate::server_path::same(other, folder))
            .map(|other| Source::Unfiled(other.clone()))
            .collect();
        let unfiled = first.map(|_| Source::Unfiled(folder.into()));
        let project_wide = Source::Project {
            id,
            checkouts: checkouts.into(),
            selected: directory.map(str::to_owned),
        };
        let streams = unfiled.into_iter().chain([project_wide]).chain(elsewhere);
        Ok(streams.map(|source| (source, None)).collect())
    }

    /// One read of a search: the selected folder, or the project's own, comes first so
    /// that rows show at once. Call again with `next` until there is none.
    pub async fn filter_sessions(
        &self,
        project: &Project,
        query: Option<&str>,
        directory: Option<&str>,
        archived: Option<bool>,
        continuation: Option<FilterCursor>,
    ) -> Result<FilterPage> {
        if query.is_some_and(|query| query.is_empty() || query.len() > 4096) {
            return Err("invalid session search query".into());
        }
        let first = continuation.is_none();
        let mut next = continuation.unwrap_or_else(|| {
            let folder = directory.unwrap_or(&project.path).to_owned();
            FilterCursor {
                streams: [(Source::Directory(folder), None)].into(),
                ..FilterCursor::default()
            }
        });
        if std::mem::take(&mut next.expand) {
            let rest = next.streams.pop_front();
            next.streams = self.other_streams(project, directory, rest).await?;
        }
        // Folders read one by one go a wave at a time; the project-wide read goes alone.
        let folders = next
            .streams
            .iter()
            .take(FILTER_DIRECTORY_CONCURRENCY)
            .take_while(|(source, _)| !matches!(source, Source::Project { .. }))
            .count();
        let wave = folders.max(next.streams.len().min(1));
        let batch: Vec<_> = next.streams.drain(..wave).collect();
        let reads = batch.iter().map(|(source, cursor)| {
            self.read_session_page(project, source, query, cursor.as_deref(), false, archived)
        });
        let pages = crate::runtime::join_all(reads.collect()).await;
        let mut rows = Vec::new();
        let mut ids = HashSet::new();
        let mut fresh_directories = None;
        for ((source, _), result) in batch.into_iter().zip(pages) {
            let page = match result {
                Ok(page) => page,
                // An extra look for unfiled conversations: refused, the rest still stands.
                Err(err)
                    if matches!(source, Source::Unfiled(_)) && err.is::<LocationUnavailable>() =>
                {
                    continue;
                }
                Err(err)
                    if directory.is_none()
                        && err.is::<LocationUnavailable>()
                        && self
                            .confirm_linked_directory_removed(
                                project,
                                &source,
                                &mut fresh_directories,
                            )
                            .await =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            };
            rows.extend(page.members.into_iter().filter(|r| {
                !r.session.id.starts_with("ses_cn_schedule_") && ids.insert(r.session.id.clone())
            }));
            let Some(cursor) = page.next else { continue };
            if next.seen.len() >= FILTER_MAX_PAGES || !next.seen.insert(cursor.clone()) {
                return Err("invalid or excessive session search cursors".into());
            }
            // A stream read alone is finished before the next one starts.
            if wave == 1 {
                next.streams.push_front((source, Some(cursor)));
            } else {
                next.streams.push_back((source, Some(cursor)));
            }
        }
        next.expand = first;
        Ok(FilterPage {
            rows,
            next: (next.expand || !next.streams.is_empty()).then_some(next),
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
