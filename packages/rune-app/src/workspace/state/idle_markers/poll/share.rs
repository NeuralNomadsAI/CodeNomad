use super::super::super::strip::{build_tab_scope, same_tab_host};
use super::super::super::{Entry, State, Tx, Ui};
use super::super::authority::attested_server;
use super::super::reconcile;
use crate::settings;
use std::collections::HashSet;

// Hydration is per occurrence, but a parent must still have the request after
// the nested occurrence closes. Publish only to ancestors on the attested server.
pub(in crate::workspace::state) fn share_pending(
    entries: &mut [Entry],
    refresh_parents: bool,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let mut changed = false;
    // Apply settlements before copying live requests, independently of tab order.
    for index in 0..entries.len() {
        let retired = std::mem::take(&mut entries[index].idle_markers.retired_requests);
        let reads = std::mem::take(&mut entries[index].idle_markers.pending_reads);
        if retired.is_empty() && reads.is_empty() {
            continue;
        }
        let Some(server) = attested_server(&entries[index]).map(str::to_owned) else {
            continue;
        };
        for (i, target) in entries.iter_mut().enumerate() {
            if i == index {
                continue;
            }
            if attested_server(target) == Some(&server) {
                for (form, id) in &retired {
                    changed |= target.idle_markers.retire_request(*form, id);
                }
                for read in &reads {
                    changed |= target.idle_markers.apply_coverage(read, false);
                }
            } else if !target.idle_markers.deferred_requests.is_empty() {
                target
                    .idle_markers
                    .prune_deferred(&server, &retired, &reads);
            }
        }
    }
    for target in entries.iter_mut() {
        if !target.idle_markers.deferred_requests.is_empty()
            && target.catalogue.request.is_none()
            && let Some(server) = attested_server(target).map(str::to_owned)
        {
            changed |= reconcile::publish_deferred(target, &server, now, keep_unseen);
        }
    }
    for index in 0..entries.len() {
        let (before, rest) = entries.split_at_mut(index);
        let (source, after) = rest.split_first_mut().unwrap();
        let publish = std::mem::take(&mut source.idle_markers.pending_changed);
        if !publish && !refresh_parents {
            continue;
        }
        let Some(server) = attested_server(source) else {
            continue;
        };
        for target in before.iter_mut().chain(after) {
            let restoring = target.project.is_none() && target.binding.is_none();
            if (restoring || attested_server(target) == Some(server))
                && same_tab_host(source, target)
            {
                changed |= reconcile::share_with_parent(source, target, server, now, keep_unseen);
            }
        }
    }
    changed
}

pub(super) fn refresh_idle_presentation_in(s: &State, ui: &mut Ui, now: f64, tx: &mut Tx) -> bool {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let active_index = ui.active;
    let empty_listed = HashSet::new();
    let mut changed = false;
    for index in 0..ui.entries.len() {
        let (visible, wake_deadline) = {
            let scope = build_tab_scope(&ui.entries, index, active_index, s, &empty_listed);
            ui.entries[index]
                .idle_markers
                .idle_presentation_in_scope(now, keep_unseen, &scope)
        };
        if let Some(deadline) = wake_deadline {
            tx.wake_at(deadline);
        }
        if ui.entries[index].idle_markers.last_visible != visible {
            ui.entries[index].idle_markers.last_visible = visible;
            changed = true;
        }
    }
    changed
}

pub(in crate::workspace::state) fn refresh_idle_presentation(
    s: &mut State,
    now: f64,
    tx: &mut Tx,
) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    let changed = refresh_idle_presentation_in(s, &mut ui, now, tx);
    s.workspace = Some(ui);
    changed
}
