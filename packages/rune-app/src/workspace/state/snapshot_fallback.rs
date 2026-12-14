use super::snapshot_packing::{
    BundleCost, Exact2dCtx, FallbackRank, TabContainers, apply_bundle, assign_slots_exact_surv,
    best_subset_1d, tab_has_room,
};
use super::{Entry, ProjectScope, Snapshot, Tab, Ui, drafts};

// Persist closed drafts whose deletion recovery was deferred (e.g. temporary CSPRNG
// outage) into available v1 snapshot slots (__no_session_draft__ and unoccupied sibling
// session_id slots) without mutating live state, changing v1 JSON, or exceeding any
// global v1 budget (so fallback projections never cause encode_for_save to evict an
// existing persistable draft).
// Limit: if CSPRNG fails and more closed drafts exist than available v1 slots or global
// v1 budget allows, extra copies cannot be stored without substituting weak UUIDs or
// changing the v1 schema.
pub(super) fn pack_deferred_closed_drafts(
    ui: &Ui,
    refs: &[&Entry],
    snap: &mut Snapshot,
    resynced_projected: &[(ProjectScope, String, usize)],
) {
    if ui.closed_pending_deleted.is_empty() {
        return;
    }
    if super::super::snapshot_string_units(snap).is_err() {
        // Plan against the same receipt and archive caps as saving. Keep the original
        // archives so encode_for_save can still report any dropped draft.
        let mut budget = snap.clone();
        super::super::save_snapshot::prepare_draft_budget(&mut budget);
        pack_within_budget(ui, refs, &mut budget, resynced_projected);
        for (tab, packed) in snap.tabs.iter_mut().take(refs.len()).zip(budget.tabs) {
            if let (Tab::Workspace(saved), Tab::Workspace(packed)) = (tab, packed) {
                saved.drafts = packed.drafts;
                saved.attachment_drafts = packed.attachment_drafts;
                saved.attachment_parts = packed.attachment_parts;
            }
        }
    } else {
        pack_within_budget(ui, refs, snap, resynced_projected);
    }
}

