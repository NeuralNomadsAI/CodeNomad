use super::{ArchiveFilter, FilterBarState, SessionSort, active_scope};
use crate::{State, backend::Backend, catalog::Project, workspace};
use rune::Tx;
use std::collections::HashSet;

pub(crate) fn sort_by(s: &State) -> SessionSort {
    s.session_actions.filters.sort_by
}

pub(crate) fn sort_open(s: &State) -> bool {
    s.session_actions.filters.sort_open
}

pub(crate) fn toggle_sort_open(s: &mut State) {
    let next = !s.session_actions.filters.sort_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.sort_open = next;
}

pub(crate) fn close_sort(s: &mut State) {
    s.session_actions.filters.sort_open = false;
}

pub(crate) fn set_sort_by(s: &mut State, sort: SessionSort, tx: &mut Tx) {
    s.session_actions.filters.sort_by = sort;
    s.session_actions.filters.sort_open = false;
    tx.instant();
}

pub(crate) fn worktree_filter(s: &State) -> &str {
    &s.session_actions.filters.worktree_directory
}

pub(crate) fn worktree_filter_open(s: &State) -> bool {
    s.session_actions.filters.worktree_open
}

pub(crate) fn toggle_worktree_filter_open(s: &mut State) {
    let next = !s.session_actions.filters.worktree_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.worktree_open = next;
}

pub(crate) fn close_worktree_filter(s: &mut State) {
    s.session_actions.filters.worktree_open = false;
}

