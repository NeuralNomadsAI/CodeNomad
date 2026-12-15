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

#[derive(PartialEq, Eq)]
struct SearchProjectionKey {
    filter: String,
    archive_filter: ArchiveFilter,
    sort_by: SessionSort,
    include_main: bool,
    include_sub: bool,
    favorites_only: bool,
    raw_wt_filter: String,
    worktree_options_hash: u64,
    remote_hash: u64,
    meta_version: u64,
    locale: &'static str,
}

#[derive(PartialEq, Eq)]
struct ProjectionKey {
    scope: Option<(String, String, u64)>,
    tab_key: Option<String>,
    show_search: bool,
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

fn display_title<'a>(title: &'a str, untitled: &'a str) -> &'a str {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        untitled
    } else {
        trimmed
    }
}

/// Single-pass bottom-up tree projection matching Solid `projectUnarchivedSessionThreads`:
/// excludes archived root and child branches unless carrying the active session or live running
/// work, propagates archived state from roots into descendants, ranks pending-request branches
/// first and favorites within siblings at each depth while preserving expansion, and avoids
/// repeated mutex-locking subtree walks when many subsessions are unfolded.
#[allow(clippy::too_many_arguments)]
fn project_node(
    s: &State,
    live_ids: &HashSet<&str>,
    pending_input_ids: &HashSet<&str>,
    archived_set: &HashSet<String>,
    children_map: &HashMap<String, Vec<ChildSession>>,
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    inherited_archived: bool,
    selected_id: Option<&str>,
    active_chat_id: Option<&str>,
    active_path: &mut HashSet<String>,
) -> Option<ProjectedNode> {
    if !active_path.insert(id.clone()) {
        return None;
    }
    let archived = inherited_archived || archived_set.contains(&id);
    let mut branch_needs_input = node_needs_input(s, pending_input_ids, &id, active_chat_id);
    let mut branch_live = branch_needs_input || node_is_live(live_ids, &id, selected_id);
    let mut children = Vec::new();
    let mut descendants = Vec::new();
    if depth < MAX_TREE_DEPTH
        && let Some(child_rows) = children_map.get(&id)
    {
        for child in child_rows {
            if let Some(projected) = project_node(
                s,
                live_ids,
                pending_input_ids,
                archived_set,
                children_map,
                child.id.clone(),
                child.title.clone(),
                depth + 1,
                true,
                archived,
                selected_id,
                active_chat_id,
                active_path,
            ) {
                branch_live |= projected.branch_live;
                branch_needs_input |= projected.branch_needs_input;
                descendants.push((projected.id.clone(), projected.archived));
                descendants.extend(projected.descendants.iter().cloned());
                if !projected.archived || projected.branch_live {
                    children.push(projected);
                }
            }
        }
    }
    children.sort_by_key(|child| {
        (
            !child.branch_needs_input,
            !session_actions::is_favorite(s, &child.id),
        )
    });
    active_path.remove(&id);
    Some(ProjectedNode {
        id,
        title,
        depth,
        is_subsession,
        archived,
        branch_live,
        branch_needs_input,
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

pub(super) struct WorktreeOption {
    pub(super) value: String,
    host_directory: String,
    service_directory: Option<String>,
    pub(super) label: String,
}

pub(super) fn worktree_filter_options(s: &State) -> Vec<WorktreeOption> {
    let Some(inventory) = crate::git::worktrees_inventory(s) else {
        return Vec::new();
    };
    let root_label = t("sessionList.worktree.workspace");
    let mut used_labels = HashSet::from([t("sessionList.worktreeFilter.all").to_owned()]);
    let mut out = Vec::with_capacity(inventory.trees.len());
    for tree in inventory.trees.iter().filter(|tree| !tree.missing) {
        let value = tree
            .service_directory
            .clone()
            .unwrap_or_else(|| tree.directory.clone());
        let base_label = if tree.slug == "root" {
            root_label.to_owned()
        } else {
            tree.label.clone().unwrap_or_else(|| tree.slug.clone())
        };
        let label = if used_labels.insert(base_label.clone()) {
            base_label
        } else {
            let disambiguated = format!("{base_label} ({})", tree.slug);
            used_labels.insert(disambiguated.clone());
            disambiguated
        };
        out.push(WorktreeOption {
            value,
            host_directory: tree.directory.clone(),
            service_directory: tree.service_directory.clone(),
            label,
        });
    }
    out
}

pub(super) fn worktree_matches_dir(opt: &WorktreeOption, dir: &str) -> bool {
    !dir.is_empty()
        && (codenomad_client::same_server_path(dir, &opt.host_directory)
            || opt
                .service_directory
                .as_deref()
                .is_some_and(|svc| codenomad_client::same_server_path(dir, svc)))
}

fn worktree_dir_key(path: &str) -> Option<(bool, String)> {
    codenomad_client::server_path_comparison_key(path)
        .map(|key| (path.starts_with('/'), key.into_owned()))
}

fn build_worktree_label_map(
    options: &[WorktreeOption],
    project_path: Option<&str>,
) -> HashMap<(bool, String), String> {
    let mut labels = HashMap::with_capacity(options.len().saturating_mul(2) + 1);
    for opt in options {
        if let Some(key) = worktree_dir_key(&opt.host_directory) {
            labels.entry(key).or_insert_with(|| opt.label.clone());
        }
        if let Some(svc) = opt.service_directory.as_deref()
            && let Some(key) = worktree_dir_key(svc)
        {
            labels.entry(key).or_insert_with(|| opt.label.clone());
        }
    }
    if let Some(root) = project_path
        && let Some(key) = worktree_dir_key(root)
    {
        labels
            .entry(key)
            .or_insert_with(|| t("sessionList.worktree.workspace").to_owned());
    }
    labels
}

fn worktree_label_for_dir(worktree_labels: &HashMap<(bool, String), String>, dir: &str) -> String {
    if let Some(key) = worktree_dir_key(dir)
        && let Some(label) = worktree_labels.get(&key)
    {
        return label.clone();
    }
    dir.to_owned()
}

struct FilterCandidate {
    id: String,
    title: String,
    worktree_label: String,
    is_subsession: bool,
    archived: bool,
    updated: u64,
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
    worktree_labels: &HashMap<(bool, String), String>,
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
    if id.starts_with("ses_cn_schedule_") || !visited.insert(id.clone()) {
        return;
    }
    let archived = archived_set.contains(&id);
    let meta = meta_map.get(&id);
    let directory = meta.map_or("", |m| m.directory.as_str());
    let updated = child_updated.max(meta.map_or(0, |m| m.updated));
    let archive_ok = archive_filter
        .constraint()
        .is_none_or(|want| want == archived);
    let worktree_ok = active_worktree.is_none_or(|wt| worktree_matches_dir(wt, directory));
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
        ((!local_id_only || exempt_untitled) && display.to_lowercase().contains(filter))
            || id.to_lowercase().contains(filter)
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
        let worktree_label = worktree_label_for_dir(worktree_labels, directory);
        let index = out.len();
        out.push(FilterCandidate {
            id: id.clone(),
            title,
            worktree_label,
            is_subsession,
            archived,
            updated,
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
                worktree_labels,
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

fn hash_worktree_options(options: &[WorktreeOption]) -> u64 {
    let mut hasher = DefaultHasher::new();
    options.len().hash(&mut hasher);
    for opt in options {
        opt.value.hash(&mut hasher);
        opt.host_directory.hash(&mut hasher);
        opt.service_directory.hash(&mut hasher);
        opt.label.hash(&mut hasher);
    }
    hasher.finish()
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
    let worktree_options = if l.show_search {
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
    let key = ProjectionKey {
        scope: backend
            .zip(project)
            .map(|(b, p)| (b.base.clone(), p.id.clone(), l.connection_generation())),
        tab_key: s.workspace.as_ref().map(|ui| ui.active_key().to_owned()),
        show_search: l.show_search,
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
        agent_rev: agent_revision(s),
        search: l.show_search.then(|| SearchProjectionKey {
            filter: l.search.text.clone(),
            archive_filter: session_actions::archive_filter(s),
            sort_by: session_actions::sort_by(s),
            include_main: session_actions::include_main_sessions(s),
            include_sub: session_actions::include_subsessions(s),
            favorites_only: session_actions::favorites_only(s),
            raw_wt_filter: session_actions::worktree_filter(s).to_owned(),
            worktree_options_hash: hash_worktree_options(worktree_options),
            remote_hash: hash_remote_search(
                remote_rows,
                remote_complete,
                title_pass_only_complete,
                l,
            ),
            meta_version: backend.map_or(0, |b| b.session_meta_version()),
            locale: locale(),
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
    selected_id: Option<&str>,
    active_chat_id: Option<&str>,
    remote_rows: Option<&[codenomad_client::catalog::Session]>,
    remote_complete: bool,
    title_pass_only_complete: bool,
) -> (Vec<VisibleRow>, usize) {
    let backend = l.connection.as_ref();
    let project = l.project.as_ref();
    let catalogue = || l.sessions.iter().chain(&l.linked.rows);
    if !l.show_search {
        let mut seen_roots = HashSet::new();
        let mut roots = Vec::new();
        for row in catalogue() {
            if seen_roots.insert(row.id.as_str()) {
                roots.push(row);
            }
        }
        let (archived_set, children_map) = backend
            .zip(project)
            .map(|(backend, project)| backend.project_session_tree_snapshot(project))
            .unwrap_or_default();
        let live_ids = workspace::session_live_ids(s);
        let pending_input_ids = workspace::session_pending_input_ids(s);
        let mut active_path = HashSet::new();
        let mut projected_roots = Vec::with_capacity(roots.len());
        for row in roots {
            if let Some(projected) = project_node(
                s,
                &live_ids,
                &pending_input_ids,
                &archived_set,
                &children_map,
                row.id.clone(),
                row.title.clone(),
                0,
                false,
                false,
                selected_id,
                active_chat_id,
                &mut active_path,
            ) && (!projected.archived || projected.branch_live)
            {
                projected_roots.push(projected);
            }
        }
        projected_roots.sort_by_key(|node| {
            (
                !node.branch_needs_input,
                !session_actions::is_favorite(s, &node.id),
            )
        });
        let mut emitted = HashSet::new();
        let mut rows = Vec::with_capacity(projected_roots.len());
        flatten_projected_siblings(s, projected_roots, &mut emitted, &mut rows);
        return (rows, 0);
    }

    let filter = l.search.text.trim().to_lowercase();
    let searching = !filter.is_empty();
    let untitled = t("sessionList.session.untitled");
    let raw_wt_filter = session_actions::worktree_filter(s);
    let active_worktree = (!raw_wt_filter.is_empty()).then(|| {
        worktree_options.iter().find(|opt| {
            codenomad_client::same_server_path(&opt.value, raw_wt_filter)
                || worktree_matches_dir(opt, raw_wt_filter)
        })
    });
    let active_worktree = active_worktree.flatten();
    let archive_filter = session_actions::archive_filter(s);
    let sort_by = session_actions::sort_by(s);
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
    let worktree_labels =
        build_worktree_label_map(worktree_options, project.map(|p| p.path.as_str()));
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
            &worktree_labels,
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

    match sort_by {
        SessionSort::Activity => {
            matches.sort_by(|a, b| {
                if a.updated == 0 && b.updated == 0 {
                    a.index.cmp(&b.index)
                } else {
                    b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id))
                }
            });
            matches.sort_by(|a, b| b.priority_rank.cmp(&a.priority_rank));
        }
        SessionSort::Name => {
            matches.sort_by(|a, b| {
                session_actions::compare_locale(
                    s,
                    display_title(&a.title, untitled),
                    display_title(&b.title, untitled),
                )
                .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
        SessionSort::Worktree => {
            matches.sort_by(|a, b| {
                session_actions::compare_locale(s, &a.worktree_label, &b.worktree_label)
                    .then_with(|| {
                        session_actions::compare_locale(
                            s,
                            display_title(&a.title, untitled),
                            display_title(&b.title, untitled),
                        )
                    })
                    .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
    }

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
            if !archived {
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
mod worktree_label_tests {
    use super::*;

    #[test]
    fn worktree_label_map_matches_host_service_root_and_preserves_precedence() {
        crate::strings::with_locale("en", || {
            let options = vec![
                WorktreeOption {
                    value: r"D:\Repo\wt-a".into(),
                    host_directory: r"D:\Repo\wt-a".into(),
                    service_directory: Some("/mnt/wt-a".into()),
                    label: "Feature A".into(),
                },
                WorktreeOption {
                    value: r"D:\Repo\wt-b".into(),
                    host_directory: r"d:/repo/wt-a/".into(),
                    service_directory: Some(r"\\Server\Share\wt-b".into()),
                    label: "Duplicate A".into(),
                },
            ];
            let map = build_worktree_label_map(&options, Some(r"D:\Repo"));

            // Matches host directory case/slash-insensitively on Windows paths, keeping first option.
            assert_eq!(worktree_label_for_dir(&map, r"d:/repo/WT-A/"), "Feature A");
            // Matches service directory on POSIX paths.
            assert_eq!(worktree_label_for_dir(&map, "/mnt/wt-a/"), "Feature A");
            // Windows UNC and POSIX double-slash remain distinct.
            assert_eq!(
                worktree_label_for_dir(&map, r"\\server\SHARE\wt-b\"),
                "Duplicate A"
            );
            assert_eq!(
                worktree_label_for_dir(&map, "//server/share/wt-b"),
                "//server/share/wt-b"
            );
            // Falls back to Workspace label for project root, and raw dir for unknown paths.
            assert_eq!(worktree_label_for_dir(&map, r"d:/repo/"), "Workspace");
            assert_eq!(worktree_label_for_dir(&map, "/other/dir"), "/other/dir");
            assert_eq!(worktree_label_for_dir(&map, ""), "");
        });
    }

    #[test]
    fn projection_cache_reuses_rows_and_invalidates_on_mutations() {
        use crate::backend::Backend;
        use codenomad_client::{
            catalog::{Project, Session},
            http::ChildSession,
        };
        use std::time::Instant;

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
        let project = Project {
            id: "ws-cache".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut sessions = Vec::with_capacity(400);
        let mut children = Vec::with_capacity(400);
        for i in 0..400 {
            let root = format!("ses_root_{i:04}");
            sessions.push(Session {
                id: root.clone(),
                title: format!("Root {i:04}"),
            });
            children.push(ChildSession {
                id: format!("ses_child_{i:04}"),
                title: format!("Child {i:04}"),
                parent_id: root,
                updated: 1_000 + i as u64,
            });
        }
        backend
            .client
            .record_session_children(&project.id, children);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.sessions = sessions;

        let uncached_start = Instant::now();
        for _ in 0..200 {
            s.session_actions.projection_cache.borrow_mut().take();
            let _ = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        }
        let uncached_ms = uncached_start.elapsed().as_secs_f64() * 1000.0;

        let (first, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        let cached_start = Instant::now();
        for _ in 0..200 {
            let _ = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        }
        let cached_ms = cached_start.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "sidebar_projection_800_sessions_200_frames: uncached={uncached_ms:.2}ms cached={cached_ms:.2}ms"
        );

        let (second, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        assert!(
            Rc::ptr_eq(&first, &second),
            "unchanged inputs should hit projection cache"
        );
        assert_eq!(first.len(), 400);

        // Expanding a parent invalidates the cache immediately.
        session_actions::toggle_expanded(&mut s, "ses_root_0000".into());
        let (after_expand, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        assert!(!Rc::ptr_eq(&first, &after_expand));
        assert_eq!(after_expand.len(), 401);

        // Favorites mutation invalidates the cache immediately.
        session_actions::seed_favorites_for_test(&mut s, &["ses_root_0399"]);
        let (after_fav, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        assert!(!Rc::ptr_eq(&after_expand, &after_fav));
        assert_eq!(after_fav[0].id, "ses_root_0399");

        // Archiving invalidates the cache immediately.
        backend
            .client
            .set_session_archived_flag(&project.id, "ses_root_0399", true);
        let (after_arch, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        assert!(!Rc::ptr_eq(&after_fav, &after_arch));
        assert_ne!(after_arch[0].id, "ses_root_0399");

        // Unmutated repeat calls in filter mode also reuse cached projection.
        s.screen.launcher_mut().unwrap().show_search = true;
        let (search_first, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        let (search_second, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
        assert!(Rc::ptr_eq(&search_first, &search_second));
    }

    #[test]
    fn has_multiple_visible_sessions_matches_full_projection_and_exits_early() {
        use codenomad_client::catalog::Session;
        use std::time::Instant;

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);

        // 0 and 1 sessions -> false, duplicate single ID -> false.
        s.screen.launcher_mut().unwrap().sessions = Vec::new();
        assert!(!has_multiple_visible_sessions(&s));
        assert_eq!(
            has_multiple_visible_sessions(&s),
            visible_session_ids(&s).len() > 1
        );

        s.screen.launcher_mut().unwrap().sessions = vec![
            Session {
                id: "ses-only".into(),
                title: "Only".into(),
            },
            Session {
                id: "ses-only".into(),
                title: "Only duplicate".into(),
            },
        ];
        assert!(!has_multiple_visible_sessions(&s));
        assert_eq!(
            has_multiple_visible_sessions(&s),
            visible_session_ids(&s).len() > 1
        );

        // 2 distinct unarchived sessions -> true via early exit.
        s.screen.launcher_mut().unwrap().sessions = (0..1_000)
            .map(|i| Session {
                id: format!("ses-{i:04}"),
                title: format!("Session {i}"),
            })
            .collect();
        assert!(has_multiple_visible_sessions(&s));
        assert_eq!(
            has_multiple_visible_sessions(&s),
            visible_session_ids(&s).len() > 1
        );

        // Search narrowing 1,000 sessions down to 1 -> false, matching full projection.
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = rune::edit::TextEdit::new("ses-0042");
        }
        crate::strings::with_locale("en", || {
            assert!(!has_multiple_visible_sessions(&s));
            assert_eq!(
                has_multiple_visible_sessions(&s),
                visible_session_ids(&s).len() > 1
            );
        });

        // Measure 200 palette frames/keystrokes on 1,000 unsearched sessions: early exit vs full projection.
        s.screen.launcher_mut().unwrap().show_search = false;
        let full_start = Instant::now();
        for _ in 0..200 {
            assert!(visible_session_ids(&s).len() > 1);
        }
        let full_us = full_start.elapsed().as_micros();
        let fast_start = Instant::now();
        for _ in 0..200 {
            assert!(has_multiple_visible_sessions(&s));
        }
        let fast_us = fast_start.elapsed().as_micros();
        eprintln!("1000-session palette check x200: full={full_us} us, fast={fast_us} us");
        assert!(
            fast_us < full_us,
            "expected early exit ({fast_us} us) to be faster than full projection ({full_us} us)"
        );
    }

    #[test]
    fn tree_ranks_pending_request_branches_and_favorites_at_every_depth() {
        use crate::backend::Backend;
        use codenomad_client::catalog::Project;
        use workspace::SessionRowStatus;

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = Project {
            id: "ws-rank".into(),
            path: "/repo".into(),
            temporary: false,
        };
        backend.client.record_session_children(
            &project.id,
            [
                ChildSession {
                    id: "sub_plain".into(),
                    title: "Plain child".into(),
                    parent_id: "root_urgent".into(),
                    updated: 30,
                },
                ChildSession {
                    id: "sub_fav".into(),
                    title: "Favorite child".into(),
                    parent_id: "root_urgent".into(),
                    updated: 20,
                },
                ChildSession {
                    id: "sub_perm".into(),
                    title: "Needs permission".into(),
                    parent_id: "root_urgent".into(),
                    updated: 10,
                },
            ],
        );
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
            l.project = Some(project.clone());
            l.sessions = vec![
                codenomad_client::catalog::Session {
                    id: "root_plain".into(),
                    title: "Plain".into(),
                },
                codenomad_client::catalog::Session {
                    id: "root_fav".into(),
                    title: "Favorite".into(),
                },
                codenomad_client::catalog::Session {
                    id: "root_urgent".into(),
                    title: "Has urgent child".into(),
                },
            ];
        }
        workspace::opened(&mut s, &project);
        session_actions::seed_favorites_for_test(&mut s, &["root_fav", "sub_fav"]);
        session_actions::toggle_expanded(&mut s, "root_urgent".into());
        workspace::fixture_session_marker(
            &mut s,
            "sub_perm",
            Some("root_urgent"),
            SessionRowStatus::NeedsPermission,
        );

        let ids = crate::strings::with_locale("en", || visible_session_ids(&s));
        assert_eq!(
            ids,
            vec![
                "root_urgent",
                "sub_perm",
                "sub_fav",
                "sub_plain",
                "root_fav",
                "root_plain",
            ],
            "pending request branches must rank first at every depth, followed by favorites among siblings"
        );
        assert!(
            session_actions::is_expanded(&s, "root_urgent"),
            "ranking must preserve expansion state"
        );
    }

    #[test]
    fn name_and_worktree_sort_use_localized_untitled_label() {
        use crate::backend::Backend;
        use codenomad_client::catalog::Project;

        let mut rt = rune::Runtime::new(
            crate::init(),
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = Project {
            id: "ws-sort".into(),
            path: "/repo".into(),
            temporary: false,
        };
        rt.update(|s, tx| {
            crate::gallery::shell::fixture(s);
            let mut ui = workspace::Ui::new();
            ui.fixture_ready();
            s.workspace = Some(ui);
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend.clone());
                l.project = Some(project.clone());
                l.show_search = true;
                l.sessions = vec![
                    codenomad_client::catalog::Session {
                        id: "s-z".into(),
                        title: "Zeta".into(),
                    },
                    codenomad_client::catalog::Session {
                        id: "s-empty".into(),
                        title: String::new(),
                    },
                    codenomad_client::catalog::Session {
                        id: "s-a".into(),
                        title: "Alpha".into(),
                    },
                ];
            }
            workspace::opened(s, &project);
            session_actions::set_sort_by(s, SessionSort::Name, tx);
        });

        let ids = crate::strings::with_locale("en", || visible_session_ids(&rt.state));
        assert_eq!(
            ids,
            vec!["s-a", "s-empty", "s-z"],
            "untitled sessions must sort under localized 'Untitled' rather than raw empty string"
        );

        rt.update(|s, tx| {
            session_actions::set_sort_by(s, SessionSort::Worktree, tx);
        });
        let wt_ids = crate::strings::with_locale("en", || visible_session_ids(&rt.state));
        assert_eq!(
            wt_ids,
            vec!["s-a", "s-empty", "s-z"],
            "worktree sort tie-breaker must also sort untitled sessions under localized 'Untitled'"
        );
    }

    #[test]
    fn cold_switch_attributes_agent_pending_input_to_active_chat_not_pending_selection() {
        use crate::{
            agent::{Handle, Ui as AgentUi},
            agent_api::{Form, FormOwner, Permission},
            backend::Backend,
        };
        use codenomad_client::catalog::{Project, Session};

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = Project {
            id: "ws-cold-switch".into(),
            path: "/repo".into(),
            temporary: false,
        };
        backend_a.workspace = project.id.clone();
        backend_a.session = "ses_a".into();
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_a.clone());
            l.project = Some(project.clone());
            l.sessions = vec![
                Session {
                    id: "ses_fav".into(),
                    title: "Favorite".into(),
                },
                Session {
                    id: "ses_a".into(),
                    title: "Active A".into(),
                },
                Session {
                    id: "ses_b".into(),
                    title: "Target B".into(),
                },
            ];
        }
        workspace::opened(&mut s, &project);
        let _ = workspace::bound(&mut s, &backend_a);
        s.show_chat();
        session_actions::seed_favorites_for_test(&mut s, &["ses_fav"]);

        let mut agent = AgentUi::new(Handle::test_for_session("ses_a"));
        agent.permissions.push(Permission {
            tool: None,
            diff: None,
            id: "perm-a".into(),
            session_id: "ses_a".into(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
            can_save: true,
        });
        agent.own_permissions_rev = 1;
        s.agent = Some(agent);

        launcher::fixture_pending_selection(&mut s, "ses_b", "Target B");
        assert_eq!(workspace::active_session(&s), Some("ses_a"));
        assert_eq!(launcher::pending_selection(&s), Some(("ses_b", "Target B")));
        assert_eq!(selected_session(&s), Some("ses_b"));

        let tree_perm = crate::strings::with_locale("en", || visible_session_ids(&s));
        assert_eq!(
            tree_perm,
            vec!["ses_a", "ses_fav", "ses_b"],
            "cold switch must keep own permission ranking on active session A, not pending target B"
        );

        s.screen.launcher_mut().unwrap().show_search = true;
        let search_perm = crate::strings::with_locale("en", || visible_session_ids(&s));
        assert_eq!(
            search_perm,
            vec!["ses_a", "ses_fav", "ses_b"],
            "Activity search must not grant priority_rank 2 to pending target B"
        );

        {
            let agent = s.agent.as_mut().unwrap();
            agent.permissions.clear();
            agent.own_permissions_rev = 2;
            agent.forms.push(Form {
                tool: None,
                infer_websearch: false,
                owner: FormOwner::Session,
                id: "form-a".into(),
                title: "Question".into(),
                fields: vec![],
            });
            agent.own_forms_rev = 1;
        }
        let search_form = crate::strings::with_locale("en", || visible_session_ids(&s));
        assert_eq!(
            search_form,
            vec!["ses_a", "ses_fav", "ses_b"],
            "Activity search must keep own form ranking on active session A"
        );
        s.screen.launcher_mut().unwrap().show_search = false;
        let tree_form = crate::strings::with_locale("en", || visible_session_ids(&s));
        assert_eq!(
            tree_form,
            vec!["ses_a", "ses_fav", "ses_b"],
            "tree mode must keep own form ranking on active session A"
        );

        // Switching to the launcher drops active_chat_id while selected_id remains ses_b.
        // With an empty handle session_id (where session_pending_input_ids cannot identify ses_a
        // and ranking depends solely on active_chat_id), the projection cache must invalidate and
        // stop attributing s.agent to ses_a.
        let mut fallback_agent = AgentUi::new(Handle::test_for_session(""));
        fallback_agent.forms.push(Form {
            tool: None,
            infer_websearch: false,
            owner: FormOwner::Session,
            id: "form-fallback".into(),
            title: "Question".into(),
            fields: vec![],
        });
        fallback_agent.own_forms_rev = 1;
        s.agent = Some(fallback_agent);
        let (chat_rows, _) = crate::strings::with_locale("en", || {
            visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[])
        });
        let chat_ids: Vec<&str> = chat_rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(chat_ids, vec!["ses_a", "ses_fav", "ses_b"]);

        s.show_launcher();
        assert_eq!(selected_session(&s), Some("ses_b"));
        let (launcher_rows, _) = crate::strings::with_locale("en", || {
            visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[])
        });
        assert!(
            !Rc::ptr_eq(&chat_rows, &launcher_rows),
            "projection cache must invalidate when active_chat_id changes independently of selected_id"
        );
        let launcher_ids: Vec<&str> = launcher_rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            launcher_ids,
            vec!["ses_fav", "ses_a", "ses_b"],
            "launcher screen must not attribute s.agent pending input to ses_a or pending target B"
        );
    }
}
