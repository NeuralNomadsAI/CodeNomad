use super::{FilterCandidate, ProjectedNode};
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Session},
    shell::session_actions::{self, SessionSort},
};
use codenomad_client::http::{ChildSession, SessionMeta};
use std::collections::HashMap;

pub(super) fn load_activity_updated(
    backend: Option<&Backend>,
    project: Option<&Project>,
    roots: &[&Session],
    children_map: &HashMap<String, Vec<ChildSession>>,
) -> HashMap<String, u64> {
    let Some((backend, project)) = backend.zip(project) else {
        return HashMap::new();
    };
    let ids = roots.iter().map(|row| row.id.as_str()).chain(
        children_map
            .values()
            .flatten()
            .map(|child| child.id.as_str()),
    );
    backend.session_updated_for_ids(project, ids)
}

pub(super) fn effective_created(meta: Option<&SessionMeta>, fallback_updated: u64) -> u64 {
    meta.filter(|m| m.created > 0)
        .map(|m| m.created)
        .or_else(|| meta.filter(|m| m.updated > 0).map(|m| m.updated))
        .unwrap_or(fallback_updated)
}

pub(super) fn display_title<'a>(title: &'a str, untitled: &'a str) -> &'a str {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        untitled
    } else {
        trimmed
    }
}

pub(super) fn sort_projected_nodes(
    s: &State,
    nodes: &mut [ProjectedNode],
    sort_by: SessionSort,
    untitled: &str,
) {
    match sort_by {
        SessionSort::Activity => {
            nodes.sort_by(|a, b| {
                (
                    !a.branch_needs_input,
                    !session_actions::is_favorite(s, &a.id),
                )
                    .cmp(&(
                        !b.branch_needs_input,
                        !session_actions::is_favorite(s, &b.id),
                    ))
                    .then_with(|| {
                        if a.branch_updated == 0 && b.branch_updated == 0 {
                            a.index.cmp(&b.index)
                        } else {
                            b.branch_updated
                                .cmp(&a.branch_updated)
                                .then_with(|| b.updated.cmp(&a.updated))
                                .then_with(|| b.id.cmp(&a.id))
                        }
                    })
            });
        }
        SessionSort::Created => {
            nodes.sort_by(|a, b| {
                (
                    !a.branch_needs_input,
                    !session_actions::is_favorite(s, &a.id),
                )
                    .cmp(&(
                        !b.branch_needs_input,
                        !session_actions::is_favorite(s, &b.id),
                    ))
                    .then_with(|| {
                        if a.created == 0 && b.created == 0 {
                            a.index.cmp(&b.index)
                        } else {
                            b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id))
                        }
                    })
            });
        }
        SessionSort::Name => {
            nodes.sort_by(|a, b| {
                session_actions::compare_locale(
                    s,
                    display_title(&a.title, untitled),
                    display_title(&b.title, untitled),
                )
                .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
        SessionSort::Worktree => {
            nodes.sort_by(|a, b| {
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
}

pub(super) fn sort_filter_candidates(
    s: &State,
    matches: &mut [FilterCandidate],
    sort_by: SessionSort,
    untitled: &str,
) {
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
        SessionSort::Created => {
            matches.sort_by(|a, b| {
                if a.created == 0 && b.created == 0 {
                    a.index.cmp(&b.index)
                } else {
                    b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id))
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
}
