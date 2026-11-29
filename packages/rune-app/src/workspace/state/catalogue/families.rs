use crate::catalog::{Member, Session};
use codenomad_client::{git::Worktree, http::ChildSession, same_server_path};
use std::collections::{HashMap, HashSet};

/// Exact host/service locations establish ownership; native project IDs only discover candidates.
/// Returns `(root_sessions, owned_children)` so foreign-clone children never leak into this workspace.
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
    let mut roots = HashSet::new();
    let mut resolved = HashMap::new();
    for (&id, member) in &by_id {
        if selected == Some(id)
            || same_server_path(&member.directory, opened)
            || trees.iter().any(|tree| {
                same_server_path(&member.directory, &tree.directory)
                    || tree
                        .service_directory
                        .as_ref()
                        .is_some_and(|path| same_server_path(&member.directory, path))
            })
        {
            if let Some(root) = root(id, &by_id, &mut resolved) {
                roots.insert(root);
            }
        }
    }
    let mut latest_updated: HashMap<&str, u64> = HashMap::new();
    for (&id, member) in &by_id {
        if let Some(root_id) = root(id, &by_id, &mut resolved) {
            let entry = latest_updated.entry(root_id).or_insert(0);
            *entry = (*entry).max(member.updated);
        }
    }
    let mut out: Vec<(u64, Session)> = members
        .iter()
        .filter(|m| roots.contains(m.session.id.as_str()))
        .map(|m| {
            let updated = latest_updated
                .get(m.session.id.as_str())
                .copied()
                .unwrap_or(m.updated);
            (updated, m.session.clone())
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
    // Match Solid `projectSessionFamilies` ("activity"): latestUpdated desc, then id desc.
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
    (
        out.into_iter().map(|(_, session)| session).collect(),
        children,
    )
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
        Member {
            session: Session {
                id: id.into(),
                title: id.into(),
            },
            directory: directory.into(),
            parent: parent.map(str::to_owned),
            updated,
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
}
