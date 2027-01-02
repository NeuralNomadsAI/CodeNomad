mod sort;
mod worktree;

use super::MAX_TREE_DEPTH;
use crate::{
    State,
    launcher::{self, search::Search},
    shell::session_actions::{self, ArchiveFilter, SessionSort},
    strings::{locale, t},
    workspace,
};
use codenomad_client::http::{ChildSession, SessionMeta};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    rc::Rc,
};
use unicode_normalization::UnicodeNormalization;
use worktree::{
    Checkouts, build_checkouts, checkout_for_dir, hash_worktree_options, worktree_label_for_dir,
};
pub(super) use worktree::{WorktreeOption, worktree_filter_options, worktree_matches_dir};

/// Lower case without Latin accents, to match what was typed against a title. Only a Latin
/// letter is taken apart: が, क़, שׁ and й are letters of their own.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    let mut latin = false;
    let mut bare = String::with_capacity(text.len());
    for c in text.chars() {
        if latin && accent(c) {
            continue;
        }
        let mut parts = c.nfd();
        let base = parts.next().unwrap_or(c);
        latin = base.is_ascii_alphabetic() && parts.all(accent);
        bare.push(if latin { base } else { c });
    }
    bare.to_lowercase()
}

#[derive(PartialEq, Eq)]
struct SearchProjectionKey {
    filter: String,
    archive_filter: ArchiveFilter,
    include_main: bool,
    include_sub: bool,
    favorites_only: bool,
    raw_wt_filter: String,
    remote_hash: u64,
}

#[derive(PartialEq, Eq)]
struct ProjectionKey {
    scope: Option<(String, String, u64)>,
    tab_key: Option<String>,
    show_search: bool,
    sort_by: SessionSort,
    worktree_options_hash: u64,
    meta_version: u64,
    locale: &'static str,
    selected_id: Option<String>,
    active_chat_id: Option<String>,
    sessions_revision: u64,
    sessions_len: usize,
    linked_len: usize,
    archived_version: u64,
    children_version: u64,
    favorites_version: u64,
    expanded_version: u64,
    status_version: u64,
    deleting: Vec<String>,
    agent_rev: (u64, u64, u64, u64, u64),
    search: Option<SearchProjectionKey>,
}

pub(in crate::shell) struct ProjectionCache {
    key: ProjectionKey,
    rows: Rc<Vec<VisibleRow>>,
    hidden_match_count: usize,
}

pub(super) struct VisibleRow {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) depth: usize,
    pub(super) is_subsession: bool,
    pub(super) has_children: bool,
    pub(super) expanded: bool,
    pub(super) parent_archived: bool,
    pub(super) descendants: Vec<(String, bool)>,
    pub(super) pos_in_set: usize,
    pub(super) set_size: usize,
}

struct ProjectedNode {
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    archived: bool,
    branch_live: bool,
    branch_needs_input: bool,
    updated: u64,
    branch_updated: u64,
    created: u64,
    worktree_label: String,
    index: usize,
    children: Vec<ProjectedNode>,
    descendants: Vec<(String, bool)>,
}

fn node_needs_input(
    s: &State,
    pending_input_ids: &HashSet<&str>,
    id: &str,
    active_chat_id: Option<&str>,
) -> bool {
    pending_input_ids.contains(id)
        || (active_chat_id == Some(id)
            && s.agent
                .as_ref()
                .is_some_and(|a| a.has_own_permissions() || a.has_own_forms()))
}

fn node_is_live(live_ids: &HashSet<&str>, id: &str, selected_id: Option<&str>) -> bool {
    selected_id == Some(id) || live_ids.contains(id)
}

