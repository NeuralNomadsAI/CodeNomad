use super::{Snapshot, Tab, Workspace, drafts};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct TabContainers {
    pub(super) drafts_empty: bool,
    pub(super) att_empty: bool,
    pub(super) parts_empty: bool,
}

pub(super) struct BundleCost {
    pub(super) has_text: bool,
    pub(super) has_att: bool,
    pub(super) has_parts: bool,
    pub(super) valid: bool,
    pub(super) text_u16: usize,
    pub(super) text_json: usize,
    pub(super) parts_json: usize,
}

impl BundleCost {
    pub(super) fn from_bundle(b: &drafts::ClosedBundle) -> Self {
        let text = b.text.as_deref().filter(|t| !t.is_empty());
        let has_text = text.is_some();
        let has_att = b.attachment_draft || b.attachment_parts.is_some();
        let has_parts = b.attachment_parts.is_some();
        let text_u16 = text.map_or(0, |t| t.encode_utf16().count());
        let parts_valid = b.attachment_parts.as_ref().is_none_or(|p| p.valid());
        let valid = (has_text || has_att) && text_u16 <= super::super::MAX_DRAFT && parts_valid;
        let text_json = text
            .and_then(|t| serde_json::to_vec(t).ok().map(|v| v.len()))
            .unwrap_or(0);
        let parts_json = b
            .attachment_parts
            .as_ref()
            .and_then(|p| serde_json::to_vec(&p.encode()).ok().map(|v| v.len()))
            .unwrap_or(0);
        Self {
            has_text,
            has_att,
            has_parts,
            valid,
            text_u16,
            text_json,
            parts_json,
        }
    }

    pub(super) fn units(&self, key_u16: usize, key_valid: bool) -> Option<usize> {
        if !self.valid || !key_valid {
            return None;
        }
        let mut u = 0usize;
        if self.has_text {
            u = u.saturating_add(key_u16).saturating_add(self.text_u16);
        }
        if self.has_att {
            u = u.saturating_add(key_u16);
        }
        Some(u)
    }

    pub(super) fn bytes(&self, key_json: usize, c: TabContainers) -> usize {
        let mut n = 0usize;
        if self.has_text {
            n = n
                .saturating_add(key_json)
                .saturating_add(1)
                .saturating_add(self.text_json)
                .saturating_add(usize::from(!c.drafts_empty));
        }
        if self.has_att {
            n = n.saturating_add(key_json).saturating_add(if c.att_empty {
                ",\"attachmentDrafts\":[]".len()
            } else {
                1
            });
        }
        if self.has_parts {
            n = n
                .saturating_add(key_json)
                .saturating_add(1)
                .saturating_add(self.parts_json)
                .saturating_add(if c.parts_empty {
                    ",\"attachmentParts\":{}".len()
                } else {
                    1
                });
        }
        n
    }

    pub(super) fn apply_containers(&self, c: TabContainers) -> TabContainers {
        TabContainers {
            drafts_empty: c.drafts_empty && !self.has_text,
            att_empty: c.att_empty && !self.has_att,
            parts_empty: c.parts_empty && !self.has_parts,
        }
    }
}

pub(super) fn tab_has_room(w: &Workspace, extra: &[&str]) -> bool {
    let mut keys: HashSet<&str> = w
        .drafts
        .keys()
        .chain(w.attachment_drafts.iter())
        .chain(w.attachment_parts.keys())
        .map(String::as_str)
        .collect();
    for key in extra {
        keys.insert(*key);
    }
    keys.len() <= super::super::MAX_DRAFTS
}

