use super::archive::{SessionArchiveRead, SessionField};
use crate::http::{Http, MAX_CHILD_SESSIONS};
use std::{collections::HashMap, sync::atomic::Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildSession {
    pub id: String,
    pub title: String,
    pub parent_id: String,
    pub updated: u64,
}

#[derive(Default)]
pub(in crate::http) struct ProjectChildren {
    pub(super) by_parent: HashMap<String, Vec<ChildSession>>,
    parent_of: HashMap<String, String>,
}

impl ProjectChildren {
    fn len(&self) -> usize {
        self.parent_of.len()
    }

    fn is_empty(&self) -> bool {
        self.by_parent.is_empty()
    }
}

pub(in crate::http) type ChildSessionMap = HashMap<String, ProjectChildren>;

impl Http {
    /// Record child sessions (`parentID != null`) observed while decoding session pages.
    pub fn record_session_children(
        &self,
        project_id: &str,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        self.record_session_children_at(project_id, &self.begin_session_archive_read(), children);
    }

    pub(crate) fn record_session_children_at(
        &self,
        project_id: &str,
        read: &SessionArchiveRead,
        children: impl IntoIterator<Item = ChildSession>,
    ) {
        let Some(mut archive) = self.session_read_guard(read) else {
            return;
        };
        if archive
            .children_replaced
            .get(project_id)
            .is_some_and(|&version| version > read.version)
        {
            return;
        }
        let mut all = self.6.session_children.lock().unwrap();
        let mut total: usize = all.values().map(ProjectChildren::len).sum();
        let project = all.entry(project_id.to_owned()).or_default();
        let mut touched = std::collections::HashSet::new();
        for child in children {
            if !archive.observe(read.version, project_id, &child.id, SessionField::Child) {
                continue;
            }
            let parent_id = child.parent_id.clone();
            if let Some(old_parent) = project.parent_of.get(&child.id).cloned()
                && old_parent != parent_id
            {
                if let Some(old_siblings) = project.by_parent.get_mut(&old_parent) {
                    if old_siblings
                        .iter()
                        .any(|row| row.id == child.id && row.updated > child.updated)
                    {
                        continue;
                    }
                    old_siblings.retain(|row| row.id != child.id);
                    if old_siblings.is_empty() {
                        project.by_parent.remove(&old_parent);
                    }
                }
                project.parent_of.remove(&child.id);
                total = total.saturating_sub(1);
                touched.insert(old_parent);
            }
            let siblings = project.by_parent.entry(parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                if child.updated < existing.updated {
                    continue;
                }
                existing.title = child.title;
                existing.updated = child.updated;
                project
                    .parent_of
                    .insert(existing.id.clone(), parent_id.clone());
                touched.insert(parent_id);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                project
                    .parent_of
                    .insert(child.id.clone(), parent_id.clone());
                siblings.push(child);
                total += 1;
                touched.insert(parent_id);
            }
        }
        let changed = !touched.is_empty();
        for parent_id in touched {
            if let Some(siblings) = project.by_parent.get_mut(&parent_id) {
                siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
            }
        }
        project.by_parent.retain(|_, siblings| !siblings.is_empty());
        if project.is_empty() {
            all.remove(project_id);
        }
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
        let mut archive = self.6.archived_sessions.lock().unwrap();
        if !archive.readers.is_empty() {
            let version = archive.next_version();
            archive.children_replaced.insert(project_id.into(), version);
        }
        let mut all = self.6.session_children.lock().unwrap();
        let other_total: usize = all
            .iter()
            .filter(|(pid, _)| pid.as_str() != project_id)
            .map(|(_, project)| project.len())
            .sum();
        let mut total = other_total;
        let mut next = ProjectChildren::default();
        for child in children {
            let parent_id = child.parent_id.clone();
            if let Some(old_parent) = next.parent_of.get(&child.id).cloned()
                && old_parent != parent_id
            {
                if let Some(old_siblings) = next.by_parent.get_mut(&old_parent) {
                    old_siblings.retain(|row| row.id != child.id);
                    if old_siblings.is_empty() {
                        next.by_parent.remove(&old_parent);
                    }
                }
                next.parent_of.remove(&child.id);
                total = total.saturating_sub(1);
            }
            let siblings = next.by_parent.entry(parent_id.clone()).or_default();
            if let Some(existing) = siblings.iter_mut().find(|row| row.id == child.id) {
                existing.title = child.title;
                existing.updated = existing.updated.max(child.updated);
                next.parent_of.insert(existing.id.clone(), parent_id);
            } else {
                if total >= MAX_CHILD_SESSIONS {
                    continue;
                }
                next.parent_of.insert(child.id.clone(), parent_id);
                siblings.push(child);
                total += 1;
            }
        }
        for siblings in next.by_parent.values_mut() {
            siblings.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        }
        next.by_parent.retain(|_, siblings| !siblings.is_empty());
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
            .and_then(|project| project.parent_of.get(session_id))
            .cloned()
    }

    pub fn session_children(&self, project_id: &str, parent_id: &str) -> Vec<ChildSession> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|project| project.by_parent.get(parent_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn has_session_children(&self, project_id: &str, parent_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|project| project.by_parent.get(parent_id))
            .is_some_and(|rows| !rows.is_empty())
    }

    pub fn session_child_title(&self, project_id: &str, session_id: &str) -> Option<String> {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .and_then(|project| {
                let parent_id = project.parent_of.get(session_id)?;
                project
                    .by_parent
                    .get(parent_id)?
                    .iter()
                    .find(|row| row.id == session_id)
                    .map(|row| row.title.clone())
            })
    }

    pub fn has_session_node(&self, project_id: &str, session_id: &str) -> bool {
        self.6
            .session_children
            .lock()
            .unwrap()
            .get(project_id)
            .is_some_and(|project| {
                project.by_parent.contains_key(session_id)
                    || project.parent_of.contains_key(session_id)
            })
    }

    pub fn rename_session_node(&self, project_id: &str, session_id: &str, title: &str) {
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        archive.observe(version, project_id, session_id, SessionField::Child);
        let mut changed = false;
        if let Some(project) = self.6.session_children.lock().unwrap().get_mut(project_id)
            && let Some(parent_id) = project.parent_of.get(session_id).cloned()
            && let Some(siblings) = project.by_parent.get_mut(&parent_id)
        {
            for row in siblings.iter_mut() {
                if row.id == session_id {
                    row.title = title.to_owned();
                    changed = true;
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
        let mut archive = self.6.archived_sessions.lock().unwrap();
        let version = archive.next_version();
        let mut removed = std::collections::HashSet::from([session_id.to_owned()]);
        {
            let mut all = self.6.session_children.lock().unwrap();
            if let Some(project) = all.get_mut(project_id) {
                let mut queue = std::collections::VecDeque::from([session_id.to_owned()]);
                let mut visited = std::collections::HashSet::new();
                while let Some(id) = queue.pop_front() {
                    if !visited.insert(id.clone()) {
                        continue;
                    }
                    if let Some(children) = project.by_parent.remove(&id) {
                        for child in children {
                            queue.push_back(child.id);
                        }
                    }
                }
                for id in &visited {
                    if let Some(parent_id) = project.parent_of.remove(id)
                        && let Some(siblings) = project.by_parent.get_mut(&parent_id)
                    {
                        siblings.retain(|row| row.id != *id);
                        if siblings.is_empty() {
                            project.by_parent.remove(&parent_id);
                        }
                    }
                }
                if project.is_empty() {
                    all.remove(project_id);
                }
                removed.extend(visited);
                self.6
                    .session_children_version
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        for id in &removed {
            for field in [
                SessionField::Child,
                SessionField::Meta,
                SessionField::Interrupted,
            ] {
                archive.observe(version, project_id, id, field);
            }
        }
        let mut meta_changed = false;
        {
            let mut meta_guard = self.6.session_meta.lock().unwrap();
            let meta = &mut *meta_guard;
            if let Some(project_meta) = meta.by_project.get_mut(project_id) {
                for id in &removed {
                    if project_meta.remove(id).is_some() {
                        meta.total = meta.total.saturating_sub(1);
                        meta_changed = true;
                    }
                }
                if project_meta.is_empty() {
                    meta.by_project.remove(project_id);
                }
            }
        }
        if meta_changed {
            self.6.session_meta_version.fetch_add(1, Ordering::Relaxed);
        }
        let mut interrupted_changed = false;
        {
            let mut interrupted_guard = self.6.interrupted_sessions.lock().unwrap();
            let interrupted = &mut *interrupted_guard;
            if let Some(project_interrupted) = interrupted.by_project.get_mut(project_id) {
                for id in &removed {
                    if project_interrupted.remove(id).is_some() {
                        interrupted.total = interrupted.total.saturating_sub(1);
                        interrupted_changed = true;
                    }
                }
                if project_interrupted.is_empty() {
                    interrupted.by_project.remove(project_id);
                }
            }
        }
        if interrupted_changed {
            self.6
                .interrupted_sessions_version
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}