/// Single-pass bottom-up tree projection matching Solid `projectUnarchivedSessionThreads`:
/// excludes archived root and child branches unless carrying the active session or live running
/// work, propagates archived state from roots into descendants, ranks pending-request branches
/// first and favorites within siblings at each depth for `Activity` and `Created`, and avoids
/// repeated mutex-locking subtree walks when many subsessions are unfolded.
#[allow(clippy::too_many_arguments)]
fn project_node(
    s: &State,
    live_ids: &HashSet<&str>,
    pending_input_ids: &HashSet<&str>,
    archived_set: &HashSet<String>,
    children_map: &HashMap<String, Vec<ChildSession>>,
    meta_map: &HashMap<String, SessionMeta>,
    activity_map: Option<&HashMap<String, u64>>,
    checkouts: Option<&Checkouts<'_>>,
    sort_by: SessionSort,
    untitled: &str,
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    inherited_archived: bool,
    child_updated: u64,
    index: usize,
    selected_id: Option<&str>,
    active_chat_id: Option<&str>,
    active_path: &mut HashSet<String>,
) -> Option<ProjectedNode> {
    if s.being_deleted(&id) || !active_path.insert(id.clone()) {
        return None;
    }
    let archived = inherited_archived || archived_set.contains(&id);
    let mut branch_needs_input = node_needs_input(s, pending_input_ids, &id, active_chat_id);
    let mut branch_live = branch_needs_input || node_is_live(live_ids, &id, selected_id);
    let meta = meta_map.get(&id);
    let meta_updated = activity_map.map_or_else(
        || meta.map_or(0, |m| m.updated),
        |m| m.get(&id).copied().unwrap_or(0),
    );
    let updated = child_updated.max(meta_updated);
    let mut branch_updated = updated;
    let created = sort::effective_created(meta, child_updated);
    let worktree_label = checkouts.map_or_else(String::new, |c| {
        worktree_label_for_dir(c, meta.map_or("", |m| m.directory.as_str()))
    });
    let mut children = Vec::new();
    let mut descendants = Vec::new();
    if depth < MAX_TREE_DEPTH
        && let Some(child_rows) = children_map.get(&id)
    {
        for (child_index, child) in child_rows.iter().enumerate() {
            if let Some(projected) = project_node(
                s,
                live_ids,
                pending_input_ids,
                archived_set,
                children_map,
                meta_map,
                activity_map,
                checkouts,
                sort_by,
                untitled,
                child.id.clone(),
                child.title.clone(),
                depth + 1,
                true,
                archived,
                child.updated,
                child_index,
                selected_id,
                active_chat_id,
                active_path,
            ) {
                branch_live |= projected.branch_live;
                branch_needs_input |= projected.branch_needs_input;
                descendants.push((projected.id.clone(), projected.archived));
                descendants.extend(projected.descendants.iter().cloned());
                if !projected.archived || projected.branch_live {
                    branch_updated = branch_updated.max(projected.branch_updated);
                    children.push(projected);
                }
            }
        }
    }
    sort::sort_projected_nodes(s, &mut children, sort_by, untitled);
    active_path.remove(&id);
    Some(ProjectedNode {
        id,
        title,
        depth,
        is_subsession,
        archived,
        branch_live,
        branch_needs_input,
        updated,
        branch_updated,
        created,
        worktree_label,
        index,
        children,
        descendants,
    })
}

fn flatten_projected_siblings(
    s: &State,
    siblings: Vec<ProjectedNode>,
    emitted: &mut HashSet<String>,
    out: &mut Vec<VisibleRow>,
) {
    let mut sibling_slots = Vec::with_capacity(siblings.len());
    for node in siblings {
        if !emitted.insert(node.id.clone()) {
            continue;
        }
        let has_children = node
            .children
            .iter()
            .any(|child| !emitted.contains(&child.id));
        let expanded = has_children && session_actions::is_expanded(s, &node.id);
        sibling_slots.push(out.len());
        out.push(VisibleRow {
            id: node.id,
            title: node.title,
            depth: node.depth,
            is_subsession: node.is_subsession,
            has_children,
            expanded,
            parent_archived: node.archived,
            descendants: node.descendants,
            pos_in_set: 0,
            set_size: 0,
        });
        if expanded {
            flatten_projected_siblings(s, node.children, emitted, out);
        }
    }
    let set_size = sibling_slots.len();
    for (index, slot) in sibling_slots.into_iter().enumerate() {
        out[slot].pos_in_set = index + 1;
        out[slot].set_size = set_size;
    }
}