fn pack_within_budget(
    ui: &Ui,
    refs: &[&Entry],
    snap: &mut Snapshot,
    resynced_projected: &[(ProjectScope, String, usize)],
) {
    // Optional project names drop before drafts (matching save_snapshot.rs), so exclude
    // them while computing fallback draft budgets and restore as many as still fit in
    // reverse drop order (active tab first).
    let original_project_names: Vec<Option<String>> = snap
        .tabs
        .iter_mut()
        .map(|tab| match tab {
            Tab::Workspace(w) => w.project_name.take(),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    let mut any_fallback_added = false;
    if let Ok(mut used_units) = super::super::snapshot_string_units(snap)
        && used_units <= super::super::MAX_STRINGS
        && let Ok(encoded) = super::super::snapshot_bytes(snap)
        && encoded.len() <= super::super::MAX_BYTES
    {
        let mut used_bytes = encoded.len();
        let local_u16 = super::super::NO_SESSION_DRAFT_ID.encode_utf16().count();
        let local_json = serde_json::to_vec(super::super::NO_SESSION_DRAFT_ID)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        // The budget keeps the newest draft-bearing archives. Track their source
        // indices, since independent occurrences can have identical text.
        let kept = snap.tabs[refs.len()..]
            .iter()
            .filter(|tab| matches!(tab, Tab::Workspace(w) if w.has_saved_draft()))
            .count();
        let archived: std::collections::HashSet<_> = ui
            .closed
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, w)| w.persist_closed_drafts() && w.has_saved_draft())
            .take(kept)
            .map(|(index, _)| index)
            .collect();
        for (scope, id) in &ui.closed_pending_deleted {
            let clear_authorities =
                drafts::collect_open_clear_authorities_for(refs.iter().copied(), scope, id);
            let (closed_bundles, _) =
                drafts::collect_closed_bundles_for_recovery(ui, scope, id, &clear_authorities);
            if closed_bundles.is_empty() {
                continue;
            }
            let projected_count = resynced_projected
                .iter()
                .find_map(|(s, k, count)| (s.same_scope(scope) && k == id).then_some(*count))
                .unwrap_or_else(|| {
                    ui.entries
                        .iter()
                        .filter(|entry| {
                            entry.pending_drafts.contains(id)
                                && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w))
                        })
                        .count()
                });
            // Archives consume budget but only open and stashed tabs can host a draft.
            let hosts = &snap.tabs[..refs.len()];
            let no_session_free = !hosts.iter().any(|tab| {
                matches!(tab, Tab::Workspace(w) if scope.matches(w)
                    && (w.drafts.get(super::super::NO_SESSION_DRAFT_ID).is_some_and(|t| !t.is_empty())
                        || w.attachment_drafts.contains(super::super::NO_SESSION_DRAFT_ID)
                        || w.attachment_parts.contains_key(super::super::NO_SESSION_DRAFT_ID)))
            });
            let unprojected: Vec<_> = closed_bundles
                .into_iter()
                .enumerate()
                .filter_map(|(slot, bundle)| {
                    // The open projection is suppressed for archive owners, including
                    // those later evicted by the archive cap.
                    let saved = if ui.closed[bundle.closed_idx].persist_closed_drafts() {
                        archived.contains(&bundle.closed_idx)
                    } else {
                        slot < projected_count
                    };
                    (!saved).then_some(bundle)
                })
                .collect();
            if unprojected.is_empty() {
                continue;
            }
            let rem_units = super::super::MAX_STRINGS.saturating_sub(used_units);
            let rem_bytes = super::super::MAX_BYTES.saturating_sub(used_bytes);
            let ses_u16 = id.encode_utf16().count();
            let ses_valid = super::super::draft_id(id) && ses_u16 <= 256;
            let ses_json = serde_json::to_vec(id)
                .map(|v| v.len())
                .unwrap_or(usize::MAX);
            let costs: Vec<BundleCost> = unprojected.iter().map(BundleCost::from_bundle).collect();
            let local_units: Vec<Option<usize>> =
                costs.iter().map(|c| c.units(local_u16, true)).collect();
            let ses_units: Vec<Option<usize>> =
                costs.iter().map(|c| c.units(ses_u16, ses_valid)).collect();
            let tab_containers: Vec<Option<TabContainers>> = hosts
                .iter()
                .map(|tab| match tab {
                    Tab::Workspace(w) => Some(TabContainers {
                        drafts_empty: w.drafts.is_empty(),
                        att_empty: w.attachment_drafts.is_empty(),
                        parts_empty: w.attachment_parts.is_empty(),
                    }),
                    Tab::Blank | Tab::SideCar(_) => None,
                })
                .collect();
            let can_host_session = |i: usize, extra_local: bool| -> bool {
                matches!(
                    &hosts[i],
                    Tab::Workspace(w)
                        if scope.matches(w)
                            && !refs[i].cleared.contains(id)
                            && !w.drafts.contains_key(id)
                            && !w.attachment_drafts.contains(id)
                            && !w.attachment_parts.contains_key(id)
                            && if extra_local {
                                tab_has_room(w, &[super::super::NO_SESSION_DRAFT_ID, id.as_str()])
                            } else {
                                tab_has_room(w, &[id.as_str()])
                            }
                )
            };
            // Maximize genuinely encodable preserved drafts across all `(no_session_dest,
            // local_bundle_idx)` placements using exact precomputed UTF-16/byte costs, then
            // break ties by surviving tabs, priority of kept bundles, local recovery slot
            // usage, newest local bundle, and tab order; validate the winner once with full
            // v1 `encode`.
            let mut candidates: Vec<(Option<usize>, Option<usize>)> = vec![(None, None)];
            if no_session_free {
                for (i, tab) in hosts.iter().enumerate() {
                    if let Tab::Workspace(w) = tab
                        && scope.matches(w)
                        && !refs[i].cleared.contains(super::super::NO_SESSION_DRAFT_ID)
                        && tab_has_room(w, &[super::super::NO_SESSION_DRAFT_ID])
                    {
                        for bundle_idx in 0..unprojected.len() {
                            if local_units[bundle_idx].is_some() {
                                candidates.push((Some(i), Some(bundle_idx)));
                            }
                        }
                    }
                }
            }
            let mut best: Option<(
                FallbackRank,
                Option<(usize, usize)>,
                Vec<(usize, usize)>,
                usize,
            )> = None;
            for (no_session_dest, local_bundle_idx) in candidates {
                let (local_u, local_b) =
                    if let (Some(dest), Some(lb)) = (no_session_dest, local_bundle_idx) {
                        let Some(lu) = local_units[lb] else {
                            continue;
                        };
                        let Some(c) = tab_containers[dest] else {
                            continue;
                        };
                        let lb_bytes = costs[lb].bytes(local_json, c);
                        if lu > rem_units || lb_bytes > rem_bytes {
                            continue;
                        }
                        (lu, lb_bytes)
                    } else {
                        (0, 0)
                    };
                let rem_u = rem_units - local_u;
                let rem_b = rem_bytes - local_b;
                let mut slots: Vec<(usize, bool, TabContainers)> = Vec::new();
                let mut surviving_slots = 0usize;
                for prefer_surviving in [true, false] {
                    for i in 0..hosts.len() {
                        if refs[i].closing_deferred == prefer_surviving {
                            continue;
                        }
                        let is_local_dest = no_session_dest == Some(i);
                        if !can_host_session(i, is_local_dest) {
                            continue;
                        }
                        let Some(mut c) = tab_containers[i] else {
                            continue;
                        };
                        if is_local_dest && let Some(lb) = local_bundle_idx {
                            c = costs[lb].apply_containers(c);
                        }
                        slots.push((i, !prefer_surviving, c));
                        if prefer_surviving {
                            surviving_slots += 1;
                        }
                    }
                }
                let pool: Vec<usize> = (0..unprojected.len())
                    .filter(|&b| local_bundle_idx != Some(b))
                    .filter(|&b| {
                        ses_units[b].is_some_and(|u| u <= rem_u)
                            && slots
                                .iter()
                                .any(|&(_, _, c)| costs[b].bytes(ses_json, c) <= rem_b)
                    })
                    .collect();
                let pool_u: Vec<(usize, usize)> = pool
                    .iter()
                    .filter_map(|&b| Some((b, ses_units[b]?)))
                    .collect();
                let (chosen_ses, ses_assigns, ses_u, ses_surviving) = {
                    let cand_u = best_subset_1d(&pool_u, slots.len(), rem_u);
                    let cand_max_surv = cand_u.len().min(surviving_slots);
                    if let Some((assigns, total_b)) =
                        assign_slots_exact_surv(&cand_u, &slots, &costs, ses_json, cand_max_surv)
                        && total_b <= rem_b
                    {
                        let u_sum: usize = cand_u
                            .iter()
                            .filter_map(|&b| ses_units[b])
                            .fold(0usize, usize::saturating_add);
                        (cand_u, assigns, u_sum, cand_max_surv)
                    } else if pool.is_empty() || slots.is_empty() {
                        (Vec::new(), Vec::new(), 0, 0)
                    } else {
                        let b_lb: Vec<usize> = pool
                            .iter()
                            .map(|&b| {
                                slots
                                    .iter()
                                    .map(|&(_, _, c)| costs[b].bytes(ses_json, c))
                                    .min()
                                    .unwrap_or(usize::MAX)
                            })
                            .collect();
                        let mut sorted_b = b_lb.clone();
                        sorted_b.sort_unstable();
                        let mut k_b_max = 0usize;
                        let mut b_sum = 0usize;
                        for w in sorted_b.into_iter().take(slots.len()) {
                            if b_sum.saturating_add(w) <= rem_b {
                                b_sum += w;
                                k_b_max += 1;
                            } else {
                                break;
                            }
                        }
                        let k_upper = cand_u.len().min(k_b_max);
                        let n = pool.len();
                        let mut min_u = vec![vec![usize::MAX; k_upper + 1]; n + 1];
                        let mut min_b = vec![vec![usize::MAX; k_upper + 1]; n + 1];
                        for pos in 0..=n {
                            min_u[pos][0] = 0;
                            min_b[pos][0] = 0;
                            let mut su: Vec<usize> =
                                pool[pos..].iter().filter_map(|&b| ses_units[b]).collect();
                            su.sort_unstable();
                            let mut sb: Vec<usize> = b_lb[pos..].to_vec();
                            sb.sort_unstable();
                            let mut acc_u = 0usize;
                            let mut acc_b = 0usize;
                            for need in 1..=k_upper.min(n - pos) {
                                acc_u = acc_u.saturating_add(su[need - 1]);
                                acc_b = acc_b.saturating_add(sb[need - 1]);
                                min_u[pos][need] = acc_u;
                                min_b[pos][need] = acc_b;
                            }
                        }
                        let def_slots = slots.len() - surviving_slots;
                        let mut found_exact = None;
                        for target_k in (1..=k_upper).rev() {
                            let max_surv = target_k.min(surviving_slots);
                            let min_surv = target_k.saturating_sub(def_slots);
                            for target_surv in (min_surv..=max_surv).rev() {
                                let mut ctx = Exact2dCtx {
                                    pool: &pool,
                                    ses_units: &ses_units,
                                    costs: &costs,
                                    b_lb: &b_lb,
                                    slots: &slots,
                                    ses_json,
                                    rem_u,
                                    rem_b,
                                    target_surv,
                                    min_u: &min_u,
                                    min_b: &min_b,
                                    lb_failed: vec![vec![Vec::new(); target_k + 1]; n + 1],
                                };
                                let mut chosen = Vec::with_capacity(target_k);
                                let mut banned = Vec::new();
                                if let (Some(res), _) =
                                    ctx.dfs(0, target_k, 0, 0, &mut chosen, &mut banned)
                                {
                                    found_exact = Some(res);
                                    break;
                                }
                            }
                            if found_exact.is_some() {
                                break;
                            }
                        }
                        found_exact.unwrap_or_else(|| (Vec::new(), Vec::new(), 0, 0))
                    }
                };
                let kept = usize::from(local_bundle_idx.is_some()) + chosen_ses.len();
                if kept == 0 {
                    continue;
                }
                let mut kept_indices = chosen_ses;
                if let Some(lb) = local_bundle_idx {
                    kept_indices.push(lb);
                    kept_indices.sort_unstable();
                }
                let surviving = ses_surviving
                    + usize::from(no_session_dest.is_some_and(|i| !refs[i].closing_deferred));
                let rank = FallbackRank {
                    kept,
                    surviving,
                    kept_priority: std::cmp::Reverse(kept_indices),
                    used_no_session: local_bundle_idx.is_some(),
                    newest_local: std::cmp::Reverse(local_bundle_idx.unwrap_or(usize::MAX)),
                    dest_surviving: no_session_dest.is_some_and(|i| !refs[i].closing_deferred),
                    dest_order: std::cmp::Reverse(no_session_dest.unwrap_or(usize::MAX)),
                };
                if best
                    .as_ref()
                    .is_none_or(|(best_rank, ..)| rank > *best_rank)
                {
                    best = Some((
                        rank,
                        no_session_dest.zip(local_bundle_idx),
                        ses_assigns,
                        local_u + ses_u,
                    ));
                }
            }
            if let Some((_, local_assign, ses_assigns, delta_u)) = best {
                let added = local_assign.is_some() || !ses_assigns.is_empty();
                let mut cand = snap.clone();
                if let Some((dest, lb)) = local_assign {
                    apply_bundle(
                        &mut cand,
                        dest,
                        super::super::NO_SESSION_DRAFT_ID,
                        &unprojected[lb],
                    );
                }
                for (dest, b) in ses_assigns {
                    apply_bundle(&mut cand, dest, id, &unprojected[b]);
                }
                if let Ok(encoded) = super::super::encode(&cand) {
                    *snap = cand;
                    used_units += delta_u;
                    used_bytes = encoded.len();
                    any_fallback_added |= added;
                }
            }
        }
    }
    if !any_fallback_added {
        for (tab, name) in snap.tabs.iter_mut().zip(original_project_names) {
            if let Tab::Workspace(w) = tab {
                w.project_name = name;
            }
        }
    } else {
        for index in super::super::project_name_drop_order(snap)
            .into_iter()
            .rev()
        {
            let Some(name) = original_project_names[index].as_ref() else {
                continue;
            };
            if let Tab::Workspace(w) = &mut snap.tabs[index] {
                w.project_name = Some(name.clone());
            } else {
                continue;
            }
            let fits = super::super::snapshot_string_units(snap)
                .is_ok_and(|u| u <= super::super::MAX_STRINGS)
                && super::super::snapshot_bytes(snap)
                    .is_ok_and(|b| b.len() <= super::super::MAX_BYTES);
            if !fits && let Tab::Workspace(w) = &mut snap.tabs[index] {
                w.project_name = None;
            }
        }
    }
}
