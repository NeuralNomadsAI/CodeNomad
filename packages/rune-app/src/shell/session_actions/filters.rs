use super::{ArchiveFilter, Backend, FilterBarState, Project, SessionSort, active_scope};
use crate::{State, shell::sidebar, workspace};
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
        if !s.session_actions.favorites_ready {
            s.session_actions.request_favorites_refresh();
        }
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

pub(super) fn prune_filtered_selection(s: &mut State) -> bool {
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
    s.session_actions.expanded_version = s.session_actions.expanded_version.wrapping_add(1);
    save_expansion(s);
}

pub(super) fn save_expansion(s: &mut State) {
    if let Some(ui) = &mut s.workspace
        && let Some(project) = s.screen.launcher().and_then(|l| l.project.as_ref())
    {
        ui.save_expanded_sessions(&project.id, &s.session_actions.expanded);
    }
}

// Follow the catalogue's parent index. Incomplete or cyclic paths stay closed.
fn ancestor_path(
    backend: &Backend,
    project: &Project,
    mut parent: String,
    target: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let mut path = Vec::new();
    for _ in 0..sidebar::MAX_TREE_DEPTH {
        if target(&parent) {
            path.push(parent);
            return Some(path);
        }
        let next = backend.session_parent_id(project, &parent)?;
        path.push(parent);
        parent = next;
    }
    None
}

fn expand(s: &mut State, ids: impl IntoIterator<Item = String>) -> bool {
    let before = s.session_actions.expanded.len();
    s.session_actions.expanded.extend(ids);
    if s.session_actions.expanded.len() == before {
        return false;
    }
    s.session_actions.expanded_version = s.session_actions.expanded_version.wrapping_add(1);
    true
}

pub(super) fn expand_active_branches(s: &mut State) -> bool {
    use workspace::SessionRowStatus::{Compacting, NeedsInput, NeedsPermission, Working};

    let Some(selected) = s.session_actions.last_active_session.as_deref() else {
        return false;
    };
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if !s.shell.visible(0)
        || l.show_search
        || crate::launcher::pending_selection(s).is_some()
        || !crate::settings::auto_expand_active_subsessions(s)
    {
        return false;
    }
    let Some((backend, project)) = l.connection.as_ref().zip(l.project.as_ref()) else {
        return false;
    };
    let revision = (
        workspace::session_status_version(s),
        backend.session_children_version(),
        l.sessions_revision,
        sidebar::agent_revision(s),
    );
    if s.session_actions.activity.revision == Some(revision) {
        return false;
    }

    // Only a new activity transition may undo a manual collapse.
    let mut seen = std::collections::HashMap::new();
    let mut open = HashSet::new();
    for id in workspace::session_live_ids(s) {
        if id == selected {
            continue;
        }
        let Some(status @ (Working | Compacting | NeedsInput | NeedsPermission)) =
            workspace::session_badge_state(s, id)
        else {
            continue;
        };
        if let Some(parent) = backend.session_parent_id(project, id)
            && let Some(path) = ancestor_path(backend, project, parent, |id| id == selected)
        {
            if s.session_actions.activity.seen.get(id) != Some(&status) {
                open.extend(path);
            }
            seen.insert(id.to_owned(), status);
        }
    }
    let visible = !open.is_subset(&s.session_actions.expanded) && sidebar::row_visible(s, selected);
    s.session_actions.activity.revision = Some(revision);
    s.session_actions.activity.seen = seen;
    visible && expand(s, open)
}

pub(super) fn expand_ancestors_for_active(s: &mut State) -> bool {
    let active = workspace::active_session(s);
    let unchanged = s.session_actions.last_active_session.as_deref() == active;
    if unchanged {
        if active.is_none() {
            s.session_actions.last_expand_attempt = None;
        }
        if s.session_actions
            .last_expand_attempt
            .as_ref()
            .is_none_or(|attempt| {
                s.screen
                    .launcher()
                    .is_none_or(|l| l.sessions_revision == attempt.sessions_revision)
            })
        {
            return false;
        }
    }
    let active = active.map(str::to_owned);
    if !unchanged {
        s.session_actions.activity = Default::default();
        s.session_actions.last_active_session = None;
    }
    let Some(target_id) = active else {
        s.session_actions.last_expand_attempt = None;
        return false;
    };
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    let attempt_key = super::ExpandAttemptKey {
        target_id: target_id.clone(),
        sessions_revision: l.sessions_revision,
        sessions_len: l.sessions.len(),
        linked_len: l.linked.rows.len(),
        children_version: backend.session_children_version(),
    };
    if s.session_actions.last_expand_attempt.as_ref() == Some(&attempt_key) {
        return false;
    }
    let linked = l.linked.rows.iter().any(|row| row.id == target_id);
    if linked || l.sessions.iter().any(|row| row.id == target_id) {
        // An opened row can precede both its parent edge and the page containing its root.
        s.session_actions.last_expand_attempt =
            (!linked && !l.listed_sessions.contains(&target_id)).then_some(attempt_key);
        s.session_actions.last_active_session = Some(target_id);
        return false;
    }
    // Walk upward via the O(1) child->parent index rather than scanning every root subtree.
    let Some(first_parent) = backend.session_parent_id(&project, &target_id) else {
        s.session_actions.last_expand_attempt = Some(attempt_key);
        return false;
    };
    let roots: HashSet<&str> = l
        .sessions
        .iter()
        .chain(l.linked.rows.iter())
        .map(|row| row.id.as_str())
        .collect();
    let Some(path) = ancestor_path(&backend, &project, first_parent, |id| roots.contains(id))
    else {
        // Leave `last_active_session` unlatched so a later background page can still expand it,
        // while caching the attempt fingerprint until the listing or child edges change.
        s.session_actions.last_expand_attempt = Some(attempt_key);
        return false;
    };
    s.session_actions.last_active_session = Some(target_id);
    s.session_actions.last_expand_attempt = None;
    expand(s, path)
}