// Exact maximum-cardinality, lexicographically smallest (newest-first) subset under a
// single additive budget, given `(bundle_idx, weight)` sorted by ascending `bundle_idx`.
pub(super) fn best_subset_1d(pool: &[(usize, usize)], cap: usize, budget: usize) -> Vec<usize> {
    if cap == 0 || pool.is_empty() {
        return Vec::new();
    }
    let mut weights: Vec<usize> = pool.iter().map(|&(_, w)| w).collect();
    weights.sort_unstable();
    let mut k_max = 0usize;
    let mut sum = 0usize;
    for w in weights.into_iter().take(cap) {
        if sum.saturating_add(w) <= budget {
            sum += w;
            k_max += 1;
        } else {
            break;
        }
    }
    if k_max == 0 {
        return Vec::new();
    }
    let mut chosen = Vec::with_capacity(k_max);
    let mut rem = budget;
    let mut need = k_max;
    for (pos, &(idx, w)) in pool.iter().enumerate() {
        if need == 0 {
            break;
        }
        if w > rem {
            continue;
        }
        let after_need = need - 1;
        let suffix = &pool[pos + 1..];
        if suffix.len() < after_need {
            continue;
        }
        if after_need == 0 {
            chosen.push(idx);
            break;
        }
        let mut tail: Vec<usize> = suffix.iter().map(|&(_, sw)| sw).collect();
        tail.select_nth_unstable(after_need - 1);
        let min_tail: usize = tail[..after_need]
            .iter()
            .copied()
            .fold(0usize, usize::saturating_add);
        if min_tail <= rem - w {
            chosen.push(idx);
            rem -= w;
            need -= 1;
        }
    }
    chosen
}

