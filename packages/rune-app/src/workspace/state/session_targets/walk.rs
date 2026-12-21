use super::super::{
    Entry, State, auto_cleanup_is_deleting_session,
    catalogue::families::{exact_key, path_within_or_equal},
};
use super::{
    LoadedSessionCandidate, TabIdentity,
    authorize::{AuthorizedTab, TabOpenGuard},
};
use std::{cell::OnceCell, collections::HashSet, ops::ControlFlow, rc::Rc};

const MAX_TREE_DEPTH: usize = crate::workspace::MAX_SESSION_TREE_DEPTH;

fn is_navigable_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with("ses_cn_schedule_")
        && !crate::workspace::is_local_draft_id(id)
        && codenomad_client::history::valid_id(id)
}

fn is_deleting_session(s: &State, entry: &Entry, project_id: &str, session_id: &str) -> bool {
    entry.pending_deleted.contains(session_id)
        || s.blank_cleanup.is_deleting_session(project_id, session_id)
        || auto_cleanup_is_deleting_session(s, project_id, session_id)
}

impl AuthorizedTab<'_> {
    fn known_parent_id(&self, session_id: &str) -> Option<String> {
        self.backend
            .session_parent_id(self.project, session_id)
            .or_else(|| {
                self.entry
                    .idle_markers
                    .parent_id(session_id)
                    .map(str::to_owned)
            })
    }

    fn session_directory_key(&self, session_id: &str) -> Option<(bool, String)> {
        self.backend
            .cached_session_directory(self.project, session_id)
            .as_deref()
            .and_then(exact_key)
            .or_else(|| {
                self.entry
                    .idle_markers
                    .session_directory(session_id)
                    .and_then(exact_key)
            })
    }

    fn dir_in_nested_tab(&self, dir: &(bool, String)) -> bool {
        self.nested_open_tabs
            .iter()
            .any(|nested| path_within_or_equal(dir, nested))
    }

    fn session_in_nested_tab(&self, session_id: &str) -> bool {
        self.session_directory_key(session_id)
            .is_some_and(|dir| self.dir_in_nested_tab(&dir))
    }

    fn dir_matches_exact(&self, dir: &(bool, String)) -> bool {
        self.project_root.as_ref() == Some(dir)
            || self
                .owned_directories
                .is_some_and(|owned| owned.contains(dir))
    }

    fn dir_is_served(&self, dir: &(bool, String)) -> bool {
        self.project_root
            .as_ref()
            .is_some_and(|root| path_within_or_equal(dir, root))
            || self
                .owned_directories
                .is_some_and(|owned| owned.iter().any(|root| path_within_or_equal(dir, root)))
    }

    fn has_owned_unarchived_descendant(&self, s: &State, parent_id: &str) -> bool {
        if !self.backend.has_session_children(self.project, parent_id) {
            return false;
        }
        let mut stack: Vec<(String, usize)> = vec![(parent_id.to_owned(), 0)];
        let mut visited = HashSet::new();
        visited.insert(parent_id.to_owned());
        while let Some((cur, depth)) = stack.pop() {
            if depth >= MAX_TREE_DEPTH || !self.backend.has_session_children(self.project, &cur) {
                continue;
            }
            for child in self.backend.session_children(self.project, &cur) {
                if !is_navigable_session_id(&child.id)
                    || child.parent_id.starts_with("ses_cn_schedule_")
                    || !visited.insert(child.id.clone())
                    || is_deleting_session(s, self.entry, &self.project.id, &child.id)
                    || self.backend.is_session_archived(self.project, &child.id)
                {
                    continue;
                }
                if let Some(dir) = self.session_directory_key(&child.id) {
                    if self.dir_in_nested_tab(&dir) {
                        continue;
                    }
                    if self.dir_matches_exact(&dir) {
                        return true;
                    }
                }
                stack.push((child.id, depth + 1));
            }
        }
        false
    }

    fn root_placed(&self, s: &State, session_id: &str) -> bool {
        let Some(dir) = self.session_directory_key(session_id) else {
            return true;
        };
        if self.dir_in_nested_tab(&dir) {
            return false;
        }
        if self.owned_directories.is_none() {
            return true;
        }
        self.dir_matches_exact(&dir) || self.has_owned_unarchived_descendant(s, session_id)
    }

    fn child_placed(&self, session_id: &str) -> bool {
        let Some(dir) = self.session_directory_key(session_id) else {
            return true;
        };
        if self.dir_in_nested_tab(&dir) {
            return false;
        }
        if self.owned_directories.is_none() {
            return true;
        }
        self.dir_is_served(&dir)
    }

    /// Validates a child session's full ancestor chain up to a loaded, placed, unarchived,
    /// non-deleting root in this tab. Refuses conservatively if any ancestor is blocked, cyclic,
    /// deeper than `MAX_TREE_DEPTH`, owned by a nested open tab, or missing from loaded roots.
    fn child_chain_admitted(
        &self,
        s: &State,
        session_id: &str,
        loaded_roots: &HashSet<&str>,
    ) -> bool {
        let mut cur = session_id.to_owned();
        let mut seen = HashSet::new();
        seen.insert(cur.clone());
        let mut steps = 0;
        loop {
            let Some(parent_id) = self.known_parent_id(&cur) else {
                break;
            };
            steps += 1;
            if steps > MAX_TREE_DEPTH
                || !is_navigable_session_id(&parent_id)
                || is_deleting_session(s, self.entry, &self.project.id, &parent_id)
                || self.backend.is_session_archived(self.project, &parent_id)
                || self.session_in_nested_tab(&parent_id)
                || !seen.insert(parent_id.clone())
            {
                return false;
            }
            cur = parent_id;
        }
        steps > 0 && loaded_roots.contains(cur.as_str()) && self.root_placed(s, &cur)
    }

    fn walk_admitted_sessions(
        &self,
        s: &State,
        mut on_session: impl FnMut(&str, &str) -> ControlFlow<()>,
    ) {
        let mut loaded_roots: HashSet<&str> = HashSet::new();
        for row in self.sessions.iter().chain(self.linked_rows.iter()) {
            let id = row.id.as_str();
            if is_navigable_session_id(id) && self.known_parent_id(id).is_none() {
                loaded_roots.insert(id);
            }
        }

        let mut emitted: HashSet<String> = HashSet::new();
        let mut walked_roots: HashSet<&str> = HashSet::new();
        let mut walked_children: HashSet<String> = HashSet::new();

        for row in self.sessions.iter().chain(self.linked_rows.iter()) {
            let id = row.id.as_str();
            if !is_navigable_session_id(id)
                || is_deleting_session(s, self.entry, &self.project.id, id)
                || self.backend.is_session_archived(self.project, id)
            {
                continue;
            }

            if self.known_parent_id(id).is_some() {
                if !emitted.contains(id)
                    && self.child_chain_admitted(s, id, &loaded_roots)
                    && self.child_placed(id)
                    && emitted.insert(id.to_owned())
                    && on_session(id, &row.title).is_break()
                {
                    return;
                }
                continue;
            }

            if !walked_roots.insert(id) || !self.root_placed(s, id) {
                continue;
            }
            if emitted.insert(id.to_owned()) && on_session(id, &row.title).is_break() {
                return;
            }
            if self.backend.has_session_children(self.project, id) {
                let mut stack: Vec<(String, usize)> = vec![(id.to_owned(), 0)];
                while let Some((parent_id, depth)) = stack.pop() {
                    if depth >= MAX_TREE_DEPTH
                        || !self.backend.has_session_children(self.project, &parent_id)
                    {
                        continue;
                    }
                    for child in self.backend.session_children(self.project, &parent_id) {
                        if !is_navigable_session_id(&child.id)
                            || child.id == parent_id
                            || child.parent_id.starts_with("ses_cn_schedule_")
                            || !walked_children.insert(child.id.clone())
                            || is_deleting_session(s, self.entry, &self.project.id, &child.id)
                            || self.backend.is_session_archived(self.project, &child.id)
                            || self.session_in_nested_tab(&child.id)
                        {
                            continue;
                        }
                        if self.child_placed(&child.id)
                            && emitted.insert(child.id.clone())
                            && on_session(&child.id, &child.title).is_break()
                        {
                            return;
                        }
                        stack.push((child.id, depth + 1));
                    }
                }
            }
        }

        if let Some(active_id) = self.active_session_id
            && is_navigable_session_id(active_id)
            && !emitted.contains(active_id)
            && self
                .entry
                .binding
                .as_ref()
                .is_none_or(|binding| binding.session.is_empty() || binding.session == active_id)
            && !is_deleting_session(s, self.entry, &self.project.id, active_id)
            && !self.backend.is_session_archived(self.project, active_id)
        {
            let admitted = if self.known_parent_id(active_id).is_some() {
                self.child_chain_admitted(s, active_id, &loaded_roots)
                    && self.child_placed(active_id)
            } else {
                self.root_placed(s, active_id)
            };
            if admitted && emitted.insert(active_id.to_owned()) {
                let _ = on_session(active_id, self.active_chat_title.unwrap_or(""));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn visit_sessions(
        &self,
        s: &State,
        tab_index: usize,
        tab_identity: &OnceCell<Rc<TabIdentity>>,
        tab_guard: TabOpenGuard,
        project_label: &str,
        server_label: Option<&str>,
        visit: &mut impl FnMut(LoadedSessionCandidate<'_>),
    ) {
        self.walk_admitted_sessions(s, |session_id, title| {
            let is_active_session = self.active_session_id == Some(session_id);
            let effective_title = if title.trim().is_empty()
                && is_active_session
                && let Some(chat_title) = self.active_chat_title
            {
                chat_title
            } else {
                title
            };
            visit(LoadedSessionCandidate {
                session_id,
                title: effective_title,
                project_label,
                server_label,
                can_open: tab_guard.can_open(is_active_session),
                tab_index,
                tab_identity,
                tab_key: &self.entry.key,
                occurrence: self.saved.occurrence,
                workspace_id: &self.project.id,
                folder: &self.saved.folder,
                backend_id: self.saved.backend_id.as_deref(),
                backend_url: &self.backend.base,
                server_id: self.server_id,
            });
            ControlFlow::Continue(())
        });
    }

    pub(super) fn admits_session(&self, s: &State, target_id: &str) -> bool {
        if !is_navigable_session_id(target_id)
            || is_deleting_session(s, self.entry, &self.project.id, target_id)
            || self.backend.is_session_archived(self.project, target_id)
        {
            return false;
        }
        let mut found = false;
        self.walk_admitted_sessions(s, |session_id, _| {
            if session_id == target_id {
                found = true;
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        found
    }
}
