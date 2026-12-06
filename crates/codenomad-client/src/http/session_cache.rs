use super::{Http, MAX_CHILD_SESSIONS, MAX_TRACKED_TIMESTAMPS};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, atomic::Ordering},
};

#[derive(Default)]
pub(super) struct MessageTimestamps {
    values: std::collections::HashMap<(String, String), u64>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageTimestamps {
    fn record(&mut self, session: &str, message_id: &str, created_ms: u64, overwrite: bool) {
        if created_ms == 0 || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = created_ms;
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), created_ms);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<u64> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageAgentMeta {
    pub agent: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
}

impl MessageAgentMeta {
    pub fn is_empty(&self) -> bool {
        self.agent.is_none() && self.model_id.is_none()
    }
}

#[derive(Default)]
pub(super) struct MessageMetaTable {
    values: std::collections::HashMap<(String, String), MessageAgentMeta>,
    order: std::collections::VecDeque<(String, String)>,
}

impl MessageMetaTable {
    fn record(&mut self, session: &str, message_id: &str, meta: MessageAgentMeta, overwrite: bool) {
        if meta.is_empty() || message_id.is_empty() {
            return;
        }
        let key = (session.to_owned(), message_id.to_owned());
        if let Some(existing) = self.values.get_mut(&key) {
            if overwrite {
                *existing = meta;
            } else {
                if existing.agent.is_none() {
                    existing.agent = meta.agent;
                }
                if existing.provider_id.is_none() {
                    existing.provider_id = meta.provider_id;
                }
                if existing.model_id.is_none() {
                    existing.model_id = meta.model_id;
                }
                if existing.variant.is_none() {
                    existing.variant = meta.variant;
                }
            }
            return;
        }
        while self.values.len() >= MAX_TRACKED_TIMESTAMPS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.values.remove(&oldest);
        }
        self.values.insert(key.clone(), meta);
        self.order.push_back(key);
    }