struct FilterCandidate {
    id: String,
    title: String,
    worktree_label: String,
    is_subsession: bool,
    archived: bool,
    updated: u64,
    created: u64,
    priority_rank: u8,
    index: usize,
}

#[allow(clippy::too_many_arguments)]
fn collect_filter_candidates(
    s: &State,
    archived_set: &HashSet<String>,
    children_map: &HashMap<String, Vec<ChildSession>>,
    meta_map: &HashMap<String, SessionMeta>,
    pending_input_ids: &HashSet<&str>,
    checkouts: &Checkouts<'_>,
    active_worktree: Option<&WorktreeOption>,
    archive_filter: ArchiveFilter,
    favorites_only: bool,
    filter: &str,
    remote_search: bool,
    local_id_only: bool,
    title_pass_only_complete: bool,
    remote_ids: &HashSet<&str>,
    untitled: &str,
    active_chat_id: Option<&str>,
    id: String,
    title: String,
    is_subsession: bool,
    child_updated: u64,
    depth: usize,
    visited: &mut HashSet<String>,
    out: &mut Vec<FilterCandidate>,
) {
    if id.starts_with("ses_cn_schedule_") || s.being_deleted(&id) || !visited.insert(id.clone()) {
        return;
    }
    let archived = archived_set.contains(&id);
    let meta = meta_map.get(&id);
    let directory = meta.map_or("", |m| m.directory.as_str());
    let updated = child_updated.max(meta.map_or(0, |m| m.updated));
    let created = sort::effective_created(meta, child_updated);
    let archive_ok = archive_filter
        .constraint()
        .is_none_or(|want| want == archived);
    let worktree_ok = active_worktree.is_none_or(|wt| {
        checkout_for_dir(checkouts, directory).is_some_and(|checkout| checkout.value == wt.value)
    });
    let favorite = session_actions::is_favorite(s, &id);
    let favorite_ok = !favorites_only || favorite;
    let query_ok = filter.is_empty() || {
        let trimmed = title.trim();
        let display = if trimmed.is_empty() {
            untitled
        } else {
            trimmed
        };
        let exempt_untitled = trimmed.is_empty() && title_pass_only_complete;
        let title_matches = if display.is_ascii() {
            (!local_id_only || exempt_untitled)
                && codenomad_client::contains_lowercased(display, filter)
        } else {
            let folded = fold(display);
            // OpenCode's title search does not fold accents: its silence says nothing about a title
            // that folding changes.
            let listed = !local_id_only || exempt_untitled || folded != display.to_lowercase();
            listed && folded.contains(filter)
        };
        title_matches || codenomad_client::contains_lowercased(&id, filter)
    };
    if archive_ok
        && worktree_ok
        && favorite_ok
        && query_ok
        && (remote_search || !remote_ids.contains(id.as_str()))
    {
        let needs_input = node_needs_input(s, pending_input_ids, &id, active_chat_id);
        let priority_rank = if needs_input {
            2
        } else if favorite {
            1
        } else {
            0
        };
        let worktree_label = worktree_label_for_dir(checkouts, directory);
        let index = out.len();
        out.push(FilterCandidate {
            id: id.clone(),
            title,
            worktree_label,
            is_subsession,
            archived,
            updated,
            created,
            priority_rank,
            index,
        });
    }
    if remote_search || depth >= MAX_TREE_DEPTH {
        return;
    }
    if let Some(child_rows) = children_map.get(&id) {
        for child in child_rows {
            collect_filter_candidates(
                s,
                archived_set,
                children_map,
                meta_map,
                pending_input_ids,
                checkouts,
                active_worktree,
                archive_filter,
                favorites_only,
                filter,
                remote_search,
                local_id_only,
                title_pass_only_complete,
                remote_ids,
                untitled,
                active_chat_id,
                child.id.clone(),
                child.title.clone(),
                true,
                child.updated,
                depth + 1,
                visited,
                out,
            );
        }
    }
}

