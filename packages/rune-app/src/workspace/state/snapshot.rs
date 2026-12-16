use super::snapshot_fallback::pack_deferred_closed_drafts;
use super::{Entry, ProjectScope, Snapshot, StashedTemporary, Tab, Ui, drafts, same_project};
use std::collections::{BTreeMap, BTreeSet, HashSet};

struct SnapshotProvenance {
    restored_drafts: BTreeMap<String, drafts::DraftCopy>,
    derived_from: BTreeMap<String, drafts::DraftCopy>,
    superseded_on_delete: HashSet<String>,
    cleared: HashSet<String>,
    clear_authority: BTreeMap<String, drafts::ClearAuthority>,
}

impl Ui {
    pub(crate) fn snapshot_with_stashed(&self, stashed: Option<&StashedTemporary>) -> Snapshot {
        let mut refs: Vec<&Entry> = self.entries.iter().collect();
        let mut active = self.active;
        let mut stashed_idx: Option<usize> = None;
        if let Some(stashed) = stashed {
            if let Some(blank_key) = &stashed.created_blank_key
                && let Some(pos) = refs
                    .iter()
                    .position(|e| e.key == *blank_key && matches!(e.saved, Tab::Blank))
            {
                refs.remove(pos);
                if active > pos {
                    active -= 1;
                }
            }
            let insert_at = stashed.original_index.min(refs.len());
            refs.insert(insert_at, &stashed.entry);
            stashed_idx = Some(insert_at);
            if stashed.was_active {
                active = insert_at;
            } else if insert_at <= active {
                active += 1;
            }
        }
        let active = if refs.is_empty() {
            None
        } else {
            Some(active.min(refs.len() - 1))
        };
        // A saved server's SideCar is not restored: its tab saves as a blank tab.
        let mut tabs: Vec<Tab> = refs
            .iter()
            .map(|e| {
                if e.remote_sidecar.is_some() {
                    Tab::Blank
                } else {
                    e.saved.clone()
                }
            })
            .collect();
        // Resync pending closed-draft projections across all matching tabs (open + stashed,
        // in refs order) for any session projected on the stashed temporary tab, updating both
        // snapshot drafts and snapshot-local provenance 1-to-1 so stale projections are dropped,
        // distinct sibling archives are never duplicated or lost, and derived/clear filtering uses
        // each redistributed bundle's true provenance.
        let mut provenance_overrides: Vec<Option<SnapshotProvenance>> =
            (0..refs.len()).map(|_| None).collect();
        let mut resynced_projected: Vec<(ProjectScope, String, usize)> = Vec::new();
        if let Some(si) = stashed_idx
            && let Tab::Workspace(stashed_w) = &refs[si].saved
            && !refs[si].pending_drafts.is_empty()
        {
            let scope = ProjectScope::from_workspace(stashed_w);
            for id in &refs[si].pending_drafts {
                let pending_tabs: Vec<usize> = refs
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, entry)| {
                        (entry.pending_drafts.contains(id)
                            && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
                        .then_some(idx)
                    })
                    .collect();
                for &idx in &pending_tabs {
                    if let Tab::Workspace(snap_w) = &mut tabs[idx] {
                        snap_w.drafts.remove(id);
                        snap_w.attachment_drafts.remove(id);
                        snap_w.attachment_parts.remove(id);
                    }
                    let prov =
                        provenance_overrides[idx].get_or_insert_with(|| SnapshotProvenance {
                            restored_drafts: refs[idx].restored_drafts.clone(),
                            derived_from: refs[idx].derived_from.clone(),
                            superseded_on_delete: refs[idx].superseded_on_delete.clone(),
                            cleared: refs[idx].cleared.clone(),
                            clear_authority: refs[idx].clear_authority.clone(),
                        });
                    prov.cleared.remove(id);
                    prov.clear_authority.remove(id);
                    prov.restored_drafts.remove(id);
                    prov.derived_from.remove(id);
                    prov.superseded_on_delete.remove(id);
                }
                let clear_authorities = drafts::collect_open_clear_authorities_for(
                    refs.iter()
                        .enumerate()
                        .filter(|(idx, _)| !pending_tabs.contains(idx))
                        .map(|(_, entry)| *entry),
                    &scope,
                    id,
                );
                let (bundles, explicitly_cleared) = drafts::collect_closed_bundles_for_recovery(
                    self,
                    &scope,
                    id,
                    &clear_authorities,
                );
                // Archived bundles also consume a slot in the projection order.
                resynced_projected.push((scope.clone(), id.clone(), pending_tabs.len()));
                if bundles.is_empty() {
                    if explicitly_cleared {
                        for &idx in &pending_tabs {
                            if let Some(prov) = provenance_overrides[idx].as_mut() {
                                prov.cleared.insert(id.clone());
                                prov.clear_authority
                                    .insert(id.clone(), drafts::ClearAuthority::Persisted);
                            }
                        }
                    }
                } else {
                    for (idx, bundle) in pending_tabs.into_iter().zip(bundles) {
                        if self.closed[bundle.closed_idx].persist_closed_drafts() {
                            continue;
                        }
                        let Tab::Workspace(snap_w) = &mut tabs[idx] else {
                            continue;
                        };
                        if let Some(text) = bundle.text.as_ref()
                            && !text.is_empty()
                        {
                            snap_w.drafts.insert(id.clone(), text.clone());
                        }
                        if bundle.attachment_draft || bundle.attachment_parts.is_some() {
                            snap_w.attachment_drafts.insert(id.clone());
                        }
                        if let Some(parts) = bundle.attachment_parts.as_ref() {
                            snap_w.attachment_parts.insert(id.clone(), parts.clone());
                        }
                        if let Some(prov) = provenance_overrides[idx].as_mut() {
                            if let Some(origin) = bundle.derived_from.as_ref() {
                                prov.derived_from.insert(id.clone(), origin.clone());
                            }
                            if bundle.from_restored
                                && let Some(copy) = drafts::DraftCopy::from_workspace(snap_w, id)
                            {
                                prov.restored_drafts.insert(id.clone(), copy.clone());
                                prov.derived_from.entry(id.clone()).or_insert(copy);
                            }
                        }
                    }
                }
            }
        }
        // The live projection is useful before binding, but the archive already
        // carries the draft and receipt on disk. Save only that owning copy.
        let archived_projection_keys: BTreeSet<_> = self
            .closed
            .iter()
            .filter(|archive| archive.persist_closed_drafts())
            .flat_map(|archive| {
                archive
                    .drafts
                    .keys()
                    .chain(archive.attachment_drafts.iter())
                    .chain(archive.attachment_parts.keys())
            })
            .collect();
        for id in archived_projection_keys {
            for (index, entry) in refs.iter().enumerate() {
                let Tab::Workspace(w) = &entry.saved else {
                    continue;
                };
                if !entry.pending_drafts.contains(id) {
                    continue;
                }
                let scope = ProjectScope::from_workspace(w);
                if resynced_projected
                    .iter()
                    .any(|(s, key, _)| scope.same_scope(s) && key == id)
                {
                    continue;
                }
                // This mirrors the live projection's source selection by slot, not by text.
                let slot = refs[..index]
                    .iter()
                    .filter(|entry| {
                        entry.pending_drafts.contains(id)
                            && matches!(&entry.saved, Tab::Workspace(saved) if scope.matches(saved))
                    })
                    .count();
                let authorities = drafts::collect_open_clear_authorities(self, &scope, id);
                let (bundles, _) =
                    drafts::collect_closed_bundles_for_recovery(self, &scope, id, &authorities);
                if let Some(bundle) = bundles.get(slot)
                    && self.closed[bundle.closed_idx].persist_closed_drafts()
                    && let Tab::Workspace(saved) = &mut tabs[index]
                {
                    saved.drafts.remove(id);
                    saved.attachment_drafts.remove(id);
                    saved.attachment_parts.remove(id);
                }
            }
        }
        let restored_of = |idx: usize| -> &BTreeMap<String, drafts::DraftCopy> {
            provenance_overrides[idx]
                .as_ref()
                .map_or(&refs[idx].restored_drafts, |p| &p.restored_drafts)
        };
        let derived_of = |idx: usize| -> &BTreeMap<String, drafts::DraftCopy> {
            provenance_overrides[idx]
                .as_ref()
                .map_or(&refs[idx].derived_from, |p| &p.derived_from)
        };
        let superseded_of = |idx: usize| -> &HashSet<String> {
            provenance_overrides[idx]
                .as_ref()
                .map_or(&refs[idx].superseded_on_delete, |p| &p.superseded_on_delete)
        };
        let cleared_of = |idx: usize| -> &HashSet<String> {
            provenance_overrides[idx]
                .as_ref()
                .map_or(&refs[idx].cleared, |p| &p.cleared)
        };
        let clear_authority_of = |idx: usize| -> &BTreeMap<String, drafts::ClearAuthority> {
            provenance_overrides[idx]
                .as_ref()
                .map_or(&refs[idx].clear_authority, |p| &p.clear_authority)
        };
        // Exclude restored copies already superseded by a closed sibling's clear authority
        // without changing the v1 snapshot schema.
        for (idx, tab) in tabs.iter_mut().enumerate().take(refs.len()) {
            if let Tab::Workspace(snap_w) = tab {
                let restored = restored_of(idx);
                for id in superseded_of(idx) {
                    if restored.contains_key(id) {
                        snap_w.drafts.remove(id);
                        snap_w.attachment_drafts.remove(id);
                        snap_w.attachment_parts.remove(id);
                    }
                }
            }
        }
        // Exclude untouched restored sibling copies already superseded by a derived non-restored
        // draft (edited or projected from an edit) in the same project without changing v1 JSON.
        for idx in 0..refs.len() {
            let Tab::Workspace(w) = &refs[idx].saved else {
                continue;
            };
            let restored = restored_of(idx);
            for (id, origin) in derived_of(idx) {
                if restored.contains_key(id) {
                    continue;
                }
                let has_saved_content = matches!(
                    &tabs[idx],
                    Tab::Workspace(cur)
                        if cur.drafts.get(id).is_some_and(|text| !text.is_empty())
                            || cur.attachment_drafts.contains(id)
                            || cur.attachment_parts.contains_key(id)
                );
                if !has_saved_content {
                    continue;
                }
                for (other_idx, other_tab) in tabs.iter_mut().enumerate().take(refs.len()) {
                    if other_idx == idx {
                        continue;
                    }
                    let Tab::Workspace(stale) = other_tab else {
                        continue;
                    };
                    if !same_project(w, stale) {
                        continue;
                    }
                    if restored_of(other_idx).get(id) == Some(origin) {
                        stale.drafts.remove(id);
                        stale.attachment_drafts.remove(id);
                        stale.attachment_parts.remove(id);
                    }
                }
            }
        }
        let mut emitted_tombstones: Vec<(usize, String, Vec<usize>)> = Vec::new();
        for idx in 0..refs.len() {
            let Tab::Workspace(w) = &refs[idx].saved else {
                continue;
            };
            let cleared = cleared_of(idx);
            for (id, auth) in clear_authority_of(idx) {
                let has_saved_content = matches!(
                    &tabs[idx],
                    Tab::Workspace(cur)
                        if cur.drafts.get(id).is_some_and(|text| !text.is_empty())
                            || cur.attachment_drafts.contains(id)
                            || cur.attachment_parts.contains_key(id)
                );
                if !cleared.contains(id) || has_saved_content {
                    continue;
                }
                let mut targeted = Vec::new();
                let mut has_independent = false;
                for (other_idx, other_tab) in tabs.iter_mut().enumerate().take(refs.len()) {
                    if other_idx == idx {
                        continue;
                    }
                    let Tab::Workspace(old) = other_tab else {
                        continue;
                    };
                    if !same_project(w, old) {
                        continue;
                    }
                    let other_has_content = old.drafts.get(id).is_some_and(|text| !text.is_empty())
                        || old.attachment_drafts.contains(id)
                        || old.attachment_parts.contains_key(id);
                    if !other_has_content {
                        continue;
                    }
                    if auth.matches_restored(restored_of(other_idx).get(id)) {
                        targeted.push(other_idx);
                    } else {
                        has_independent = true;
                    }
                }
                if targeted.is_empty() {
                    continue;
                }
                let current_full = matches!(
                    &tabs[idx],
                    Tab::Workspace(current)
                        if !current.drafts.contains_key(id)
                            && current.drafts.len() >= super::super::MAX_DRAFTS
                );
                if has_independent || current_full {
                    // Prune only the superseded restored copies so neither an independent sibling
                    // edit nor per-tab MAX_DRAFTS shedding can defeat clear authority on restart.
                    for target_idx in targeted {
                        if let Tab::Workspace(stale) = &mut tabs[target_idx] {
                            stale.drafts.remove(id);
                            stale.attachment_drafts.remove(id);
                            stale.attachment_parts.remove(id);
                        }
                    }
                } else if let Tab::Workspace(current) = &mut tabs[idx] {
                    current.drafts.insert(id.clone(), String::new());
                    emitted_tombstones.push((idx, id.clone(), targeted));
                }
            }
        }
        let mut snap = Snapshot {
            revision: self.revision,
            saved_at: self.saved_at,
            panel_widths: self.panel_widths,
            file_wrap: self.file_wrap,
            tabs,
            active,
        };
        // Budget deferred drafts and clear markers before optional open branches.
        let mut expansions = Vec::new();
        if !self.closed_pending_deleted.is_empty() || !emitted_tombstones.is_empty() {
            for (index, tab) in snap.tabs.iter_mut().enumerate() {
                if let Tab::Workspace(saved) = tab
                    && !saved.view.expanded_session_ids.is_empty()
                {
                    expansions.push((index, std::mem::take(&mut saved.view.expanded_session_ids)));
                }
            }
        }
        snap.tabs.extend(
            self.closed
                .iter()
                .filter(|saved| saved.persist_closed_drafts())
                .map(|saved| {
                    let mut saved = saved.clone();
                    saved.view.archived_for_prompt_receipts = true;
                    saved.view.expanded_session_ids.clear();
                    Tab::Workspace(saved)
                }),
        );
        // Account for archives and reclaim stale copies before allocating deferred drafts.
        if !emitted_tombstones.is_empty() && super::super::encode(&snap).is_err() {
            for (clear_idx, id, targeted) in emitted_tombstones {
                if let Tab::Workspace(current) = &mut snap.tabs[clear_idx]
                    && current.drafts.get(&id).is_some_and(String::is_empty)
                {
                    current.drafts.remove(&id);
                }
                for target_idx in targeted {
                    if let Tab::Workspace(stale) = &mut snap.tabs[target_idx] {
                        stale.drafts.remove(&id);
                        stale.attachment_drafts.remove(&id);
                        stale.attachment_parts.remove(&id);
                    }
                }
            }
        }
        pack_deferred_closed_drafts(self, &refs, &mut snap, &resynced_projected);
        for (index, ids) in expansions {
            if let Tab::Workspace(saved) = &mut snap.tabs[index] {
                saved.view.expanded_session_ids = ids;
            }
        }
        snap
    }
}
