use codenomad_client::missions::Summary;
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub(in crate::missions) struct VisibleMissionRow<'a> {
    pub summary: &'a Summary,
    pub depth: usize,
    pub has_children: bool,
    pub pos_in_set: usize,
    pub set_size: usize,
}

/// Projects filtered Mission rows into a deterministic, cycle-safe depth-first tree
/// ordered by `parent_id`. Roots (missing or absent parent) sit at depth 0; children
/// appear immediately below their parent when the parent is expanded or a filter is active.
pub(in crate::missions) fn project_mission_tree<'a>(
    rows: &[&'a Summary],
    expanded: &HashSet<String>,
    filter_active: bool,
) -> Vec<VisibleMissionRow<'a>> {
    let mut id_to_index: HashMap<&str, usize> = HashMap::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        id_to_index.entry(row.id.as_str()).or_insert(idx);
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    let mut natural_roots = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        let parent_idx = row
            .parent_id
            .as_deref()
            .filter(|&pid| pid != row.id)
            .and_then(|pid| id_to_index.get(pid).copied());
        match parent_idx {
            Some(parent) => children[parent].push(idx),
            None => natural_roots.push(idx),
        }
    }
    // Track nodes reachable from natural roots so collapsed subtrees are never emitted as cycles.
    let mut reachable = vec![false; rows.len()];
    let mut stack = natural_roots.clone();
    while let Some(idx) = stack.pop() {
        if reachable[idx] {
            continue;
        }
        reachable[idx] = true;
        stack.extend(children[idx].iter().copied());
    }
    let mut roots = natural_roots;
    for idx in 0..rows.len() {
        if !reachable[idx] {
            roots.push(idx);
            let mut cycle_stack = vec![idx];
            while let Some(cur) = cycle_stack.pop() {
                if reachable[cur] {
                    continue;
                }
                reachable[cur] = true;
                cycle_stack.extend(children[cur].iter().copied());
            }
        }
    }
    fn visit_siblings<'a>(
        siblings: &[usize],
        depth: usize,
        rows: &[&'a Summary],
        children: &[Vec<usize>],
        expanded: &HashSet<String>,
        filter_active: bool,
        visited: &mut [bool],
        out: &mut Vec<VisibleMissionRow<'a>>,
    ) {
        let active: Vec<usize> = siblings
            .iter()
            .copied()
            .filter(|&idx| !visited[idx])
            .collect();
        let set_size = active.len();
        for (pos, idx) in active.into_iter().enumerate() {
            if visited[idx] {
                continue;
            }
            visited[idx] = true;
            let has_children = children[idx].iter().any(|&child| !visited[child]);
            out.push(VisibleMissionRow {
                summary: rows[idx],
                depth,
                has_children,
                pos_in_set: pos + 1,
                set_size,
            });
            if has_children && (filter_active || expanded.contains(&rows[idx].id)) {
                visit_siblings(
                    &children[idx],
                    depth + 1,
                    rows,
                    children,
                    expanded,
                    filter_active,
                    visited,
                    out,
                );
            }
        }
    }
    let mut out = Vec::with_capacity(rows.len());
    let mut visited = vec![false; rows.len()];
    visit_siblings(
        &roots,
        0,
        rows,
        &children,
        expanded,
        filter_active,
        &mut visited,
        &mut out,
    );
    out
}