fn hash_remote_search(
    remote_rows: Option<&[codenomad_client::catalog::Session]>,
    remote_complete: bool,
    title_pass_only_complete: bool,
    l: &launcher::Launcher,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    remote_complete.hash(&mut hasher);
    title_pass_only_complete.hash(&mut hasher);
    if let Some(rows) = remote_rows {
        rows.len().hash(&mut hasher);
        for row in rows {
            row.id.hash(&mut hasher);
            row.title.hash(&mut hasher);
            l.search_results.is_child(&row.id).hash(&mut hasher);
        }
    }
    hasher.finish()
}

pub(super) fn visible_rows(s: &State, l: &launcher::Launcher) -> (Rc<Vec<VisibleRow>>, usize) {
    let worktree_options = if l.show_search || session_actions::sort_by(s) == SessionSort::Worktree
    {
        worktree_filter_options(s)
    } else {
        Vec::new()
    };
    visible_rows_with_options(s, l, &worktree_options)
}

pub(in crate::shell) fn agent_revision(s: &State) -> (u64, u64, u64, u64, u64) {
    s.agent.as_ref().map_or((0, 0, 0, 0, 0), |a| {
        (
            a.instance_id,
            a.own_permissions_rev,
            a.own_forms_rev,
            a.external_requests_rev,
            a.pending_mutation_rev,
        )
    })
}

pub(super) fn visible_rows_with_options(
    s: &State,
    l: &launcher::Launcher,
    worktree_options: &[WorktreeOption],
) -> (Rc<Vec<VisibleRow>>, usize) {
    let backend = l.connection.as_ref();
    let project = l.project.as_ref();
    let selected_id = selected_session(s);
    let active_chat_id = (!s.screen.is_launcher())
        .then(|| workspace::active_session(s))
        .flatten();
    let remote_rows = if l.show_search {
        Search::current_rows(s, l)
    } else {
        None
    };
    let remote_complete = l.show_search && Search::exhaustive(s, l);
    let title_pass_only_complete = l.show_search && Search::title_pass_only_complete(s, l);
    let sort_by = session_actions::sort_by(s);
    let scope = backend
        .zip(project)
        .map(|(b, p)| (b.base.clone(), p.id.clone(), l.connection_generation()));
    let tab_key = s.workspace.as_ref().map(|ui| ui.active_key().to_owned());
    let meta_version = if l.show_search || sort_by != SessionSort::Name {
        backend.map_or(0, |b| b.session_meta_version())
    } else {
        0
    };
    let key = ProjectionKey {
        scope,
        tab_key,
        show_search: l.show_search,
        sort_by,
        worktree_options_hash: if l.show_search || sort_by == SessionSort::Worktree {
            hash_worktree_options(worktree_options)
        } else {
            0
        },
        meta_version,
        locale: if l.show_search || matches!(sort_by, SessionSort::Name | SessionSort::Worktree) {
            locale()
        } else {
            ""
        },
        selected_id: selected_id.map(str::to_owned),
        active_chat_id: active_chat_id.map(str::to_owned),
        sessions_revision: l.sessions_revision,
        sessions_len: l.sessions.len(),
        linked_len: l.linked.rows.len(),
        archived_version: backend.map_or(0, |b| b.archived_sessions_version()),
        children_version: backend.map_or(0, |b| b.session_children_version()),
        favorites_version: session_actions::favorites_version(s),
        expanded_version: session_actions::expanded_version(s),
        status_version: workspace::session_status_version(s),
        deleting: s.session_actions.deleting_ids(),
        agent_rev: agent_revision(s),
        search: l.show_search.then(|| SearchProjectionKey {
            filter: l.search.text.clone(),
            archive_filter: session_actions::archive_filter(s),
            include_main: session_actions::include_main_sessions(s),
            include_sub: session_actions::include_subsessions(s),
            favorites_only: session_actions::favorites_only(s),
            raw_wt_filter: session_actions::worktree_filter(s).to_owned(),
            remote_hash: hash_remote_search(
                remote_rows,
                remote_complete,
                title_pass_only_complete,
                l,
            ),
        }),
    };
    if let Some(cached) = s.session_actions.projection_cache.borrow().as_ref()
        && cached.key == key
    {
        return (Rc::clone(&cached.rows), cached.hidden_match_count);
    }

    let (rows, hidden_match_count) = compute_visible_rows(
        s,
        l,
        worktree_options,
        sort_by,
        selected_id,
        active_chat_id,
        remote_rows,
        remote_complete,
        title_pass_only_complete,
    );
    let rows = Rc::new(rows);
    *s.session_actions.projection_cache.borrow_mut() = Some(ProjectionCache {
        key,
        rows: Rc::clone(&rows),
        hidden_match_count,
    });
    (rows, hidden_match_count)
}

