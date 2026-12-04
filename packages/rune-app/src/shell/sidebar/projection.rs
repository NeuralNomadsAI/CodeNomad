use crate::{
    State,
    backend::Backend,
    catalog::Project,
    launcher::{self, search::Search},
    shell::session_actions::{self, ArchiveFilter, SessionSort},
    strings::t,
    workspace::{self, SessionRowStatus},
};
use std::collections::{HashMap, HashSet};

const MAX_TREE_DEPTH: usize = 8;

pub(super) struct VisibleRow {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) depth: usize,
    pub(super) is_subsession: bool,
    pub(super) has_children: bool,
    pub(super) expanded: bool,
    pub(super) parent_archived: bool,
    pub(super) descendants: Vec<(String, bool)>,
}

struct ProjectedNode {
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    archived: bool,
    branch_live: bool,
    children: Vec<ProjectedNode>,
    descendants: Vec<(String, bool)>,
}

fn node_is_live(s: &State, id: &str, selected_id: Option<&str>) -> bool {
    if selected_id == Some(id) {
        return true;
    }
    matches!(
        workspace::session_badge_state(s, id),
        Some(
            SessionRowStatus::NeedsPermission
                | SessionRowStatus::NeedsInput
                | SessionRowStatus::Retrying { .. }
                | SessionRowStatus::Working
                | SessionRowStatus::Compacting
        )
    )
}

/// Single-pass bottom-up tree projection matching Solid `projectUnarchivedSessionThreads`:
/// excludes archived root and child branches unless carrying the active session or live running
/// work, propagates archived state from roots into descendants, and avoids repeated mutex-locking
/// subtree walks when many subsessions are unfolded.
#[allow(clippy::too_many_arguments)]
fn project_node(
    s: &State,
    backend: Option<&Backend>,
    project: Option<&Project>,
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    inherited_archived: bool,
    selected_id: Option<&str>,
    active_path: &mut HashSet<String>,
) -> Option<ProjectedNode> {
    if !active_path.insert(id.clone()) {
        return None;
    }
    let archived = inherited_archived
        || backend
            .zip(project)
            .is_some_and(|(backend, project)| backend.is_session_archived(project, &id));
    let mut branch_live = node_is_live(s, &id, selected_id);
    let mut children = Vec::new();
    let mut descendants = Vec::new();
    if depth < MAX_TREE_DEPTH
        && let (Some(backend), Some(project)) = (backend, project)
    {
        for child in backend.session_children(project, &id) {
            if let Some(projected) = project_node(
                s,
                Some(backend),
                Some(project),
                child.id,
                child.title,
                depth + 1,
                true,
                archived,
                selected_id,
                active_path,
            ) {
                branch_live |= projected.branch_live;
                descendants.push((projected.id.clone(), projected.archived));
                descendants.extend(projected.descendants.iter().cloned());
                children.push(projected);
            }
        }
    }
    active_path.remove(&id);
    if archived && !branch_live {
        return None;
    }
    Some(ProjectedNode {
        id,
        title,
        depth,
        is_subsession,
        archived,
        branch_live,
        children,
        descendants,
    })
}