pub(crate) fn set_worktree_filter(s: &mut State, directory: String, tx: &mut Tx) {
    s.session_actions.filters.worktree_directory = directory;
    s.session_actions.filters.worktree_open = false;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn archive_filter(s: &State) -> ArchiveFilter {
    s.session_actions.filters.archive_filter
}

pub(crate) fn archive_filter_open(s: &State) -> bool {
    s.session_actions.filters.archive_filter_open
}

pub(crate) fn toggle_archive_filter_open(s: &mut State) {
    let next = !s.session_actions.filters.archive_filter_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.archive_filter_open = next;
}

pub(crate) fn close_archive_filter(s: &mut State) {
    s.session_actions.filters.archive_filter_open = false;
}

pub(crate) fn set_archive_filter(s: &mut State, filter: ArchiveFilter, tx: &mut Tx) {
    s.session_actions.filters.archive_filter = filter;
    s.session_actions.filters.archive_filter_open = false;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn archive_changed(s: &mut State, id: &str, archived: bool) {
    if archive_filter(s)
        .constraint()
        .is_some_and(|want| want != archived)
    {
        s.session_actions.selected_sessions.remove(id);
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.search_results.invalidate();
    }
}

pub(crate) fn include_main_sessions(s: &State) -> bool {
    s.session_actions.filters.include_main_sessions
}

pub(crate) fn toggle_include_main_sessions(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_main_sessions =
        !s.session_actions.filters.include_main_sessions;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn include_subsessions(s: &State) -> bool {
    s.session_actions.filters.include_subsessions
}

pub(crate) fn toggle_include_subsessions(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_subsessions = !s.session_actions.filters.include_subsessions;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn favorites_only(s: &State) -> bool {
    s.session_actions.filters.favorites_only
}

pub(crate) fn toggle_favorites_only(s: &mut State, tx: &mut Tx) {
    // Match Solid `session-list.tsx`: turning on Favorites only also enables Subsessions
    // so favorited child sessions are surfaced immediately.
    if !s.session_actions.filters.favorites_only {
        s.session_actions.filters.include_subsessions = true;
    }
    s.session_actions.filters.favorites_only = !s.session_actions.filters.favorites_only;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn show_hidden_matches(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_main_sessions = true;
    s.session_actions.filters.include_subsessions = true;
    tx.instant();
}

pub(crate) fn reset_filter_bar(s: &mut State) {
    s.session_actions.filters = FilterBarState::default();
    s.session_actions.selected_sessions.clear();
}

pub(crate) fn compare_locale(s: &State, a: &str, b: &str) -> std::cmp::Ordering {
    s.session_actions
        .collation
        .get_or_init(|| crate::platform::collation::Collation::try_default().ok())
        .as_ref()
        .and_then(|collation| collation.compare(a, b).ok())
        .unwrap_or_else(|| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        })
}

pub(crate) fn is_selected(s: &State, session_id: &str) -> bool {
    s.session_actions.selected_sessions.contains(session_id)
}

pub(crate) fn close_filter_bar(s: &mut State) -> bool {
    let changed = !s.session_actions.selected_sessions.is_empty();
    s.session_actions.selected_sessions.clear();
    s.session_actions.selection_sweep = Default::default();
    s.session_actions.filters.close_menus() || changed
}

pub(crate) fn prune_filtered_selection(s: &mut State) -> bool {
    if s.session_actions.selected_sessions.is_empty() {
        return false;
    }
    let visible: HashSet<_> = crate::shell::sidebar::visible_session_ids(s)
        .into_iter()
        .collect();
    let selected = &mut s.session_actions.selected_sessions;
    let before = selected.len();
    selected.retain(|id| visible.contains(id));
    selected.len() != before
}

pub(crate) fn toggle_selected_many(s: &mut State, ids: Vec<String>, selected: bool, tx: &mut Tx) {
    for id in ids {
        if selected {
            s.session_actions.selected_sessions.insert(id);
        } else {
            s.session_actions.selected_sessions.remove(&id);
        }
    }
    tx.instant();
}

pub(crate) fn toggle_select_all(s: &mut State, visible_ids: Vec<String>, tx: &mut Tx) {
    if visible_ids.is_empty() {
        return;
    }
    let all_selected = visible_ids
        .iter()
        .all(|id| s.session_actions.selected_sessions.contains(id));
    if all_selected {
        for id in visible_ids {
            s.session_actions.selected_sessions.remove(&id);
        }
    } else {
        for id in visible_ids {
            s.session_actions.selected_sessions.insert(id);
        }
    }
    tx.instant();
}

pub(crate) fn clear_selection(s: &mut State, tx: &mut Tx) {
    if !s.session_actions.selected_sessions.is_empty() {
        s.session_actions.selected_sessions.clear();
        tx.instant();
    }
}

pub(crate) fn toggle_expanded(s: &mut State, session_id: String) {
    if !s.session_actions.expanded.remove(&session_id) {
        s.session_actions.expanded.insert(session_id);
    }
}

fn find_ancestor_path(
    backend: &Backend,
    project: &Project,
    parent_id: &str,
    target_id: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    path: &mut Vec<String>,
) -> bool {
    if depth >= 8 || !visited.insert(parent_id.to_owned()) {
        return false;
    }
    for child in backend.session_children(project, parent_id) {
        if child.id == target_id {
            path.push(parent_id.to_owned());
            return true;
        }
        if find_ancestor_path(
            backend,
            project,
            &child.id,
            target_id,
            depth + 1,
            visited,
            path,
        ) {
            path.push(parent_id.to_owned());
            return true;
        }
    }
    false
}

pub(super) fn expand_ancestors_for_active(s: &mut State) -> bool {
    let active = workspace::active_session(s).map(str::to_owned);
    if active.is_none() {
        s.session_actions.last_active_session = None;
        return false;
    }
    if s.session_actions.last_active_session == active {
        return false;
    }
    let Some(target_id) = active else {
        return false;
    };
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    let roots: Vec<String> = l
        .sessions
        .iter()
        .chain(l.linked.rows.iter())
        .map(|row| row.id.clone())
        .collect();
    if roots.iter().any(|id| id == &target_id) {
        s.session_actions.last_active_session = Some(target_id);
        return false;
    }
    let mut visited = HashSet::new();
    let mut path = Vec::new();
    for root in roots {
        if find_ancestor_path(
            &backend,
            &project,
            &root,
            &target_id,
            0,
            &mut visited,
            &mut path,
        ) {
            break;
        }
    }
    if path.is_empty() {
        // Leave `last_active_session` unlatched so a later background page can still expand it.
        return false;
    }
    s.session_actions.last_active_session = Some(target_id);
    let mut changed = false;
    for ancestor in path {
        changed |= s.session_actions.expanded.insert(ancestor);
    }
    changed
}