#[allow(clippy::too_many_arguments)]
fn compute_visible_rows(
    s: &State,
    l: &launcher::Launcher,
    worktree_options: &[WorktreeOption],
    sort_by: SessionSort,
    selected_id: Option<&str>,
    active_chat_id: Option<&str>,
    remote_rows: Option<&[codenomad_client::catalog::Session]>,
    remote_complete: bool,
    title_pass_only_complete: bool,
) -> (Vec<VisibleRow>, usize) {
    let backend = l.connection.as_ref();
    let project = l.project.as_ref();
    let catalogue = || l.sessions.iter().chain(&l.linked.rows);
    let untitled = t("sessionList.session.untitled");
    if !l.show_search {
        let mut seen_roots = HashSet::new();
        let mut roots = Vec::new();
        for row in catalogue() {
            if seen_roots.insert(row.id.as_str()) {
                roots.push(row);
            }
        }
        let (archived_set, children_map, meta_map, activity_map) = match sort_by {
            SessionSort::Name | SessionSort::Activity => {
                let (archived, children) = backend
                    .zip(project)
                    .map(|(b, p)| b.project_session_tree_snapshot(p))
                    .unwrap_or_default();
                let updated = (sort_by == SessionSort::Activity)
                    .then(|| sort::load_activity_updated(backend, project, &roots, &children));
                (archived, children, HashMap::new(), updated)
            }
            SessionSort::Created | SessionSort::Worktree => {
                let (archived, children, meta) = backend
                    .zip(project)
                    .map(|(b, p)| b.project_session_filter_snapshot(p))
                    .unwrap_or_default();
                (archived, children, meta, None)
            }
        };
        let checkouts = (sort_by == SessionSort::Worktree)
            .then(|| build_checkouts(worktree_options, project.map(|p| p.path.as_str())));
        let live_ids = workspace::session_live_ids(s);
        let pending_input_ids = workspace::session_pending_input_ids(s);
        let mut active_path = HashSet::new();
        let mut projected_roots = Vec::with_capacity(roots.len());
        for (index, row) in roots.into_iter().enumerate() {
            if let Some(projected) = project_node(
                s,
                &live_ids,
                &pending_input_ids,
                &archived_set,
                &children_map,
                &meta_map,
                activity_map.as_ref(),
                checkouts.as_ref(),
                sort_by,
                untitled,
                row.id.clone(),
                row.title.clone(),
                0,
                false,
                false,
                0,
                index,
                selected_id,
                active_chat_id,
                &mut active_path,
            ) && (!projected.archived || projected.branch_live)
            {
                projected_roots.push(projected);
            }
        }
        sort::sort_projected_nodes(s, &mut projected_roots, sort_by, untitled);
        let mut emitted = HashSet::new();
        let mut rows = Vec::with_capacity(projected_roots.len());
        flatten_projected_siblings(s, projected_roots, &mut emitted, &mut rows);
        return (rows, 0);
    }

    let filter = fold(l.search.text.trim());
    let searching = !filter.is_empty();
    let raw_wt_filter = session_actions::worktree_filter(s);
    let active_worktree = (!raw_wt_filter.is_empty()).then(|| {
        worktree_options.iter().find(|opt| {
            codenomad_client::same_server_path(&opt.value, raw_wt_filter)
                || worktree_matches_dir(opt, raw_wt_filter)
        })
    });
    let active_worktree = active_worktree.flatten();
    let archive_filter = session_actions::archive_filter(s);
    let include_main = session_actions::include_main_sessions(s);
    let include_sub = session_actions::include_subsessions(s);
    let favorites_only = session_actions::favorites_only(s);

    let (archived_set, children_map, meta_map) = backend
        .zip(project)
        .map(|(backend, project)| backend.project_session_filter_snapshot(project))
        .unwrap_or_default();
    let pending_input_ids = workspace::session_pending_input_ids(s);
    let remote_ids: HashSet<_> = remote_rows
        .into_iter()
        .flatten()
        .map(|row| row.id.as_str())
        .collect();
    let checkouts = build_checkouts(worktree_options, project.map(|p| p.path.as_str()));
    let mut remote_visited = HashSet::new();
    let mut local_visited = HashSet::new();
    let mut matches = Vec::new();
    let remote = remote_rows.into_iter().flatten().map(|row| (row, true));
    for (row, remote) in remote.chain(catalogue().map(|row| (row, false))) {
        collect_filter_candidates(
            s,
            &archived_set,
            &children_map,
            &meta_map,
            &pending_input_ids,
            &checkouts,
            active_worktree,
            archive_filter,
            favorites_only,
            &filter,
            remote,
            !remote && remote_complete,
            title_pass_only_complete,
            &remote_ids,
            untitled,
            active_chat_id,
            row.id.clone(),
            row.title.clone(),
            remote && l.search_results.is_child(&row.id),
            0,
            0,
            if remote {
                &mut remote_visited
            } else {
                &mut local_visited
            },
            &mut matches,
        );
    }
    let mut emitted = HashSet::new();
    matches.retain(|candidate| emitted.insert(candidate.id.clone()));

    sort::sort_filter_candidates(s, &mut matches, sort_by, untitled);

    let total_matches = matches.len();
    matches.retain(|c| {
        if c.is_subsession {
            include_sub
        } else {
            include_main
        }
    });
    let hidden_match_count = if searching {
        total_matches.saturating_sub(matches.len())
    } else {
        0
    };
    let set_size = matches.len();
    let rows = matches
        .into_iter()
        .enumerate()
        .map(|(index, c)| VisibleRow {
            id: c.id,
            title: c.title,
            depth: 0,
            is_subsession: c.is_subsession,
            has_children: false,
            expanded: false,
            parent_archived: c.archived,
            descendants: Vec::new(),
            pos_in_set: index + 1,
            set_size,
        })
        .collect();
    (rows, hidden_match_count)
}

