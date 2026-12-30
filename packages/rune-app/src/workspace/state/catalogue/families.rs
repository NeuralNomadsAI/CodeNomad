use crate::catalog::{Member, Session};
use codenomad_client::{git::Worktree, http::ChildSession, server_path_comparison_key};
use std::collections::{HashMap, HashSet};

/// Locations inside this project's checkouts establish ownership (the server lists no other
/// repository's folder); native project IDs only discover candidates.
/// Returns `(root_sessions, owned_children)` so foreign-clone and unserved-directory children
/// never leak into this workspace (matching Solid `selectWorkspaceSessionFamilies` +
/// `isWorkspaceServedDirectory` + `getListedSessionMap`).
pub(super) fn project(
    members: Vec<Member>,
    opened: &str,
    trees: &[Worktree],
    selected: Option<&str>,
) -> (Vec<Session>, Vec<ChildSession>) {
    let by_id: HashMap<_, _> = members
        .iter()
        .filter(|m| !m.session.id.starts_with("ses_cn_schedule_"))
        .map(|m| (m.session.id.as_str(), m))
        .collect();
    let owned_index = OwnedPaths::new(opened, trees);
    let mut roots = HashSet::new();
    let mut resolved = HashMap::new();
    for (&id, member) in &by_id {
        if selected == Some(id) || owned_index.is_served(&member.directory) {
            if let Some(root) = root(id, &by_id, &mut resolved) {
                roots.insert(root);
            }
        }
    }
    let mut served_children: HashSet<&str> = HashSet::new();
    for (&id, member) in &by_id {
        if member.parent.is_none() {
            continue;
        }
        let Some(root_id) = root(id, &by_id, &mut resolved) else {
            continue;
        };
        if !roots.contains(root_id) {
            continue;
        }
        if selected == Some(id) || owned_index.is_served(&member.directory) {
            // Keep served/selected child and every intermediate ancestor up to its root.
            let mut cur = id;
            let mut seen = HashSet::new();
            while cur != root_id && seen.insert(cur) {
                served_children.insert(cur);
                let Some(parent_id) = by_id.get(cur).and_then(|m| m.parent.as_deref()) else {
                    break;
                };
                cur = parent_id;
            }
        }
    }
    let mut children_by_parent: HashMap<&str, Vec<&str>> = HashMap::new();
    for (&id, member) in &by_id {
        if let Some(parent_id) = member.parent.as_deref()
            && parent_id != id
            && by_id.contains_key(parent_id)
            && served_children.contains(id)
        {
            children_by_parent.entry(parent_id).or_default().push(id);
        }
    }
    // Match Solid `projectUnarchivedSessionThreads` + `buildThread`: compute subtree `latestUpdated`
    // iteratively over surviving unarchived branches (retaining an archived branch only when it holds `selected`).
    let mut latest_updated: HashMap<&str, u64> = HashMap::new();
    for &root_id in &roots {
        collect_subtree_latest(
            root_id,
            selected,
            &by_id,
            &children_by_parent,
            &mut latest_updated,
        );
    }
    let mut out: Vec<(u64, u64, Session)> = members
        .iter()
        .filter(|m| roots.contains(m.session.id.as_str()))
        .map(|m| {
            let updated = latest_updated
                .get(m.session.id.as_str())
                .copied()
                .unwrap_or(m.updated);
            (updated, m.updated, m.session.clone())
        })
        .collect();
    let children: Vec<ChildSession> = members
        .iter()
        .filter_map(|m| {
            let parent_id = m.parent.as_deref()?;
            if m.session.id.starts_with("ses_cn_schedule_")
                || parent_id.starts_with("ses_cn_schedule_")
                || parent_id == m.session.id
                || !by_id.contains_key(parent_id)
                || !served_children.contains(m.session.id.as_str())
            {
                return None;
            }
            let root_id = root(m.session.id.as_str(), &by_id, &mut resolved)?;
            roots.contains(root_id).then(|| ChildSession {
                id: m.session.id.clone(),
                title: m.session.title.clone(),
                parent_id: parent_id.to_owned(),
                updated: m.updated,
            })
        })
        .collect();
    // Match Solid `buildSessionThreadsFromMap` + `projectSessionFamilies` ("activity"):
    // latestUpdated desc, then own updated desc, then id desc.
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.id.cmp(&a.2.id))
    });
    (
        out.into_iter().map(|(_, _, session)| session).collect(),
        children,
    )
}