fn flatten_projected_node(
    s: &State,
    node: ProjectedNode,
    emitted: &mut HashSet<String>,
    out: &mut Vec<VisibleRow>,
) {
    if !emitted.insert(node.id.clone()) {
        return;
    }
    let has_children = node
        .children
        .iter()
        .any(|child| !emitted.contains(&child.id));
    let expanded = has_children && session_actions::is_expanded(s, &node.id);
    out.push(VisibleRow {
        id: node.id,
        title: node.title,
        depth: node.depth,
        is_subsession: node.is_subsession,
        has_children,
        expanded,
        parent_archived: node.archived,
        descendants: node.descendants,
    });
    if expanded {
        for child in node.children {
            flatten_projected_node(s, child, emitted, out);
        }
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
    backend: Option<&Backend>,
    project: Option<&Project>,
    worktree_labels: &HashMap<(bool, String), String>,
    active_worktree: Option<&WorktreeOption>,
    archive_filter: ArchiveFilter,
    favorites_only: bool,
    filter: &str,
    remote_search: bool,
    local_id_only: bool,
    remote_ids: &HashSet<&str>,
    untitled: &str,
    selected_id: Option<&str>,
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
    let archived = backend
        .zip(project)
        .is_some_and(|(b, p)| b.is_session_archived(p, &id));
    let directory = backend
        .zip(project)
        .and_then(|(b, p)| b.cached_session_directory(p, &id))
        .unwrap_or_default();
    let updated = child_updated.max(
        backend
            .zip(project)
            .map_or(0, |(b, p)| b.cached_session_updated(p, &id)),
    );
    let archive_ok = archive_filter
        .constraint()
        .is_none_or(|want| want == archived);
    let worktree_ok = active_worktree.is_none_or(|wt| worktree_matches_dir(wt, &directory));
    let favorite = session_actions::is_favorite(s, &id);
    let favorite_ok = !favorites_only || favorite;
    let query_ok = filter.is_empty() || {
        let display = if title.trim().is_empty() {
            untitled
        } else {
            title.trim()
        };
        (!local_id_only && display.to_lowercase().contains(filter))
            || id.to_lowercase().contains(filter)
    };
    if archive_ok
        && worktree_ok
        && favorite_ok
        && query_ok
        && (remote_search || !remote_ids.contains(id.as_str()))
    {
        let needs_input = matches!(
            workspace::session_badge_state(s, &id),
            Some(SessionRowStatus::NeedsPermission | SessionRowStatus::NeedsInput)
        ) || (selected_id == Some(id.as_str())
            && s.agent
                .as_ref()
                .is_some_and(|a| a.has_own_permissions() || a.has_own_forms()));
        let priority_rank = if needs_input {
            2
        } else if favorite {
            1
        } else {
            0
        };
        let worktree_label = worktree_label_for_dir(worktree_labels, &directory);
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
    if let (Some(b), Some(p)) = (backend, project) {
        for child in b.session_children(p, &id) {
            collect_filter_candidates(
                s,
                Some(b),
                Some(p),
                worktree_labels,
                active_worktree,
                archive_filter,
                favorites_only,
                filter,
                remote_search,
                local_id_only,
                remote_ids,
                untitled,
                selected_id,
                child.id,
                child.title,
                true,
                child.updated,
                depth + 1,
                visited,
                out,
            );
        }
    }
}

/// Moves each row with known family activity above the rows just before it whose known activity
/// is older. A row of unknown activity holds the listing's place: the server lists newest first,
/// and its rows' activity can still be loading.
fn lift_by_activity(rows: &mut [&crate::catalog::Session], activity: &HashMap<String, u64>) {
    for i in 1..rows.len() {
        let Some(&latest) = activity.get(&rows[i].id) else {
            continue;
        };
        let mut j = i;
        while j > 0
            && activity
                .get(&rows[j - 1].id)
                .is_some_and(|&above| above < latest)
        {
            rows.swap(j - 1, j);
            j -= 1;
        }
    }
}

fn visible_rows(s: &State, l: &launcher::Launcher) -> (Vec<VisibleRow>, usize) {
    let worktree_options = if l.show_search {
        worktree_filter_options(s)
    } else {
        Vec::new()
    };
    visible_rows_with_options(s, l, &worktree_options)
}

pub(super) fn visible_rows_with_options(
    s: &State,
    l: &launcher::Launcher,
    worktree_options: &[WorktreeOption],
) -> (Vec<VisibleRow>, usize) {
    let backend = l.connection.as_ref();
    let project = l.project.as_ref();
    let selected_id = selected_session(s);
    let catalogue = || l.sessions.iter().chain(&l.linked.rows);
    if !l.show_search {
        let mut seen_roots = HashSet::new();
        let mut favorites = Vec::new();
        let mut others = Vec::new();
        for row in catalogue() {
            if !seen_roots.insert(row.id.as_str()) {
                continue;
            }
            if session_actions::is_favorite(s, &row.id) {
                favorites.push(row);
            } else {
                others.push(row);
            }
        }
        // Families order by their latest activity, descendants included, as the web app does: a
        // conversation whose subagent worked last comes first from the first listing, before its
        // own row changes.
        if let Some(activity) = backend
            .zip(project)
            .map(|(b, p)| b.cached_session_activity_map(p))
        {
            lift_by_activity(&mut favorites, &activity);
            lift_by_activity(&mut others, &activity);
        }
        let mut emitted = HashSet::new();
        let mut active_path = HashSet::new();
        let mut rows = Vec::with_capacity(favorites.len() + others.len());
        for row in favorites.into_iter().chain(others) {
            if let Some(projected) = project_node(
                s,
                backend,
                project,
                row.id.clone(),
                row.title.clone(),
                0,
                false,
                false,
                selected_id,
                &mut active_path,
            ) {
                flatten_projected_node(s, projected, &mut emitted, &mut rows);
            }
        }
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

    let remote_rows = Search::current_rows(s, l);
    let remote_complete = Search::exhaustive(s, l);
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
            backend,
            project,
            &worktree_labels,
            active_worktree,
            archive_filter,
            favorites_only,
            &filter,
            remote,
            !remote && remote_complete,
            &remote_ids,
            untitled,
            selected_id,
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
                session_actions::compare_locale(s, &a.title, &b.title)
                    .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
        SessionSort::Worktree => {
            matches.sort_by(|a, b| {
                session_actions::compare_locale(s, &a.worktree_label, &b.worktree_label)
                    .then_with(|| session_actions::compare_locale(s, &a.title, &b.title))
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
    let rows = matches
        .into_iter()
        .map(|c| VisibleRow {
            id: c.id,
            title: c.title,
            depth: 0,
            is_subsession: c.is_subsession,
            has_children: false,
            expanded: false,
            parent_archived: c.archived,
            descendants: Vec::new(),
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
    visible_rows(s, l).0.into_iter().map(|row| row.id).collect()
}

pub(in crate::shell) fn visible_session_titles(
    s: &State,
) -> std::collections::HashMap<String, String> {
    let Some(l) = s.screen.launcher() else {
        return Default::default();
    };
    visible_rows(s, l)
        .0
        .into_iter()
        .map(|row| (row.id, row.title))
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
}