pub(super) fn selected_session(s: &State) -> Option<&str> {
    crate::launcher::pending_selection(s)
        .map(|(id, _)| id)
        .or_else(|| workspace::active_session(s))
}

pub(in crate::shell) fn visible_session_ids(s: &State) -> Vec<String> {
    let Some(l) = s.screen.launcher() else {
        return Vec::new();
    };
    visible_rows(s, l)
        .0
        .iter()
        .map(|row| row.id.clone())
        .collect()
}

pub(crate) fn is_session_row_visible(s: &State, id: &str) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    visible_rows(s, l).0.iter().any(|row| row.id == id)
}

pub(in crate::shell) fn has_multiple_visible_sessions(s: &State) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if !l.show_search {
        let backend = l.connection.as_ref();
        let project = l.project.as_ref();
        let mut first_visible: Option<&str> = None;
        for row in l.sessions.iter().chain(&l.linked.rows) {
            let id = row.id.as_str();
            if first_visible == Some(id) {
                continue;
            }
            let archived = backend
                .zip(project)
                .is_some_and(|(backend, project)| backend.is_session_archived(project, id));
            if !archived && !s.being_deleted(id) {
                if first_visible.is_some() {
                    return true;
                }
                first_visible = Some(id);
            }
        }
    }
    visible_rows(s, l).0.len() > 1
}

pub(in crate::shell) fn visible_session_titles(
    s: &State,
) -> std::collections::HashMap<String, String> {
    let Some(l) = s.screen.launcher() else {
        return Default::default();
    };
    visible_rows(s, l)
        .0
        .iter()
        .map(|row| (row.id.clone(), row.title.clone()))
        .collect()
}

#[cfg(test)]
mod worktree_label_tests;
