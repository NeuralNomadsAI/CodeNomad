use super::{ChildSession, SessionMeta};
use crate::http::Http;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering},
};

#[derive(Default)]
pub(in crate::http) struct InterruptedSessions {
    pub(super) by_project: HashMap<String, HashMap<String, u64>>,
    pub(super) total: usize,
}

// Searches omit interruptions and inventories omit children. Each publication
// supersedes older observations only for the fields it actually carries.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum SessionField {
    Archived,
    Interrupted,
    Child,
    Meta,
}

#[derive(Default)]
pub(in crate::http) struct ArchivedSessions {
    pub(super) by_project: HashMap<String, HashSet<String>>,
    total_flags: usize,
    version: u64,
    pub(super) readers: BTreeSet<u64>,
    // Keep an observation only while an older read could overwrite it.
    observed: HashMap<(String, String, SessionField), u64>,
    pub(super) children_replaced: HashMap<String, u64>,
}

impl ArchivedSessions {
    #[cfg(test)]
    pub(in crate::http) fn total_flags(&self) -> usize {
        self.total_flags
    }

    #[cfg(test)]
    pub(in crate::http) fn project_count(&self) -> usize {
        self.by_project.len()
    }

    pub(super) fn next_version(&mut self) -> u64 {
        self.version += 1;
        self.version
    }

    pub(super) fn observe(
        &mut self,
        version: u64,
        project: &str,
        session: &str,
        field: SessionField,
    ) -> bool {
        let track = self.readers.first().is_some_and(|&oldest| oldest < version);
        if !track && self.observed.is_empty() {
            return true;
        }
        let key = (project.to_owned(), session.to_owned(), field);
        if self.observed.get(&key).is_some_and(|&seen| seen > version) {
            return false;
        }
        if track {
            self.observed.insert(key, version);
        }
        true
    }

    fn update(&mut self, version: u64, project_id: &str, session_id: String, archived: bool) {
        const MAX_ARCHIVED_FLAGS: usize = 65_536;
        if !self.observe(version, project_id, &session_id, SessionField::Archived) {
            return;
        }
        if archived {
            if let Some(flags) = self.by_project.get_mut(project_id) {
                if flags.contains(&session_id) || self.total_flags >= MAX_ARCHIVED_FLAGS {
                    return;
                }
                if flags.insert(session_id) {
                    self.total_flags += 1;
                }
            } else if self.total_flags < MAX_ARCHIVED_FLAGS {
                let mut flags = HashSet::new();
                flags.insert(session_id);
                self.by_project.insert(project_id.to_owned(), flags);
                self.total_flags += 1;
            }
        } else if let Some(flags) = self.by_project.get_mut(project_id)
            && flags.remove(&session_id)
        {
            self.total_flags = self.total_flags.saturating_sub(1);
            if flags.is_empty() {
                self.by_project.remove(project_id);
            }
        }
    }
}

pub struct SessionArchiveRead {
    cache: Arc<Mutex<ArchivedSessions>>,
    pub(super) version: u64,
}

impl Drop for SessionArchiveRead {
    fn drop(&mut self) {
        let mut archive = self.cache.lock().unwrap();
        let oldest = archive.readers.first() == Some(&self.version);
        archive.readers.remove(&self.version);
        if oldest {
            let next = archive.readers.first().copied().unwrap_or(u64::MAX);
            archive.observed.retain(|_, version| *version > next);
            archive
                .children_replaced
                .retain(|_, version| *version > next);
        }
    }
}

impl Http {
    /// Record authoritative native `time.archived` flags observed while decoding session pages.
    /// Only archived sessions (`archived == true`) occupy capacity; unarchived sessions clear any
    /// stale entry so thousands of active subsessions never evict or block archived root flags.
    pub(crate) fn record_archived_flags(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        entries: impl IntoIterator<Item = (String, bool)>,
    ) {
        let Some(mut archive) = self.session_read_guard(read) else {
            return;
        };
        for (session_id, archived) in entries {
            archive.update(read.version, project_id, session_id, archived);
        }
        self.6
            .archived_sessions_version
            .fetch_add(1, Ordering::Relaxed);
    }

