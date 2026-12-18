use std::cmp::Reverse;

pub(super) struct TextItem {
    pub(super) tab: usize,
    pub(super) id: String,
    pub(super) priority: u8,
    pub(super) text_only_units: usize,
    pub(super) whole_units: usize,
    pub(super) has_text: bool,
    pub(super) has_attachment: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MixedAction {
    Keep,
    TextOnly,
    DropWhole,
}

pub(super) const MAX_DP_CELLS: usize = 2_000_000;

pub(super) fn select_mixed_tier(
    items: &[TextItem],
    eligible: &[usize],
    excess: usize,
    max_dp_cells: usize,
) -> Option<Vec<MixedAction>> {
    let sum_whole: usize = eligible.iter().map(|&idx| items[idx].whole_units).sum();
    if sum_whole < excess {
        return None;
    }
    let keep_budget = sum_whole - excess;
    let dp_stride = keep_budget + 1;
    if eligible.len().saturating_mul(dp_stride) <= max_dp_cells {
        // Pack (marker_score, text_score): 16 bits per tier for retained attachment markers,
        // and 18 bits per tier for retained text units (MAX_STRINGS < 2^17) to break ties by
        // priority rank when marker score and total retained weight are equal.
        let mut best: Vec<Option<(u128, u128)>> = vec![None; dp_stride];
        best[0] = Some((0, 0));
        let mut choices = vec![0u8; eligible.len() * dp_stride];
        for (row, &item_idx) in eligible.iter().enumerate() {
            let item = &items[item_idx];
            let mixed = item.has_text && item.has_attachment;
            let marker_cost = item.whole_units.saturating_sub(item.text_only_units);
            let full_cost = item.whole_units;
            let marker_bonus = if item.has_attachment {
                1u128 << (usize::from(item.priority.min(7)) * 16)
            } else {
                0u128
            };
            let text_bonus = if item.has_text {
                (u128::try_from(item.text_only_units)
                    .unwrap_or(0)
                    .min((1u128 << 18) - 1))
                    << (usize::from(item.priority.min(6)) * 18)
            } else {
                0u128
            };
            let row_offset = row * dp_stride;
            for w in (0..=keep_budget).rev() {
                let mut current = best[w];
                let mut chosen = 0u8;
                if mixed
                    && marker_cost > 0
                    && w >= marker_cost
                    && let Some((prev_m, prev_t)) = best[w - marker_cost]
                {
                    let candidate = (prev_m.saturating_add(marker_bonus), prev_t);
                    if current.is_none_or(|cur| candidate > cur) {
                        current = Some(candidate);
                        chosen = 1;
                    }
                }
                if full_cost > 0
                    && w >= full_cost
                    && let Some((prev_m, prev_t)) = best[w - full_cost]
                {
                    let candidate = (
                        prev_m.saturating_add(marker_bonus),
                        prev_t.saturating_add(text_bonus),
                    );
                    if current.is_none_or(|cur| candidate > cur) {
                        current = Some(candidate);
                        chosen = 2;
                    }
                }
                best[w] = current;
                choices[row_offset + w] = chosen;
            }
        }
        let mut w = (0..=keep_budget)
            .filter_map(|weight| {
                best[weight].map(|(markers, text_prio)| ((markers, weight, text_prio), weight))
            })
            .max()
            .map(|(_, weight)| weight)
            .unwrap_or(0);
        let mut actions = vec![MixedAction::DropWhole; eligible.len()];
        for (row, &item_idx) in eligible.iter().enumerate().rev() {
            let item = &items[item_idx];
            match choices[row * dp_stride + w] {
                2 => {
                    w -= item.whole_units;
                    actions[row] = MixedAction::Keep;
                }
                1 => {
                    w -= item.whole_units.saturating_sub(item.text_only_units);
                    actions[row] = MixedAction::TextOnly;
                }
                _ => {}
            }
        }
        return Some(actions);
    }

    // Beyond the DP cell limit, preserve the same objective in O(N log N):
    // Phase A maximizes retained attachment markers (mixed and attachment-only alike,
    // highest priority tier first, smallest marker cost first); Phase B restores as much
    // dropped text as fits in any leftover budget.
    let mut actions = vec![MixedAction::DropWhole; eligible.len()];
    let mut remaining = keep_budget;
    let mut marker_rows: Vec<(usize, usize)> = eligible
        .iter()
        .enumerate()
        .filter_map(|(row, &item_idx)| {
            let item = &items[item_idx];
            if !item.has_attachment {
                return None;
            }
            let cost = if item.has_text {
                item.whole_units.saturating_sub(item.text_only_units)
            } else {
                item.whole_units
            };
            Some((row, cost))
        })
        .collect();
    marker_rows.sort_by_key(|&(row, cost)| (Reverse(items[eligible[row]].priority), cost));
    for (row, cost) in marker_rows {
        if cost <= remaining {
            remaining -= cost;
            actions[row] = if items[eligible[row]].has_text {
                MixedAction::TextOnly
            } else {
                MixedAction::Keep
            };
        }
    }
    let mut text_rows: Vec<(u8, usize, usize)> = eligible
        .iter()
        .enumerate()
        .filter_map(|(row, &item_idx)| {
            let item = &items[item_idx];
            if !item.has_text || actions[row] == MixedAction::Keep {
                return None;
            }
            let extra_cost = if actions[row] == MixedAction::TextOnly {
                item.text_only_units
            } else {
                item.whole_units
            };
            (extra_cost > 0 && extra_cost <= remaining).then_some((item.priority, row, extra_cost))
        })
        .collect();
    if remaining > 0 && !text_rows.is_empty() {
        const MAX_LEFTOVER_DP_CELLS: usize = 262_144;
        let stride = remaining + 1;
        if text_rows.len().saturating_mul(stride) <= MAX_LEFTOVER_DP_CELLS {
            text_rows.sort_by_key(|&(prio, _, cost)| (Reverse(prio), Reverse(cost)));
            // Priority ranks are 0..=6 and MAX_STRINGS < 2^17, so 18 bits per tier pack exact
            // lexicographic retained text units per priority tier into one u128.
            let mut best: Vec<Option<u128>> = vec![None; stride];
            best[0] = Some(0);
            let mut take = vec![false; text_rows.len() * stride];
            for (idx, &(prio, _, cost)) in text_rows.iter().enumerate() {
                let tier_bonus = (u128::try_from(cost).unwrap_or(0).min((1u128 << 18) - 1))
                    << (usize::from(prio.min(6)) * 18);
                let row_offset = idx * stride;
                for w in (cost..=remaining).rev() {
                    if let Some(prev) = best[w - cost] {
                        let candidate = prev.saturating_add(tier_bonus);
                        if best[w].is_none_or(|cur| candidate > cur) {
                            best[w] = Some(candidate);
                            take[row_offset + w] = true;
                        }
                    }
                }
            }
            let mut w = (1..=remaining)
                .rev()
                .find(|&weight| best[weight].is_some())
                .unwrap_or(0);
            for (idx, &(_, row, cost)) in text_rows.iter().enumerate().rev() {
                if w >= cost && take[idx * stride + w] {
                    actions[row] = MixedAction::Keep;
                    w -= cost;
                }
            }
        } else {
            text_rows.sort_by_key(|&(prio, _, cost)| (Reverse(cost), Reverse(prio)));
            for (_, row, cost) in text_rows {
                if cost <= remaining {
                    remaining -= cost;
                    actions[row] = MixedAction::Keep;
                }
            }
        }
    }
    Some(actions)
}