fn collect_subtree_latest<'a>(
    root_id: &'a str,
    selected: Option<&str>,
    by_id: &HashMap<&'a str, &'a Member>,
    children_by_parent: &HashMap<&'a str, Vec<&'a str>>,
    out: &mut HashMap<&'a str, u64>,
) {
    let mut visited = HashSet::new();
    let mut order: Vec<(&'a str, bool)> = Vec::new();
    let mut stack = vec![(root_id, false)];
    while let Some((id, inherited_archived)) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(member) = by_id.get(id) else {
            continue;
        };
        let archived = inherited_archived || member.archived;
        order.push((id, archived));
        if let Some(children) = children_by_parent.get(id) {
            for &child_id in children {
                if !visited.contains(child_id) {
                    stack.push((child_id, archived));
                }
            }
        }
    }
    let mut results: HashMap<&'a str, (bool, Option<u64>)> = HashMap::with_capacity(order.len());
    for (id, archived) in order.into_iter().rev() {
        let Some(member) = by_id.get(id) else {
            continue;
        };
        let mut live = selected == Some(id);
        let mut latest = member.updated;
        if let Some(children) = children_by_parent.get(id) {
            for &child_id in children {
                if let Some(&(child_live, child_latest)) = results.get(child_id) {
                    live |= child_live;
                    if let Some(child_updated) = child_latest {
                        latest = latest.max(child_updated);
                    }
                }
            }
        }
        if archived && !live {
            results.insert(id, (false, None));
        } else {
            out.insert(id, latest);
            results.insert(id, (live, Some(latest)));
        }
    }
}

#[cfg(test)]
pub(super) fn rows(
    members: Vec<Member>,
    opened: &str,
    trees: &[Worktree],
    selected: Option<&str>,
) -> Vec<Session> {
    project(members, opened, trees, selected).0
}

struct OwnedPaths {
    exact: HashSet<(bool, String)>,
    tree_prefixes: Vec<(bool, String)>,
}

pub(in crate::workspace::state) fn exact_key(path: &str) -> Option<(bool, String)> {
    server_path_comparison_key(path).map(|key| (path.starts_with('/'), key.into_owned()))
}

pub(in crate::workspace::state) fn owned_directory_keys(
    opened: &str,
    trees: &[Worktree],
) -> HashSet<(bool, String)> {
    OwnedPaths::new(opened, trees).exact
}

pub(in crate::workspace::state) fn path_within_or_equal(
    child: &(bool, String),
    parent: &(bool, String),
) -> bool {
    if child.0 != parent.0 {
        return false;
    }
    if child.1 == parent.1 {
        return true;
    }
    if parent.0 && parent.1.is_empty() {
        return child.1.starts_with('/');
    }
    child.1.starts_with(parent.1.as_str()) && child.1.as_bytes().get(parent.1.len()) == Some(&b'/')
}

pub(in crate::workspace::state) fn path_strictly_within(
    child: &(bool, String),
    parent: &(bool, String),
) -> bool {
    child.1 != parent.1 && path_within_or_equal(child, parent)
}

fn prefix_key(path: &str) -> Option<(bool, String)> {
    let (is_posix, key) = exact_key(path)?;
    if is_posix && key.is_empty() {
        Some((true, "/".to_owned()))
    } else {
        Some((is_posix, key))
    }
}

impl OwnedPaths {
    fn new(opened: &str, trees: &[Worktree]) -> Self {
        let mut exact = HashSet::with_capacity(trees.len() * 2 + 1);
        let mut tree_prefixes = Vec::with_capacity(trees.len() * 2);
        let mut seen_prefixes = HashSet::with_capacity(trees.len() * 2);
        if let Some(key) = exact_key(opened) {
            exact.insert(key);
        }
        for tree in trees {
            if let Some(key) = exact_key(&tree.directory) {
                exact.insert(key);
            }
            if let Some(prefix) = prefix_key(&tree.directory)
                && seen_prefixes.insert(prefix.clone())
            {
                tree_prefixes.push(prefix);
            }
            if let Some(service) = tree.service_directory.as_deref() {
                if let Some(key) = exact_key(service) {
                    exact.insert(key);
                }
                if let Some(prefix) = prefix_key(service)
                    && seen_prefixes.insert(prefix.clone())
                {
                    tree_prefixes.push(prefix);
                }
            }
        }
        Self {
            exact,
            tree_prefixes,
        }
    }

