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
                if let Some(dir) = self.session_directory_key(&child.id)
                    && !self.dir_in_nested_tab(&dir)
                    && self.dir_matches_exact(&dir)
                {
                    return true;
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

    fn ancestor_blocked(&self, session_id: &str) -> bool {
        let mut cur = session_id.to_owned();
        let mut seen = HashSet::new();
        seen.insert(cur.clone());
        for _ in 0..MAX_TREE_DEPTH {
            let parent = self
                .backend
                .session_parent_id(self.project, &cur)
                .or_else(|| self.entry.idle_markers.parent_id(&cur).map(str::to_owned));
            let Some(parent_id) = parent else {
                return false;
            };
            if !is_navigable_session_id(&parent_id)
                || self.backend.is_session_archived(self.project, &parent_id)
            {
                return true;
            }
            if !seen.insert(parent_id.clone()) {
                return false;
            }
            cur = parent_id;
        }
        false
    }

    fn walk_admitted_sessions(
        &self,
        s: &State,
        mut on_session: impl FnMut(&str, &str) -> ControlFlow<()>,
    ) {
        let mut seen_roots: HashSet<&str> = HashSet::new();
        let mut seen_children: HashSet<String> = HashSet::new();
        for row in self.sessions.iter().chain(self.linked_rows.iter()) {
            let id = row.id.as_str();
            if !is_navigable_session_id(id) || !seen_roots.insert(id) {
                continue;
            }
            if is_deleting_session(s, self.entry, &self.project.id, id)
                || self.backend.is_session_archived(self.project, id)
            {
                continue;
            }
            if self.root_placed(s, id) && on_session(id, &row.title).is_break() {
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
                            || child.parent_id.starts_with("ses_cn_schedule_")
                            || seen_roots.contains(child.id.as_str())
                            || !seen_children.insert(child.id.clone())
                            || is_deleting_session(s, self.entry, &self.project.id, &child.id)
                            || self.backend.is_session_archived(self.project, &child.id)
                        {
                            continue;
                        }
                        if self.child_placed(&child.id)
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
            && !seen_roots.contains(active_id)
            && !seen_children.contains(active_id)
            && self
                .entry
                .binding
                .as_ref()
                .is_none_or(|binding| binding.session.is_empty() || binding.session == active_id)
            && !is_deleting_session(s, self.entry, &self.project.id, active_id)
            && !self.backend.is_session_archived(self.project, active_id)
            && !self.ancestor_blocked(active_id)
        {
            let is_child = self
                .backend
                .session_parent_id(self.project, active_id)
                .is_some()
                || self.entry.idle_markers.parent_id(active_id).is_some();
            let placed = if is_child {
                self.child_placed(active_id)
            } else {
                self.root_placed(s, active_id)
            };
            if placed {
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
