//! Pure deterministic hierarchical DAG layout used for both the top-level workflow graph and
//! parent-relative children inside expanded sub-Mission groups.
use rune_theme_codenomad::missions::workflow::WorkflowMetrics;
use std::collections::{HashSet, VecDeque};

pub(super) struct LayoutItem {
    pub dims: [f32; 2],
    /// Root nodes stay pinned on layer 0 even with no edges.
    pub root: bool,
}

/// Arranges `items` into centered topological layers wrapped at `max_per_row`.
/// Returns `(positions, content_extent)` with every position offset by `origin`.
pub(super) fn arrange_dag(
    items: &[LayoutItem],
    edges: &[(usize, usize)],
    metrics: &WorkflowMetrics,
    origin: [f32; 2],
    max_per_row: usize,
) -> (Vec<[f32; 2]>, [f32; 2]) {
    let count = items.len();
    if count == 0 {
        return (Vec::new(), [0.0, 0.0]);
    }
    let wrap = max_per_row.max(1);
    let mut before = vec![Vec::new(); count];
    let mut after = vec![Vec::new(); count];
    let mut seen_edges = HashSet::new();
    for &(from, to) in edges {
        if from >= count || to >= count || from == to || !seen_edges.insert((from, to)) {
            continue;
        }
        before[to].push(from);
        after[from].push(to);
    }

    let mut depth = vec![0usize; count];
    let mut waiting: Vec<usize> = before.iter().map(Vec::len).collect();
    let mut ready: VecDeque<usize> = (0..count).filter(|&i| waiting[i] == 0).collect();
    while let Some(from) = ready.pop_front() {
        for &to in &after[from] {
            depth[to] = depth[to].max(depth[from] + 1);
            waiting[to] -= 1;
            if waiting[to] == 0 {
                ready.push_back(to);
            }
        }
    }

    let has_root = items.iter().any(|item| item.root);
    let non_root_max = (0..count)
        .filter(|&i| !items[i].root)
        .map(|i| depth[i])
        .max();
    let has_linked =
        (0..count).any(|i| !items[i].root && (!before[i].is_empty() || !after[i].is_empty()));
    let unlinked_layer =
        non_root_max.map_or(
            usize::from(has_root),
            |d| {
                if has_linked { d + 1 } else { d }
            },
        );
    let layer_count = unlinked_layer + 1;
    let mut layers = vec![Vec::new(); layer_count];
    for i in 0..count {
        let target = if items[i].root {
            0
        } else if before[i].is_empty() && after[i].is_empty() && has_linked {
            unlinked_layer
        } else {
            depth[i].max(usize::from(has_root))
        };
        layers[target.min(unlinked_layer)].push(i);
    }

    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut center_x = vec![0.0_f32; count];
    let mut max_row_width = 0.0_f32;
    let mut row_widths: Vec<f32> = Vec::new();
    for mut layer in layers {
        if layer.is_empty() {
            continue;
        }
        layer.sort_by(|&a, &b| {
            let avg = |idx: usize| {
                if before[idx].is_empty() {
                    None
                } else {
                    let sum: f32 = before[idx].iter().map(|&p| center_x[p]).sum();
                    Some(sum / before[idx].len() as f32)
                }
            };
            match (avg(a), avg(b)) {
                (Some(ax), Some(bx)) => ax
                    .partial_cmp(&bx)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.cmp(&b)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.cmp(&b),
            }
        });
        for chunk in layer.chunks(wrap) {
            let width = row_width(chunk, items, metrics.column_gap);
            max_row_width = max_row_width.max(width);
            // Seed tentative center X so subsequent layers sort under their predecessors.
            let mut cursor = -width / 2.0;
            for &i in chunk {
                center_x[i] = cursor + items[i].dims[0] / 2.0;
                cursor += items[i].dims[0] + metrics.column_gap;
            }
            rows.push(chunk.to_vec());
            row_widths.push(width);
        }
    }

    let mut positions = vec![[0.0_f32; 2]; count];
    let mut y = origin[1];
    let mut max_bottom = origin[1];
    for (row_idx, chunk) in rows.iter().enumerate() {
        let width = row_widths[row_idx];
        let mut x = origin[0] + (max_row_width - width) / 2.0;
        let row_height = chunk
            .iter()
            .map(|&i| items[i].dims[1])
            .fold(0.0_f32, f32::max);
        for &i in chunk {
            let dy = (row_height - items[i].dims[1]) / 2.0;
            positions[i] = [x, y + dy];
            x += items[i].dims[0] + metrics.column_gap;
        }
        max_bottom = y + row_height;
        y += row_height + metrics.row_gap;
    }
    let total_height = (max_bottom - origin[1]).max(0.0);
    (positions, [max_row_width, total_height])
}

fn row_width(indices: &[usize], items: &[LayoutItem], gap: f32) -> f32 {
    let cards: f32 = indices.iter().map(|&i| items[i].dims[0]).sum();
    let gaps = indices.len().saturating_sub(1) as f32 * gap;
    cards + gaps
}
