use super::super::Launcher;
use std::{cell::LazyCell, collections::HashSet};

impl Launcher {
    pub(crate) const MAX_TREE_DEPTH: usize = crate::workspace::MAX_SESSION_TREE_DEPTH;

    /// A known edge alone cannot replace a fallback row: its branch may be on another page.
    fn has_loaded_ancestor(&self, id: &str, loaded: impl Fn(&str) -> bool) -> bool {
        let Some((backend, project)) = self.connection.as_ref().zip(self.project.as_ref()) else {
            return false;
        };
        let mut current = backend.session_parent_id(project, id);
        let mut reachable = false;
        for _ in 0..Self::MAX_TREE_DEPTH {
            let Some(parent) = current else {
                return reachable;
            };
            if parent == id {
                return false;
            }
            reachable = reachable || loaded(&parent);
            current = backend.session_parent_id(project, &parent);
        }
        current.is_none() && reachable
    }

    pub(super) fn covered_by_tree(&self, id: &str) -> bool {
        self.has_loaded_ancestor(id, |parent| {
            self.sessions
                .iter()
                .chain(&self.linked.rows)
                .any(|row| row.id == parent)
        })
    }

    /// Reconcile after all roots, including preserved rows and linked pages, are published.
    pub(crate) fn finish_listing(&mut self) {
        self.bump_sessions_revision();
        self.reconcile_tree();
    }

    /// Parent lookups and live events can publish edges without a new page.
    pub(crate) fn reconcile_tree(&mut self) -> bool {
        let Some(backend) = &self.connection else {
            return false;
        };
        let generation = self.connection_generation();
        let children = backend.session_children_version();
        if self.reconciled_tree == Some((generation, self.sessions_revision, children)) {
            return false;
        }
        let covered: HashSet<_> = {
            let roots = LazyCell::new(|| {
                self.sessions
                    .iter()
                    .chain(&self.linked.rows)
                    .map(|r| r.id.as_str())
                    .collect::<HashSet<_>>()
            });
            self.sessions
                .iter()
                .filter(|row| !self.listed_sessions.contains(&row.id))
                .filter(|row| self.has_loaded_ancestor(&row.id, |parent| roots.contains(parent)))
                .map(|row| row.id.clone())
                .collect()
        };
        if !covered.is_empty() {
            self.sessions.retain(|row| !covered.contains(&row.id));
            self.bump_sessions_revision();
        }
        self.reconciled_tree = Some((generation, self.sessions_revision, children));
        !covered.is_empty()
    }
}