// Exact min-cost bipartite slot assignment with an exact surviving-tab quota
// (Hungarian algorithm on an m x m matrix, m <= MAX_TABS = 32):
// places `chosen` into `target_surv` surviving slots and `k - target_surv` deferred
// slots while minimizing (exact JSON bytes, slot index).
pub(super) fn assign_slots_exact_surv(
    chosen: &[usize],
    slots: &[(usize, bool, TabContainers)],
    costs: &[BundleCost],
    ses_json: usize,
    target_surv: usize,
) -> Option<(Vec<(usize, usize)>, usize)> {
    let k = chosen.len();
    let m = slots.len();
    let surv_slots = slots.iter().filter(|s| !s.1).count();
    let def_slots = m - surv_slots;
    let target_def = k.checked_sub(target_surv)?;
    if target_surv > surv_slots || target_def > def_slots {
        return None;
    }
    if k == 0 {
        return Some((Vec::new(), 0));
    }
    let extra_surv = surv_slots - target_surv;
    const FORBIDDEN: i64 = 1i64 << 42;
    let mut u = vec![0i64; m + 1];
    let mut v = vec![0i64; m + 1];
    let mut p = vec![0usize; m + 1];
    let mut way = vec![0usize; m + 1];
    for i in 1..=m {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![i64::MAX; m + 1];
        let mut used = vec![false; m + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = i64::MAX;
            let mut j1 = 0usize;
            for j in 1..=m {
                if !used[j] {
                    let (_, is_def, c) = slots[j - 1];
                    let w = if i0 <= k {
                        let b_cost = costs[chosen[i0 - 1]].bytes(ses_json, c) as i64;
                        b_cost * 64 + (j - 1) as i64
                    } else if i0 <= k + extra_surv {
                        if is_def { FORBIDDEN } else { 0 }
                    } else if is_def {
                        0
                    } else {
                        FORBIDDEN
                    };
                    let cur = w - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=m {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }
    let mut assigns = Vec::with_capacity(k);
    let mut total_bytes = 0usize;
    for j in 1..=m {
        if p[j] != 0 && p[j] <= k {
            let bundle_idx = chosen[p[j] - 1];
            let (tab_idx, _, c) = slots[j - 1];
            total_bytes = total_bytes.saturating_add(costs[bundle_idx].bytes(ses_json, c));
            assigns.push((tab_idx, bundle_idx));
        }
    }
    Some((assigns, total_bytes))
}

pub(super) type BundleSig = (usize, bool, bool, bool, usize, usize);

pub(super) struct Exact2dCtx<'a> {
    pub(super) pool: &'a [usize],
    pub(super) ses_units: &'a [Option<usize>],
    pub(super) costs: &'a [BundleCost],
    pub(super) b_lb: &'a [usize],
    pub(super) slots: &'a [(usize, bool, TabContainers)],
    pub(super) ses_json: usize,
    pub(super) rem_u: usize,
    pub(super) rem_b: usize,
    pub(super) target_surv: usize,
    pub(super) min_u: &'a [Vec<usize>],
    pub(super) min_b: &'a [Vec<usize>],
    pub(super) lb_failed: Vec<Vec<Vec<(usize, usize)>>>,
}

impl Exact2dCtx<'_> {
    pub(super) fn dfs(
        &mut self,
        pos: usize,
        need: usize,
        cur_u: usize,
        cur_b_lb: usize,
        chosen: &mut Vec<usize>,
        banned: &mut Vec<BundleSig>,
    ) -> (
        Option<(Vec<usize>, Vec<(usize, usize)>, usize, usize)>,
        bool,
    ) {
        if need == 0 {
            if let Some((assigns, total_b)) = assign_slots_exact_surv(
                chosen,
                self.slots,
                self.costs,
                self.ses_json,
                self.target_surv,
            ) && total_b <= self.rem_b
            {
                return (
                    Some((chosen.clone(), assigns, cur_u, self.target_surv)),
                    true,
                );
            }
            return (None, true);
        }
        let n = self.pool.len();
        if n - pos < need
            || cur_u.saturating_add(self.min_u[pos][need]) > self.rem_u
            || cur_b_lb.saturating_add(self.min_b[pos][need]) > self.rem_b
        {
            return (None, false);
        }
        if banned.is_empty()
            && self.lb_failed[pos][need]
                .iter()
                .any(|&(fu, fb)| fu <= cur_u && fb <= cur_b_lb)
        {
            return (None, false);
        }
        let b_idx = self.pool[pos];
        let u_cost = self.ses_units[b_idx].unwrap_or(usize::MAX);
        let bc = &self.costs[b_idx];
        let sig: BundleSig = (
            u_cost,
            bc.has_text,
            bc.has_att,
            bc.has_parts,
            bc.text_json,
            bc.parts_json,
        );
        let mut any_leaf = false;
        let mut added_ban = false;
        if !banned.contains(&sig) {
            let nu = cur_u.saturating_add(u_cost);
            let nb = cur_b_lb.saturating_add(self.b_lb[pos]);
            if nu <= self.rem_u && nb <= self.rem_b {
                chosen.push(b_idx);
                let (found, leaf) = self.dfs(pos + 1, need - 1, nu, nb, chosen, banned);
                if found.is_some() {
                    return (found, true);
                }
                chosen.pop();
                any_leaf |= leaf;
            }
            banned.push(sig);
            added_ban = true;
        }
        let (found, leaf) = self.dfs(pos + 1, need, cur_u, cur_b_lb, chosen, banned);
        if added_ban {
            banned.pop();
        }
        if found.is_some() {
            return (found, true);
        }
        any_leaf |= leaf;
        if !any_leaf && banned.is_empty() {
            let list = &mut self.lb_failed[pos][need];
            list.retain(|&(eu, eb)| !(eu >= cur_u && eb >= cur_b_lb));
            list.push((cur_u, cur_b_lb));
        }
        (None, any_leaf)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FallbackRank {
    pub(super) kept: usize,
    pub(super) surviving: usize,
    pub(super) kept_priority: std::cmp::Reverse<Vec<usize>>,
    pub(super) used_no_session: bool,
    pub(super) newest_local: std::cmp::Reverse<usize>,
    pub(super) dest_surviving: bool,
    pub(super) dest_order: std::cmp::Reverse<usize>,
}

pub(super) fn apply_bundle(
    snap: &mut Snapshot,
    dest: usize,
    key: &str,
    bundle: &drafts::ClosedBundle,
) {
    let Tab::Workspace(w) = &mut snap.tabs[dest] else {
        return;
    };
    if let Some(text) = &bundle.text
        && !text.is_empty()
    {
        w.drafts.insert(key.into(), text.clone());
    }
    if bundle.attachment_draft || bundle.attachment_parts.is_some() {
        w.attachment_drafts.insert(key.into());
    }
    if let Some(parts) = &bundle.attachment_parts {
        w.attachment_parts.insert(key.into(), parts.clone());
    }
}
