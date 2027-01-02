use super::{FilterCandidate, ProjectedNode, VisibleRow};
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Session},
    launcher::Launcher,
    scroll_hover::HOVER_SESSION_LIST,
    shell::session_actions::{self, SessionSort},
};
use codenomad_client::http::{ChildSession, SessionMeta};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};
use unicode_normalization::UnicodeNormalization;

/// Lower case without Latin accents, to match what was typed against a title. Only a Latin
/// letter is taken apart: が, क़, שׁ and й are letters of their own.
pub(super) fn fold(text: &str) -> String {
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

pub(super) fn hold_activity_order(s: &State, l: &Launcher) -> bool {
    s.shell.visible(0)
        && ((s.tool_diff_preferences.hovered_other_scrollers & HOVER_SESSION_LIST != 0)
            || l.hovered_session_row.is_some()
            || l.open_session_menu.is_some())
}

pub(in crate::shell::sidebar) fn has_deferred_activity_reorder(s: &State) -> bool {
    let cache = s.session_actions.projection_cache.borrow();
    let Some(cached) = cache.as_ref() else {
        return false;
    };
    cached.deferred_activity
        || (cached.key.sort_by == SessionSort::Activity
            && s.screen
                .launcher()
                .and_then(|l| l.connection.as_ref())
                .is_some_and(|b| b.session_meta_version() != cached.key.meta_version))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_activity_hold(
    s: &State,
    l: &Launcher,
    sort_by: SessionSort,
    scope: &Option<(String, String, u64)>,
    tab_key: &Option<String>,
    search: &Option<super::SearchProjectionKey>,
    live_meta_version: u64,
) -> (u64, Option<Rc<HashMap<String, u64>>>, bool) {
    if sort_by == SessionSort::Activity && hold_activity_order(s, l) {
        let cache = s.session_actions.projection_cache.borrow();
        if let Some(cached) = cache.as_ref()
            && !cached.rows.is_empty()
            && cached.key.scope == *scope
            && cached.key.tab_key == *tab_key
            && cached.key.show_search == l.show_search
            && cached.key.sort_by == SessionSort::Activity
            && cached.key.search == *search
            && let Some(frozen) = cached.activity_updated.as_ref()
        {
            return (
                cached.key.meta_version,
                Some(Rc::clone(frozen)),
                live_meta_version != cached.key.meta_version,
            );
        }
    }
    (live_meta_version, None, false)
}

pub(super) fn flatten_projected_siblings(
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

pub(super) fn load_activity_updated(
    backend: Option<&Backend>,
    project: Option<&Project>,
    roots: &[&Session],
    children_map: &HashMap<String, Vec<ChildSession>>,
    held: Option<Rc<HashMap<String, u64>>>,
) -> Rc<HashMap<String, u64>> {
    let all_ids = || {
        roots.iter().map(|row| row.id.as_str()).chain(
            children_map
                .values()
                .flatten()
                .map(|child| child.id.as_str()),
        )
    };
    if let Some(frozen) = held {
        let missing: Vec<&str> = all_ids().filter(|id| !frozen.contains_key(*id)).collect();
        if missing.is_empty() {
            return frozen;
        }
        let mut merged = (*frozen).clone();
        if let Some((backend, project)) = backend.zip(project) {
            merged.extend(backend.session_updated_for_ids(project, missing.iter().copied()));
        }
        for id in missing {
            if !merged.contains_key(id) {
                merged.insert(id.to_owned(), 0);
            }
        }
        return Rc::new(merged);
    }
    let mut updated = backend
        .zip(project)
        .map(|(backend, project)| backend.session_updated_for_ids(project, all_ids()))
        .unwrap_or_default();
    for id in all_ids() {
        if !updated.contains_key(id) {
            updated.insert(id.to_owned(), 0);
        }
    }
    Rc::new(updated)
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
