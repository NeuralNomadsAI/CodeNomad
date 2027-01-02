use super::archive::{SessionArchiveRead, SessionField};
use crate::http::Http;
use std::{collections::HashMap, sync::atomic::Ordering};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionMeta {
    pub directory: String,
    pub updated: u64,
    pub created: u64,
}

#[derive(Default)]
pub(in crate::http) struct SessionMetaStore {
    pub(super) by_project: HashMap<String, HashMap<String, SessionMeta>>,
    pub(super) total: usize,
}

impl Http {
    /// Record session directory and updated timestamp observed while decoding session pages.
    pub fn record_session_meta(
        &self,
        project_id: &str,
        entries: impl IntoIterator<Item = (String, String, u64)>,
    ) -> bool {
        self.record_session_meta_at(
            project_id,
            &self.begin_session_archive_read(),
            entries
                .into_iter()
                .map(|(session_id, directory, updated)| (session_id, directory, updated, 0)),
        )
    }

    /// Record session directory, updated timestamp, and creation timestamp.
    pub fn record_session_meta_with_times(
        &self,
        project_id: &str,
        entries: impl IntoIterator<Item = (String, String, u64, u64)>,
    ) -> bool {
        self.record_session_meta_at(project_id, &self.begin_session_archive_read(), entries)
    }

    pub(crate) fn record_session_meta_at(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        entries: impl IntoIterator<Item = (String, String, u64, u64)>,
    ) -> bool {
        const MAX_SESSION_META: usize = 65_536;
        let Some(mut archive) = self.session_read_guard(read) else {
            return false;
        };
        let mut store = self.6.session_meta.lock().unwrap();
        let mut changed = false;
        for (session_id, directory, updated, created) in entries {
            if !archive.observe(read.version, project_id, &session_id, SessionField::Meta) {
                continue;
            }
            if let Some(existing) = store
                .by_project
                .get_mut(project_id)
                .and_then(|map| map.get_mut(&session_id))
            {
                if created > 0 && existing.created == 0 {
                    existing.created = created;
                    changed = true;
                }
                if !directory.is_empty() && existing.directory.is_empty() {
                    existing.directory = directory;
                    changed = true;
                } else if updated >= existing.updated
                    && !directory.is_empty()
                    && existing.directory != directory
                {
                    existing.directory = directory;
                    changed = true;
                }
                if updated < existing.updated {
                    continue;
                }
                if updated > existing.updated {
                    existing.updated = updated;
                    changed = true;
                }
                if created > 0 && existing.created != created {
                    existing.created = created;
                    changed = true;
                }
            } else if store.total < MAX_SESSION_META {
                store
                    .by_project
                    .entry(project_id.to_owned())
                    .or_default()
                    .insert(
                        session_id,
                        SessionMeta {
                            directory,
                            updated,
                            created,
                        },
                    );
                store.total += 1;
                changed = true;
            }
        }
        if changed {
            self.6.session_meta_version.fetch_add(1, Ordering::Relaxed);
        }
        changed
    }

    pub fn session_directory(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .and_then(|map| map.get(session_id))
            .filter(|m| !m.directory.is_empty())
            .map(|m| m.directory.clone())
    }

    pub fn session_updated(&self, project_id: &str, session_id: &str) -> u64 {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .and_then(|map| map.get(session_id))
            .map_or(0, |m| m.updated)
    }

    /// Snapshots non-zero `updated` timestamps for `ids` in `project_id` under one lock.
    pub fn session_updated_for_ids<'a>(
        &self,
        project_id: &str,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> HashMap<String, u64> {
        let store = self.6.session_meta.lock().unwrap();
        let Some(project) = store.by_project.get(project_id) else {
            return HashMap::new();
        };
        let mut out = HashMap::new();
        for id in ids {
            if let Some(meta) = project.get(id)
                && meta.updated > 0
            {
                out.insert(id.to_owned(), meta.updated);
            }
        }
        out
    }

    /// Snapshot effective family activity (`latestUpdated` over unarchived descendants, matching
    /// Solid `projectUnarchivedSessionThreads`) for every known session in `project_id` with one
    /// lock per map instead of per-row locking.
    pub fn session_activity_map(&self, project_id: &str) -> std::collections::HashMap<String, u64> {
        let mut activity: std::collections::HashMap<String, u64> = {
            let meta = self.6.session_meta.lock().unwrap();
            meta.by_project
                .get(project_id)
                .map(|map| {
                    map.iter()
                        .filter_map(|(sid, m)| (m.updated > 0).then(|| (sid.clone(), m.updated)))
                        .collect()
                })
                .unwrap_or_default()
        };
        let archived: std::collections::HashSet<String> = self
            .6
            .archived_sessions
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        let parent_of: std::collections::HashMap<String, (String, u64)> = {
            let all = self.6.session_children.lock().unwrap();
            let Some(project) = all.get(project_id) else {
                return activity;
            };
            project
                .by_parent
                .iter()
                .flat_map(|(parent_id, siblings)| {
                    siblings
                        .iter()
                        .map(move |child| (child.id.clone(), (parent_id.clone(), child.updated)))
                })
                .collect()
        };
        for (child_id, (_, child_updated)) in &parent_of {
            if archived.contains(child_id) {
                continue;
            }
            let effective = activity
                .get(child_id)
                .copied()
                .unwrap_or(0)
                .max(*child_updated);
            if effective == 0 {
                continue;
            }
            let mut cursor = child_id.as_str();
            let mut hops = 0usize;
            while let Some((parent_id, _)) = parent_of.get(cursor) {
                if hops >= 64 || parent_id == cursor {
                    break;
                }
                hops += 1;
                if archived.contains(parent_id) {
                    break;
                }
                let entry = activity.entry(parent_id.clone()).or_insert(0);
                if effective > *entry {
                    *entry = effective;
                }
                cursor = parent_id.as_str();
            }
        }
        activity
    }
}

#[cfg(test)]
mod tests {
    use super::Http;

    #[test]
    fn session_updated_for_ids_skips_zero_missing_and_unknown_projects() {
        let http = Http::new().unwrap();
        http.record_session_meta(
            "ws",
            [
                ("zero".into(), "/repo".into(), 0),
                ("live".into(), "/repo".into(), 420),
                ("other".into(), "/repo".into(), 999),
            ],
        );
        assert_eq!(
            http.session_updated_for_ids("ws", ["zero", "live", "missing"]),
            [("live".into(), 420)].into()
        );
        assert!(http.session_updated_for_ids("unknown", ["live"]).is_empty());
    }
}
