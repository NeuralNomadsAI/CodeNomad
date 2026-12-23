//! Which rows show, and under which section: favorites, recents, then providers.
use super::Entry;
use crate::strings::t;
use std::collections::{HashMap, HashSet};

pub(super) fn is_favorite(
    favorites: &HashSet<(&str, &str)>,
    provider_id: &str,
    model_id: &str,
) -> bool {
    !provider_id.is_empty() && !model_id.is_empty() && favorites.contains(&(provider_id, model_id))
}

fn recent_rank(
    ranks: &HashMap<(&str, &str), usize>,
    provider_id: &str,
    model_id: &str,
) -> Option<usize> {
    if provider_id.is_empty() || model_id.is_empty() {
        return None;
    }
    ranks.get(&(provider_id, model_id)).copied()
}

fn matches_query(model: &Entry, query: &str) -> bool {
    query.is_empty() || model.search_haystack.contains(query)
}

pub(super) struct PickerFilter<'a> {
    pub query: &'a str,
    pub favorites: &'a HashSet<(&'a str, &'a str)>,
    pub recents: &'a [(String, String)],
    pub filter_favorites: bool,
    pub current_pair: Option<(&'a str, &'a str)>,
}

fn push_provider_group<'a>(
    groups: &mut Vec<(&'a str, Vec<usize>)>,
    group_index: &mut HashMap<&'a str, usize>,
    heading: &'a str,
    idx: usize,
) {
    if let Some(&g_idx) = group_index.get(heading) {
        groups[g_idx].1.push(idx);
    } else {
        let g_idx = groups.len();
        groups.push((heading, vec![idx]));
        group_index.insert(heading, g_idx);
    }
}

fn model_groups<'a>(
    all: &'a [Entry],
    visible_indices: &[usize],
    filter: &PickerFilter<'_>,
) -> Vec<(&'a str, Vec<usize>)> {
    if filter.query.is_empty() && !filter.filter_favorites {
        let mut recent_ranks: HashMap<(&str, &str), usize> =
            HashMap::with_capacity(filter.recents.len());
        for (rank, (provider_id, model_id)) in filter.recents.iter().enumerate() {
            if !provider_id.is_empty() && !model_id.is_empty() {
                recent_ranks
                    .entry((provider_id.as_str(), model_id.as_str()))
                    .or_insert(rank);
            }
        }
        let mut favorite_items = Vec::new();
        let mut recent_items: Vec<(usize, usize)> = Vec::new();
        let mut provider_groups: Vec<(&'a str, Vec<usize>)> = Vec::new();
        let mut group_index: HashMap<&'a str, usize> = HashMap::new();
        for &idx in visible_indices {
            let m = &all[idx];
            if m.default {
                continue;
            }
            if !m.unavailable && is_favorite(filter.favorites, &m.provider_id, &m.model_id) {
                favorite_items.push(idx);
            } else if !m.unavailable
                && let Some(rank) = recent_rank(&recent_ranks, &m.provider_id, &m.model_id)
            {
                recent_items.push((rank, idx));
            } else {
                push_provider_group(
                    &mut provider_groups,
                    &mut group_index,
                    m.provider_heading.as_str(),
                    idx,
                );
            }
        }
        recent_items.sort_unstable_by_key(|&(rank, _)| rank);
        let mut groups = Vec::with_capacity(
            usize::from(!favorite_items.is_empty())
                + usize::from(!recent_items.is_empty())
                + provider_groups.len(),
        );
        if !favorite_items.is_empty() {
            groups.push((t("modelSelector.section.favorites"), favorite_items));
        }
        if !recent_items.is_empty() {
            groups.push((
                t("modelSelector.section.recent"),
                recent_items.into_iter().map(|(_, idx)| idx).collect(),
            ));
        }
        groups.extend(provider_groups);
        return groups;
    }

    let mut groups: Vec<(&'a str, Vec<usize>)> = Vec::new();
    let mut group_index: HashMap<&'a str, usize> = HashMap::new();
    for &idx in visible_indices {
        let m = &all[idx];
        let in_mode = !filter.filter_favorites
            || is_favorite(filter.favorites, &m.provider_id, &m.model_id)
            || filter.current_pair == Some((m.provider_id.as_str(), m.model_id.as_str()));
        if m.default || !in_mode || !matches_query(m, filter.query) {
            continue;
        }
        push_provider_group(
            &mut groups,
            &mut group_index,
            m.provider_heading.as_str(),
            idx,
        );
    }
    groups
}

/// Sections in display order. An empty heading holds the caller's "no model" row.
pub(super) fn visible_groups<'a>(
    all: &'a [Entry],
    visible_indices: &[usize],
    filter: &PickerFilter<'_>,
) -> Vec<(&'a str, Vec<usize>)> {
    let mut groups = model_groups(all, visible_indices, filter);
    if filter.query.is_empty() {
        let defaults: Vec<usize> = visible_indices
            .iter()
            .copied()
            .filter(|&idx| all[idx].default)
            .collect();
        if !defaults.is_empty() {
            groups.insert(0, ("", defaults));
        }
    }
    groups
}

/// Rows the keyboard can reach.
pub(super) fn flat_choices(all: &[Entry], groups: &[(&str, Vec<usize>)]) -> Vec<usize> {
    groups
        .iter()
        .flat_map(|(_, items)| items.iter().copied())
        .filter(|&idx| !all[idx].unavailable)
        .collect()
}