    fn matches_exact(&self, directory: &str) -> bool {
        exact_key(directory).is_some_and(|key| self.exact.contains(&key))
    }

    /// Mirror Solid `isWorkspaceServedDirectory`: a session directory is served if it matches the
    /// opened folder exactly or lies inside any registered worktree (`directory` or `service_directory`).
    fn is_served(&self, directory: &str) -> bool {
        if self.matches_exact(directory) {
            return true;
        }
        let Some((target_posix, target)) = prefix_key(directory) else {
            return false;
        };
        self.tree_prefixes.iter().any(|(root_posix, root)| {
            if *root_posix != target_posix {
                return false;
            }
            if root == "/" {
                target.starts_with('/')
            } else {
                target
                    .strip_prefix(root.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            }
        })
    }
}

fn root<'a>(
    start: &'a str,
    members: &HashMap<&'a str, &'a Member>,
    resolved: &mut HashMap<&'a str, Option<&'a str>>,
) -> Option<&'a str> {
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    let mut id = start;
    let root = loop {
        if let Some(root) = resolved.get(id) {
            break *root;
        }
        if !seen.insert(id) {
            break None;
        }
        path.push(id);
        match members.get(id).map(|m| m.parent.as_deref()) {
            Some(None) => break Some(id),
            Some(Some(parent)) if parent.starts_with("ses_cn_schedule_") => break None,
            Some(Some(parent)) if members.contains_key(parent) => id = parent,
            Some(Some(_)) | None => break None,
        }
    };
    resolved.extend(path.into_iter().map(|id| (id, root)));
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, directory: &str, parent: Option<&str>) -> Member {
        member_at(id, directory, parent, 0)
    }

    fn member_at(id: &str, directory: &str, parent: Option<&str>, updated: u64) -> Member {
        member_archived(id, directory, parent, updated, false)
    }

    fn member_archived(
        id: &str,
        directory: &str,
        parent: Option<&str>,
        updated: u64,
        archived: bool,
    ) -> Member {
        Member {
            session: Session {
                id: id.into(),
                title: id.into(),
            },
            directory: directory.into(),
            parent: parent.map(str::to_owned),
            updated,
            created: updated,
            archived,
            interrupted_idle: None,
        }
    }

    #[test]
    fn families_follow_owned_host_and_service_directories_not_clone_identity() {
        let host = "D:/main";
        let linked = Worktree {
            head: None,
            slug: "linked".into(),
            label: None,
            directory: "D:/linked".into(),
            service_directory: Some("/mnt/d/linked".into()),
            branch: None,
            missing: false,
        };
        let members = vec![
            member("linked-child", "/mnt/d/linked", Some("family")),
            member("family", "D:/clone", None),
            member("foreign", "D:/clone", None),
            member("local", "d:/MAIN", None),
            member("loop", host, Some("loop")),
        ];
        let ids = |members, trees: &[Worktree]| {
            rows(members, host, trees, None)
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(members.clone(), &[]), ["local"]);
        assert_eq!(ids(members, &[linked]), ["local", "family"]);
    }

    #[test]
    fn roots_in_a_subfolder_of_a_checkout_are_listed() {
        let checkout = Worktree {
            head: None,
            slug: "root".into(),
            label: None,
            directory: "D:/main".into(),
            service_directory: None,
            branch: None,
            missing: false,
        };
        let members = vec![
            member("inside", "D:/main/packages/app", None),
            member("outside", "D:/clone/app", None),
        ];
        let ids: Vec<_> = rows(members, "D:/main", &[checkout], None)
            .into_iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, ["inside"]);
    }

    #[test]
    fn families_sort_by_latest_updated_desc_then_id_desc_matching_solid() {
        let host = "D:/main";
        // Equal timestamps tie-break by id descending (`ses_short` before `ses_long`).
        let tied = vec![
            member_at("ses_long", host, None, 1),
            member_at("ses_short", host, None, 1),
        ];
        let ids: Vec<_> = rows(tied, host, &[], None)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["ses_short", "ses_long"]);

        // Newer descendant activity lifts its parent family ahead of older roots.
        let activity = vec![
            member_at("ses_older", host, None, 100),
            member_at("ses_newer", host, None, 200),
            member_at("ses_child_active", host, Some("ses_older"), 500),
        ];
        let ids: Vec<_> = rows(activity, host, &[], None)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["ses_older", "ses_newer"]);
    }

    #[test]
    fn sh16_sh18_owned_roots_survive_and_foreign_and_scheduled_children_excluded() {
        let host = "D:/main";
        let members = vec![
            member_at("m12", host, None, 250),
            member_at("m12-child", host, Some("m12"), 260),
            member_at("orphan-local", host, Some("missing-parent"), 300),
            member_at("sched-child", host, Some("ses_cn_schedule_daily"), 350),
            member_at("foreign-root", "D:/foreign-clone", None, 400),
            member_at(
                "foreign-child",
                "D:/foreign-clone",
                Some("foreign-root"),
                410,
            ),
        ];
        let (roots, children) = project(members, host, &[], None);
        let root_ids: Vec<_> = roots.iter().map(|r| r.id.as_str()).collect();
        let child_ids: Vec<_> = children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            root_ids,
            ["m12"],
            "SH16/SH48 owned roots survive while orphan subsessions, scheduled children and foreign clones are excluded"
        );
        assert_eq!(
            child_ids,
            ["m12-child"],
            "SH18 foreign-clone children must never leak into workspace child map"
        );
    }

    #[test]
    fn sh48_subsession_with_missing_parent_is_never_promoted_to_root() {
        let host = "D:/main";
        let members = vec![
            member_at("real-root", host, None, 100),
            member_at("real-child", host, Some("real-root"), 150),
            member_at("orphan-sub", host, Some("ses_missing_worktree_parent"), 500),
            member_at("orphan-grandchild", host, Some("orphan-sub"), 600),
            member_at("cycle-a", host, Some("cycle-b"), 700),
            member_at("cycle-b", host, Some("cycle-a"), 710),
        ];

        // Neither an orphan subsession, its descendants, nor a cycle may be promoted to root
        // even when in the opened directory or explicitly selected (matching `session-tree.ts:154`).
        for selected in [None, Some("orphan-sub"), Some("orphan-grandchild")] {
            let (roots, children) = project(members.clone(), host, &[], selected);
            let root_ids: Vec<_> = roots.iter().map(|r| r.id.as_str()).collect();
            let child_ids: Vec<_> = children.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(
                root_ids,
                ["real-root"],
                "selected={selected:?}: only true parentless roots may appear as roots"
            );
            assert_eq!(
                child_ids,
                ["real-child"],
                "selected={selected:?}: only children of listed roots may appear in child map"
            );
        }
    }

    #[test]
    fn ba9_ba10_archived_descendants_do_not_lift_parent_and_ties_break_by_own_updated() {
        let host = "D:/main";
        let members = vec![
            // Root A has older own updated (100) and a newer ARCHIVED child (900).
            member_at("root-a", host, None, 100),
            member_archived("child-a-archived", host, Some("root-a"), 900, true),
            // Root B has own updated 500 and no children: must sort ahead of Root A.
            member_at("root-b", host, None, 500),
            // Root C and Root D share the same latestUpdated (700) via a child on C,
            // while D has higher own updated (700 vs 200): D must precede C (session-tree.ts:279).
            member_at("root-c", host, None, 200),
            member_at("child-c", host, Some("root-c"), 700),
            member_at("root-d", host, None, 700),
        ];
        let ids: Vec<_> = rows(members.clone(), host, &[], None)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            ids,
            ["root-d", "root-c", "root-b", "root-a"],
            "archived descendants must not lift root-a above root-b, and ties break by own updated"
        );

        // When the archived child is explicitly selected, its branch stays live and lifts root-a.
        let ids_selected: Vec<_> = rows(members, host, &[], Some("child-a-archived"))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids_selected[0], "root-a");
    }

    #[test]
    fn ba31_unserved_directory_children_are_excluded_from_owned_children() {
        let host = "D:/main";
        let active_wt = Worktree {
            head: None,
            slug: "active".into(),
            label: None,
            directory: "D:/wt-active".into(),
            service_directory: None,
            branch: None,
            missing: false,
        };
        let members = vec![
            member_at("root-local", host, None, 100),
            // Child left in a deleted worktree under `<folder>/.codenomad/worktrees/...`
            // with no registered worktree covering it: Solid drops it because `folder` is exact-match.
            member_at(
                "child-deleted-nested-wt",
                "D:/main/.codenomad/worktrees/deleted",
                Some("root-local"),
                900,
            ),
            // Child moved away to a completely separate directory.
            member_at("child-moved-away", "D:/deleted-wt", Some("root-local"), 800),
            member_at("root-with-served", host, None, 200),
            // Child inside a subfolder of a registered worktree remains served.
            member_at(
                "child-served-wt-sub",
                "D:/wt-active/packages/app",
                Some("root-with-served"),
                250,
            ),
        ];
        let (roots, children) = project(members.clone(), host, &[active_wt.clone()], None);
        let root_ids: Vec<_> = roots.iter().map(|r| r.id.as_str()).collect();
        let child_ids: Vec<_> = children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            root_ids,
            ["root-with-served", "root-local"],
            "BA31 moved-away children in unserved directories must not lift root-local above root-with-served"
        );
        assert_eq!(
            child_ids,
            ["child-served-wt-sub"],
            "BA31 unserved-directory children must be excluded from owned_children so root-local renders no phantom chevron"
        );

        // Explicitly selecting a moved-away child retains its branch.
        let (_, selected_children) = project(members, host, &[active_wt], Some("child-moved-away"));
        let selected_child_ids: Vec<_> = selected_children.iter().map(|c| c.id.as_str()).collect();
        assert!(
            selected_child_ids.contains(&"child-moved-away"),
            "selected child must remain accessible even outside served directories"
        );
    }

    #[test]
    fn owned_paths_edge_cases_unc_posix_case_backslash_and_prefix_boundary() {
        let unc_wt = Worktree {
            head: None,
            slug: "unc".into(),
            label: None,
            directory: r"\\Server\Share\Repo".into(),
            service_directory: None,
            branch: None,
            missing: false,
        };
        let posix_wt = Worktree {
            head: None,
            slug: "posix".into(),
            label: None,
            directory: "/Work/Repo".into(),
            service_directory: Some(r"/work/a\b".into()),
            branch: None,
            missing: false,
        };
        let prefix_wt = Worktree {
            head: None,
            slug: "wt".into(),
            label: None,
            directory: "/a/wt".into(),
            service_directory: None,
            branch: None,
            missing: false,
        };
        let owned = OwnedPaths::new(r"\\Server\Share\Opened", &[unc_wt, posix_wt, prefix_wt]);

        // Windows UNC matches case-insensitively with slash normalization, never POSIX `//`.
        assert!(owned.matches_exact(r"\\server\SHARE\opened\"));
        assert!(owned.matches_exact(r"\\server/share/repo"));
        assert!(owned.is_served(r"\\server\share\repo\sub"));
        assert!(!owned.matches_exact("//server/share/opened"));
        assert!(!owned.matches_exact("//server/share/repo"));
        assert!(!owned.is_served("//server/share/repo/sub"));

        // POSIX preserves case and literal backslashes.
        assert!(owned.matches_exact("/Work/Repo"));
        assert!(owned.is_served("/Work/Repo/sub"));
        assert!(!owned.matches_exact("/work/repo"));
        assert!(!owned.is_served("/work/repo/sub"));
        assert!(owned.matches_exact(r"/work/a\b"));
        assert!(owned.is_served(r"/work/a\b/sub"));
        assert!(!owned.matches_exact("/work/a/b"));
        assert!(!owned.is_served("/work/a/b/sub"));

        // Prefix containment enforces a segment boundary (`/a/wt` must not match `/a/wt2`).
        assert!(owned.matches_exact("/a/wt"));
        assert!(owned.is_served("/a/wt/nested"));
        assert!(!owned.matches_exact("/a/wt2"));
        assert!(!owned.is_served("/a/wt2"));
        assert!(!owned.is_served("/a/wt2/nested"));
    }
}