    // Keep this guard through publication, always before the individual table lock.
    pub(super) fn session_read_guard(
        &self,
        read: &SessionArchiveRead,
    ) -> Option<MutexGuard<'_, ArchivedSessions>> {
        (!self.server_identity_mismatch() && Arc::ptr_eq(&self.6.archived_sessions, &read.cache))
            .then(|| self.6.archived_sessions.lock().unwrap())
    }

    pub fn begin_session_archive_read(&self) -> SessionArchiveRead {
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        archive.readers.insert(version);
        SessionArchiveRead {
            cache: self.6.archived_sessions.clone(),
            version,
        }
    }

    pub fn is_session_archived(&self, project_id: &str, session_id: &str) -> bool {
        self.6
            .archived_sessions
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .is_some_and(|flags| flags.contains(session_id))
    }

    pub fn set_session_archived_flag(&self, project_id: &str, session_id: &str, archived: bool) {
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        archive.update(version, project_id, session_id.to_owned(), archived);
        self.6
            .archived_sessions_version
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn archived_sessions_version(&self) -> u64 {
        self.6.archived_sessions_version.load(Ordering::Relaxed)
    }

    pub fn interrupted_sessions_version(&self) -> u64 {
        self.6.interrupted_sessions_version.load(Ordering::Relaxed)
    }

    pub fn session_children_version(&self) -> u64 {
        self.6.session_children_version.load(Ordering::Relaxed)
    }

    pub fn session_meta_version(&self) -> u64 {
        self.6.session_meta_version.load(Ordering::Relaxed)
    }

    /// Snapshot the archived-session set and parent->children map for `project_id` in one lock per
    /// table instead of locking per session row during sidebar tree projection.
    pub fn project_session_tree_snapshot(
        &self,
        project_id: &str,
    ) -> (HashSet<String>, HashMap<String, Vec<ChildSession>>) {
        let archived = self
            .6
            .archived_sessions
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        let children = self
            .6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .map(|project| project.by_parent.clone())
            .unwrap_or_default();
        (archived, children)
    }

    /// Snapshot archived flags, parent->children edges, and session metadata for `project_id`
    /// in one lock per table for sidebar search/filter projection.
    pub fn project_session_filter_snapshot(
        &self,
        project_id: &str,
    ) -> (
        HashSet<String>,
        HashMap<String, Vec<ChildSession>>,
        HashMap<String, SessionMeta>,
    ) {
        let (archived, children) = self.project_session_tree_snapshot(project_id);
        let meta = self
            .6
            .session_meta
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        (archived, children, meta)
    }

    pub fn remove_session_archived_flag(&self, project_id: &str, session_id: &str) {
        self.set_session_archived_flag(project_id, session_id, false);
    }

    /// Record authoritative native `outcome == "interrupted"` idle boundaries observed while
    /// decoding session pages. Only interrupted sessions occupy capacity; non-interrupted
    /// sessions remove stale entries so settled/succeeded runs never keep a stale badge.
    pub(crate) fn record_interrupted_outcomes(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        entries: impl IntoIterator<Item = (String, Option<u64>)>,
    ) {
        const MAX_INTERRUPTED: usize = 65_536;
        let Some(mut archive) = self.session_read_guard(read) else {
            return;
        };
        let mut store_guard = self.6.interrupted_sessions.lock().unwrap();
        let store = &mut *store_guard;
        let mut changed = false;
        for (session_id, boundary) in entries {
            if !archive.observe(
                read.version,
                project_id,
                &session_id,
                SessionField::Interrupted,
            ) {
                continue;
            }
            if let Some(idle_boundary) = boundary {
                let exists = store
                    .by_project
                    .get(project_id)
                    .is_some_and(|map| map.contains_key(&session_id));
                if exists || store.total < MAX_INTERRUPTED {
                    let prev = store
                        .by_project
                        .entry(project_id.to_owned())
                        .or_default()
                        .insert(session_id, idle_boundary);
                    if prev.is_none() {
                        store.total += 1;
                    }
                    if prev != Some(idle_boundary) {
                        changed = true;
                    }
                }
            } else if let Some(map) = store.by_project.get_mut(project_id)
                && map.remove(&session_id).is_some()
            {
                store.total = store.total.saturating_sub(1);
                if map.is_empty() {
                    store.by_project.remove(project_id);
                }
                changed = true;
            }
        }
        if changed {
            self.6
                .interrupted_sessions_version
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn has_interrupted_sessions(&self, project_id: &str) -> bool {
        self.6
            .interrupted_sessions
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .is_some_and(|map| !map.is_empty())
    }

    pub fn session_interrupted_boundary(&self, project_id: &str, session_id: &str) -> Option<u64> {
        self.6
            .interrupted_sessions
            .lock()
            .unwrap()
            .by_project
            .get(project_id)
            .and_then(|map| map.get(session_id))
            .copied()
    }

    pub fn set_session_interrupted_boundary(
        &self,
        project_id: &str,
        session_id: &str,
        boundary: Option<u64>,
    ) {
        self.record_interrupted_outcomes(
            project_id,
            &self.begin_session_archive_read(),
            [(session_id.to_owned(), boundary)],
        );
    }
}