    fn get(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.values
            .get(&(session.to_owned(), message_id.to_owned()))
            .cloned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildSession {
    pub id: String,
    pub title: String,
    pub parent_id: String,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionMeta {
    pub directory: String,
    pub updated: u64,
}

pub(super) type ChildSessionMap =
    std::collections::HashMap<String, std::collections::HashMap<String, Vec<ChildSession>>>;
pub(super) type SessionMetaMap = std::collections::HashMap<(String, String), SessionMeta>;

#[derive(Default)]
pub(super) struct ArchivedSessions {
    flags: HashSet<(String, String)>,
    version: u64,
    readers: BTreeSet<u64>,
    // Keep an observation only while an older read could overwrite it.
    observed: HashMap<(String, String), u64>,
}

impl ArchivedSessions {
    fn next_version(&mut self) -> u64 {
        self.version += 1;
        self.version
    }

    fn update(&mut self, version: u64, project_id: &str, session_id: String, archived: bool) {
        const MAX_ARCHIVED_FLAGS: usize = 65_536;
        let key = (project_id.to_owned(), session_id);
        if self.observed.get(&key).is_some_and(|&seen| seen > version) {
            return;
        }
        if self.readers.first().is_some_and(|&oldest| oldest < version) {
            self.observed.insert(key.clone(), version);
        }
        if archived {
            if self.flags.len() < MAX_ARCHIVED_FLAGS {
                self.flags.insert(key);
            }
        } else {
            self.flags.remove(&key);
        }
    }
}

pub struct SessionArchiveRead {
    cache: Arc<Mutex<ArchivedSessions>>,
    version: u64,
}

impl Drop for SessionArchiveRead {
    fn drop(&mut self) {
        let mut archive = self.cache.lock().unwrap();
        let oldest = archive.readers.first() == Some(&self.version);
        archive.readers.remove(&self.version);
        if oldest {
            match archive.readers.first().copied() {
                Some(next) => archive.observed.retain(|_, version| *version > next),
                None => archive.observed.clear(),
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct PendingScanState {
    pub(crate) cursor: usize,
    pub(crate) pending_splits: Vec<Vec<String>>,
    pub(crate) max_batch_size: Option<usize>,
}

impl Http {
    pub(crate) fn record_message_created(&self, session: &str, message_id: &str, created_ms: u64) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, true);
        }
    }

    pub(crate) fn record_message_created_if_absent(
        &self,
        session: &str,
        message_id: &str,
        created_ms: u64,
    ) {
        if let Ok(mut table) = self.6.message_timestamps.lock() {
            table.record(session, message_id, created_ms, false);
        }
    }

    pub(crate) fn message_created(&self, session: &str, message_id: &str) -> Option<u64> {
        self.6
            .message_timestamps
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }

    pub(crate) fn record_message_meta(
        &self,
        session: &str,
        message_id: &str,
        meta: MessageAgentMeta,
        overwrite: bool,
    ) {
        if let Ok(mut table) = self.6.message_meta.lock() {
            table.record(session, message_id, meta, overwrite);
        }
    }

    pub(crate) fn message_meta(&self, session: &str, message_id: &str) -> Option<MessageAgentMeta> {
        self.6
            .message_meta
            .lock()
            .ok()
            .and_then(|table| table.get(session, message_id))
    }

    /// Record authoritative native `time.archived` flags observed while decoding session pages.
    /// Only archived sessions (`archived == true`) occupy capacity; unarchived sessions clear any
    /// stale entry so thousands of active subsessions never evict or block archived root flags.
    pub(crate) fn record_archived_flags(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        entries: impl IntoIterator<Item = (String, bool)>,
    ) {
        if !Arc::ptr_eq(&self.6.archived_sessions, &read.cache) {
            return;
        }
        let mut archive = self.6.archived_sessions.lock().unwrap();
        for (session_id, archived) in entries {
            archive.update(read.version, project_id, session_id, archived);
        }
        self.6
            .archived_sessions_version
            .fetch_add(1, Ordering::Relaxed);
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
            .flags
            .contains(&(project_id.to_owned(), session_id.to_owned()))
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

    pub fn session_children_version(&self) -> u64 {
        self.6.session_children_version.load(Ordering::Relaxed)
    }

    /// Snapshot the archived-session set and parent->children map for `project_id` in one lock per
    /// table instead of locking per session row during sidebar tree projection.
    pub fn project_session_tree_snapshot(
        &self,
        project_id: &str,
    ) -> (HashSet<String>, HashMap<String, Vec<ChildSession>>) {
        let archived: HashSet<String> = {
            let set = self.6.archived_sessions.lock().unwrap();
            set.flags
                .iter()
                .filter_map(|(pid, sid)| (pid == project_id).then(|| sid.clone()))
                .collect()
        };
        let children = self
            .6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        (archived, children)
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
        entries: impl IntoIterator<Item = (String, Option<u64>)>,
    ) {
        const MAX_INTERRUPTED: usize = 65_536;
        let mut map = self.6.interrupted_sessions.lock().unwrap();
        for (session_id, boundary) in entries {
            let key = (project_id.to_owned(), session_id);
            if let Some(idle_boundary) = boundary {
                if map.len() < MAX_INTERRUPTED || map.contains_key(&key) {
                    map.insert(key, idle_boundary);
                }
            } else {
                map.remove(&key);
            }
        }
    }

    pub fn session_interrupted_boundary(&self, project_id: &str, session_id: &str) -> Option<u64> {
        self.6
            .interrupted_sessions
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .copied()
    }

    pub fn set_session_interrupted_boundary(
        &self,
        project_id: &str,
        session_id: &str,
        boundary: Option<u64>,
    ) {
        const MAX_INTERRUPTED: usize = 65_536;
        let mut map = self.6.interrupted_sessions.lock().unwrap();
        let key = (project_id.to_owned(), session_id.to_owned());
        if let Some(idle_boundary) = boundary {
            if map.len() < MAX_INTERRUPTED || map.contains_key(&key) {
                map.insert(key, idle_boundary);
            }
        } else {
            map.remove(&key);
        }
    }

    /// Record child sessions (`parentID != null`) observed while decoding session pages.
    pub fn record_session_children(
        &self,
        project_id: &str,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        let mut all = self.6.session_children.lock().unwrap();
        let mut total: usize = all
            .values()
            .flat_map(|by_parent| by_parent.values())
            .map(Vec::len)
            .sum();
        let by_parent = all.entry(project_id.to_owned()).or_default();
        let mut touched = std::collections::HashSet::new();
        for child in children {
            let parent_id = child.parent_id.clone();
            let siblings = by_parent.entry(parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                existing.title = child.title;
                existing.updated = existing.updated.max(child.updated);
                touched.insert(parent_id);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                siblings.push(child);
                total += 1;
                touched.insert(parent_id);
            }
        }
        let changed = !touched.is_empty();
        for parent_id in touched {
            if let Some(siblings) = by_parent.get_mut(&parent_id) {
                siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
            }
        }
        by_parent.retain(|_, siblings| !siblings.is_empty());
        if changed {
            self.6
                .session_children_version
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Replace all child sessions recorded for `project_id` with an authoritative workspace projection.
    pub fn replace_session_children(
        &self,
        project_id: &str,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        let mut all = self.6.session_children.lock().unwrap();
        let other_total: usize = all
            .iter()
            .filter(|(pid, _)| pid.as_str() != project_id)
            .flat_map(|(_, by_parent)| by_parent.values())
            .map(Vec::len)
            .sum();
        let mut total = other_total;
        let mut next: std::collections::HashMap<String, Vec<ChildSession>> =
            std::collections::HashMap::new();
        for child in children {
            let siblings = next.entry(child.parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                existing.title = child.title;
                existing.updated = existing.updated.max(child.updated);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                siblings.push(child);
                total += 1;
            }
        }
        for siblings in next.values_mut() {
            siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        }
        next.retain(|_, siblings| !siblings.is_empty());
        if next.is_empty() {
            all.remove(project_id);
        } else {
            all.insert(project_id.to_owned(), next);
        }
        self.6
            .session_children_version
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn session_parent_id(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| {
                by_parent.iter().find_map(|(parent_id, siblings)| {
                    siblings
                        .iter()
                        .any(|row| row.id == session_id)
                        .then(|| parent_id.clone())
                })
            })
    }

    pub fn session_children(&self, project_id: &str, parent_id: &str) -> Vec<ChildSession> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| by_parent.get(parent_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn has_session_children(&self, project_id: &str, parent_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| by_parent.get(parent_id))
            .is_some_and(|rows| !rows.is_empty())
    }

    pub fn session_child_title(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|by_parent| {
                by_parent.values().find_map(|siblings| {
                    siblings
                        .iter()
                        .find(|row| row.id == session_id)
                        .map(|row| row.title.clone())
                })
            })
    }

    pub fn has_session_node(&self, project_id: &str, session_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .is_some_and(|by_parent| {
                by_parent.contains_key(session_id)
                    || by_parent
                        .values()
                        .any(|siblings| siblings.iter().any(|row| row.id == session_id))
            })
    }

    pub fn rename_session_node(&self, project_id: &str, session_id: &str, title: &str) {
        let mut changed = false;
        if let Some(by_parent) = self.6.session_children.lock().unwrap().get_mut(project_id) {
            for siblings in by_parent.values_mut() {
                for row in siblings.iter_mut() {
                    if row.id == session_id {
                        row.title = title.to_owned();
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.6
                .session_children_version
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn remove_session_node(&self, project_id: &str, session_id: &str) {
        let mut removed = std::collections::HashSet::from([session_id.to_owned()]);
        if let Some(by_parent) = self.6.session_children.lock().unwrap().get_mut(project_id) {
            let mut queue = std::collections::VecDeque::from([session_id.to_owned()]);
            let mut visited = std::collections::HashSet::new();
            while let Some(id) = queue.pop_front() {
                if !visited.insert(id.clone()) {
                    continue;
                }
                if let Some(children) = by_parent.remove(&id) {
                    for child in children {
                        queue.push_back(child.id);
                    }
                }
            }
            for siblings in by_parent.values_mut() {
                siblings.retain(|row| !visited.contains(&row.id));
            }
            by_parent.retain(|_, siblings| !siblings.is_empty());
            removed.extend(visited);
            self.6
                .session_children_version
                .fetch_add(1, Ordering::Relaxed);
        }
        let mut meta = self.6.session_meta.lock().unwrap();
        let mut interrupted = self.6.interrupted_sessions.lock().unwrap();
        for id in removed {
            let key = (project_id.to_owned(), id);
            meta.remove(&key);
            interrupted.remove(&key);
        }
    }

    /// Record session directory and updated timestamp observed while decoding session pages.
    pub fn record_session_meta(
        &self,
        project_id: &str,
        entries: impl IntoIterator<Item = (String, String, u64)>,
    ) {
        const MAX_SESSION_META: usize = 65_536;
        let mut map = self.6.session_meta.lock().unwrap();
        for (session_id, directory, updated) in entries {
            let key = (project_id.to_owned(), session_id);
            if let Some(existing) = map.get_mut(&key) {
                if !directory.is_empty() {
                    existing.directory = directory;
                }
                if updated > 0 {
                    existing.updated = existing.updated.max(updated);
                }
            } else if map.len() < MAX_SESSION_META {
                map.insert(key, SessionMeta { directory, updated });
            }
        }
    }

    pub fn session_directory(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .filter(|m| !m.directory.is_empty())
            .map(|m| m.directory.clone())
    }

    pub fn session_updated(&self, project_id: &str, session_id: &str) -> u64 {
        self.6
            .session_meta
            .lock()
            .unwrap()
            .get(&(project_id.to_owned(), session_id.to_owned()))
            .map_or(0, |m| m.updated)
    }

    /// Snapshot effective family activity (`latestUpdated` over unarchived descendants, matching
    /// Solid `projectUnarchivedSessionThreads`) for every known session in `project_id` with one
    /// lock per map instead of per-row locking.
    pub fn session_activity_map(&self, project_id: &str) -> std::collections::HashMap<String, u64> {
        let mut activity: std::collections::HashMap<String, u64> = {
            let meta = self.6.session_meta.lock().unwrap();
            meta.iter()
                .filter_map(|((pid, sid), m)| {
                    (pid == project_id && m.updated > 0).then(|| (sid.clone(), m.updated))
                })
                .collect()
        };
        let archived: std::collections::HashSet<String> = {
            let set = self.6.archived_sessions.lock().unwrap();
            set.flags
                .iter()
                .filter_map(|(pid, sid)| (pid == project_id).then(|| sid.clone()))
                .collect()
        };
        let parent_of: std::collections::HashMap<String, (String, u64)> = {
            let all = self.6.session_children.lock().unwrap();
            let Some(by_parent) = all.get(project_id) else {
                return activity;
            };
            by_parent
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

    pub fn record_workspace_name(&self, workspace_id: &str, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut names = self.6.workspace_names.lock().unwrap();
        if names.len() >= 256 && !names.contains_key(workspace_id) {
            return;
        }
        names.insert(workspace_id.to_owned(), trimmed.to_owned());
    }

    pub fn workspace_name(&self, workspace_id: &str) -> Option<String> {
        self.6
            .workspace_names
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
    }
    pub(crate) fn pending_scan_cursor(&self, workspace_id: &str) -> usize {
        self.pending_scan_state(workspace_id).cursor
    }
    pub(crate) fn set_pending_scan_cursor(&self, workspace_id: &str, cursor: usize) {
        let mut state = self.pending_scan_state(workspace_id);
        state.cursor = cursor;
        if cursor == 0 {
            state.pending_splits.clear();
            state.max_batch_size = None;
        }
        self.set_pending_scan_state(workspace_id, state);
    }
    pub(crate) fn clear_pending_splits(&self, workspace_id: &str) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if let Some(state) = states.get_mut(workspace_id) {
            state.pending_splits.clear();
            state.max_batch_size = None;
            if state.cursor == 0 {
                states.remove(workspace_id);
            }
        }
    }
    pub(crate) fn pending_scan_state(&self, workspace_id: &str) -> PendingScanState {
        self.6
            .pending_scan_states
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }
    pub(crate) fn set_pending_scan_state(&self, workspace_id: &str, mut state: PendingScanState) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if state.cursor == 0 && state.pending_splits.is_empty() && state.max_batch_size.is_none() {
            states.remove(workspace_id);
            return;
        }
        const MAX_PENDING_SPLIT_DIRS: usize = 4096;
        let mut kept_dirs = 0usize;
        state.pending_splits.retain(|batch| {
            if batch.is_empty() || kept_dirs >= MAX_PENDING_SPLIT_DIRS {
                return false;
            }
            kept_dirs += batch.len();
            true
        });
        if states.len() >= 256 && !states.contains_key(workspace_id) {
            states.clear();
        }
        states.insert(workspace_id.to_owned(), state);
    }
}
