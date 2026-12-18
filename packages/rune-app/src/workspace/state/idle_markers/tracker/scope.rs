use super::super::super::catalogue::families::{
    exact_key, path_strictly_within, path_within_or_equal,
};
use super::super::{TabScope, Tracker};
use std::collections::HashSet;

fn matching_depth(
    target: Option<&(bool, String)>,
    root: Option<&(bool, String)>,
    owned: Option<&HashSet<(bool, String)>>,
) -> Option<usize> {
    let target = target?;
    root.into_iter()
        .chain(owned.into_iter().flatten())
        .filter(|dir| path_within_or_equal(target, dir))
        .map(|dir| dir.1.len())
        .max()
}

impl Tracker {
    pub(in crate::workspace::state) fn has_foreign_directory_marker(
        &self,
        project_root: Option<&(bool, String)>,
        backend: Option<&crate::backend::Backend>,
        project_id: Option<&str>,
    ) -> bool {
        self.global_forms.values().any(|(dir, _)| {
            exact_key(dir)
                .as_ref()
                .is_some_and(|key| project_root != Some(key))
        }) || self.sessions.iter().any(|(id, marker)| {
            let dir = marker.directory.as_deref().and_then(exact_key).or_else(|| {
                backend
                    .zip(project_id)
                    .and_then(|(b, pid)| b.client.session_directory(pid, id))
                    .as_deref()
                    .and_then(exact_key)
            });
            dir.as_ref().is_some_and(|key| project_root != Some(key))
        })
    }

    pub(in crate::workspace::state::idle_markers) fn session_in_tab_scope(
        &self,
        session_id: &str,
        scope: &TabScope<'_>,
        for_needs_input: bool,
    ) -> bool {
        let mut chain_ids: Vec<String> = Vec::new();
        let mut chain_dirs: Vec<(bool, String)> = Vec::new();
        let mut visited: HashSet<String> = HashSet::new();
        let mut cur = session_id.to_owned();
        while visited.insert(cur.clone()) {
            if scope.active_session == Some(cur.as_str())
                || scope.listed_sessions.contains(cur.as_str())
                || scope.linked_rows.iter().any(|row| row.id == cur)
            {
                return true;
            }
            chain_ids.push(cur.clone());
            let marker = self.sessions.get(cur.as_str());
            let dir_key = marker
                .and_then(|m| m.directory.as_deref())
                .and_then(exact_key)
                .or_else(|| {
                    scope
                        .backend
                        .zip(scope.project_id)
                        .and_then(|(b, pid)| b.client.session_directory(pid, &cur))
                        .as_deref()
                        .and_then(exact_key)
                });
            if let Some(dir) = dir_key {
                if scope
                    .owned_directories
                    .is_some_and(|owned| owned.contains(&dir))
                    || scope.project_root.as_ref() == Some(&dir)
                {
                    return true;
                }
                chain_dirs.push(dir);
            }
            let next_parent = marker.and_then(|m| m.parent_id.clone()).or_else(|| {
                scope
                    .backend
                    .zip(scope.project_id)
                    .and_then(|(b, pid)| b.client.session_parent_id(pid, &cur))
            });
            let Some(parent_id) = next_parent else {
                break;
            };
            cur = parent_id;
        }
        // A linked checkout can make two tabs nested in each other. Defer only toward a
        // closer root for this family. Without comparable placement, use the opened roots.
        let target = chain_dirs.last();
        let own_depth = if scope.nested_live_tabs.is_empty() {
            None
        } else {
            matching_depth(target, scope.project_root.as_ref(), scope.owned_directories)
        };
        if scope.nested_live_tabs.iter().any(|nested| {
            let depth = matching_depth(
                target,
                nested.project_root.as_ref(),
                nested.owned_directories,
            );
            let closer = if depth.is_none() && own_depth.is_none() {
                nested
                    .project_root
                    .as_ref()
                    .zip(scope.project_root.as_ref())
                    .is_some_and(|(child, parent)| path_strictly_within(child, parent))
            } else {
                depth > own_depth
            };
            if !closer {
                return false;
            }
            if for_needs_input {
                chain_ids.iter().any(|id| {
                    nested.tracker.has_pending_input_for(id)
                        || (nested.active_has_own_input
                            && nested.active_session == Some(id.as_str()))
                })
            } else {
                chain_ids.iter().any(|id| {
                    nested.active_session == Some(id.as_str()) || nested.tracker.tracks(id)
                })
            }
        }) {
            return false;
        }
        if for_needs_input {
            return true;
        }
        let Some(target_dir) = chain_dirs.last() else {
            return true;
        };
        if scope
            .nested_open_tabs
            .iter()
            .any(|nested| path_within_or_equal(target_dir, nested))
        {
            return false;
        }
        scope.owned_directories.is_none()
    }

    pub(in crate::workspace::state) fn any_needs_input_in_scope(
        &self,
        scope: &TabScope<'_>,
    ) -> bool {
        self.global_forms.iter().any(|(id, (dir, _))| {
            let key = exact_key(dir);
            let depth = matching_depth(
                key.as_ref(),
                scope.project_root.as_ref(),
                scope.owned_directories,
            );
            !scope.nested_live_tabs.iter().any(|tab| {
                tab.tracker.global_forms.contains_key(id)
                    && matching_depth(
                        key.as_ref(),
                        tab.project_root.as_ref(),
                        tab.owned_directories,
                    ) > depth
            })
        }) || self.sessions.iter().any(|(id, marker)| {
            (!marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty())
                && self.session_in_tab_scope(id, scope, true)
        })
    }

    pub(in crate::workspace::state) fn any_working_in_scope(&self, scope: &TabScope<'_>) -> bool {
        self.sessions
            .iter()
            .any(|(id, marker)| marker.working && self.session_in_tab_scope(id, scope, false))
    }

    #[cfg(test)]
    pub(crate) fn any_needs_input(&self) -> bool {
        !self.global_forms.is_empty()
            || self.sessions.values().any(|marker| {
                !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty()
            })
    }
}
