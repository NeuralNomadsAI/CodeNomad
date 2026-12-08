use super::recovery::recover_missing_session_draft_in;
use crate::workspace::is_local_draft_id;
use crate::workspace::state::{Backend, State, Tab, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::workspace::state) enum RestoredProbeOutcome {
    Resolved,
    Transient(u64),
}

pub(in crate::workspace::state) struct RestoredProbeResult {
    pub scope: crate::workspace::state::ProjectScope,
    pub id: String,
    pub connection_generation: u64,
    pub backend_base: String,
    pub started_epoch: u64,
    pub absence: Option<Option<codenomad_client::catalog::SessionAbsence>>,
}

pub(in crate::workspace::state) struct RestoredProbeTarget {
    pub scope: crate::workspace::state::ProjectScope,
    pub backend: Backend,
    pub project: crate::catalog::Project,
    pub connection_generation: u64,
}

const RESTORED_DRAFT_PROBE_CAP: usize = crate::workspace::MAX_DRAFTS * 2;

fn current_probe_connection(s: &State) -> Option<(u64, String)> {
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    let conn = l.connection.as_ref()?;
    Some((l.connection_generation, conn.base.clone()))
}

pub(in crate::workspace::state) fn probe_startup_archives(s: &mut State) {
    let Some(ui) = s
        .workspace
        .as_mut()
        .filter(|ui| !ui.startup_archived_probes.is_empty())
    else {
        return;
    };
    let Some(launcher) = s
        .screen
        .launcher()
        .filter(|launcher| !launcher.authentication_required)
    else {
        return;
    };
    let Some(backend) = launcher.connection.clone() else {
        return;
    };
    let backend_id = if launcher.local_connection() {
        None
    } else if cfg!(target_arch = "wasm32") {
        Some("web")
    } else {
        Some("external")
    };
    let server_id = launcher.server_id.as_deref();
    let connection_generation = launcher.connection_generation;
    let mut admitted = Vec::new();
    ui.startup_archived_probes.retain(|(scope, id)| {
        if scope.backend_id.as_deref() != backend_id
            || (backend_id.is_some()
                && (server_id.is_none() || scope.server_id.as_deref() != server_id))
        {
            return true;
        }
        if ui
            .closed
            .iter()
            .chain(ui.entries.iter().filter_map(|entry| match &entry.saved {
                Tab::Workspace(saved) => Some(saved),
                _ => None,
            }))
            .any(|saved| scope.matches(saved) && saved.view.pending_prompts.contains_key(id))
            && !ui
                .restored_draft_in_flight
                .iter()
                .any(|(project, key, generation)| {
                    project.same_scope(scope) && key == id && *generation == connection_generation
                })
        {
            admitted.push((scope.clone(), id.clone()));
        }
        false
    });
    if admitted.is_empty() {
        return;
    }
    ui.restored_draft_in_flight.extend(
        admitted
            .iter()
            .map(|(scope, id)| (scope.clone(), id.clone(), connection_generation)),
    );
    let presence = ui.restored_draft_presence_epoch.clone();
    let out = ui.restored_draft_checks.0.clone();
    let wake = s.wake.clone();
    crate::platform::spawn(async move {
        for (scope, id) in admitted {
            if out.is_closed() {
                return;
            }
            let started_epoch = presence
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                .wrapping_add(1);
            let absence = backend.probe_archived_session_absence(&id).await;
            if out
                .send(RestoredProbeResult {
                    scope,
                    id,
                    connection_generation,
                    backend_base: backend.base.clone(),
                    started_epoch,
                    absence,
                })
                .await
                .is_err()
            {
                return;
            }
            wake();
        }
    });
}

fn scope_has_restored_key(
    ui: &Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
) -> bool {
    !is_local_draft_id(id) && probe_keys(ui, scope).any(|key| key == id)
}

fn probe_keys<'a>(
    ui: &'a Ui,
    scope: &'a crate::workspace::state::ProjectScope,
) -> impl Iterator<Item = &'a String> {
    std::iter::once(ui.active)
        .chain((0..ui.entries.len()).filter(|&idx| idx != ui.active))
        .filter_map(|idx| {
            let entry = ui.entries.get(idx)?;
            match &entry.saved {
                Tab::Workspace(saved) if scope.matches(saved) => Some((entry, saved)),
                _ => None,
            }
        })
        .flat_map(|(entry, saved)| {
            entry
                .restored_drafts
                .keys()
                .chain(saved.view.pending_prompts.keys())
        })
        .chain(
            ui.closed
                .iter()
                .filter(|saved| scope.matches(saved))
                .flat_map(|saved| saved.view.pending_prompts.keys()),
        )
}

fn scope_has_in_flight_key(
    ui: &Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
) -> bool {
    ui.restored_draft_in_flight
        .iter()
        .any(|(sc, existing_id, _)| sc.same_scope(scope) && existing_id == id)
}

fn set_restored_probe_outcome(
    ui: &mut Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
    outcome: RestoredProbeOutcome,
) {
    if !scope_has_restored_key(ui, scope, id) {
        return;
    }
    if let Some((_, _, existing)) = ui
        .restored_draft_checked
        .iter_mut()
        .find(|(sc, existing_id, _)| sc.same_scope(scope) && existing_id == id)
    {
        if *existing != RestoredProbeOutcome::Resolved {
            *existing = outcome;
        }
    } else {
        ui.restored_draft_checked
            .push((scope.clone(), id.to_owned(), outcome));
    }
}

pub(in crate::workspace::state) fn note_sessions_present_in_scope_epochs<I>(
    ui: &mut Ui,
    scope: &crate::workspace::state::ProjectScope,
    proofs: I,
) where
    I: IntoIterator<Item = (String, u64)>,
{
    for (id, epoch) in proofs {
        note_session_present_in_scope_at(ui, scope, &id, epoch);
    }
}

pub(super) fn note_session_present_in_scope(
    ui: &mut Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
) {
    if is_local_draft_id(id) {
        return;
    }
    let relevant = scope_has_restored_key(ui, scope, id) || scope_has_in_flight_key(ui, scope, id);
    if !relevant {
        return;
    }
    let epoch = ui
        .restored_draft_presence_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        .wrapping_add(1);
    note_session_present_in_scope_at(ui, scope, id, epoch);
}

fn note_session_present_in_scope_at(
    ui: &mut Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
    epoch: u64,
) {
    if is_local_draft_id(id) {
        return;
    }
    let relevant = scope_has_restored_key(ui, scope, id) || scope_has_in_flight_key(ui, scope, id);
    if !relevant {
        return;
    }
    if let Some((_, _, existing_epoch)) = ui
        .restored_draft_seen_present
        .iter_mut()
        .find(|(sc, existing_id, _)| sc.same_scope(scope) && existing_id == id)
    {
        *existing_epoch = (*existing_epoch).max(epoch);
    } else {
        ui.restored_draft_seen_present
            .push((scope.clone(), id.to_owned(), epoch));
    }
    if !scope_has_in_flight_key(ui, scope, id) {
        set_restored_probe_outcome(ui, scope, id, RestoredProbeOutcome::Resolved);
    }
}

fn prune_restored_probe_state(ui: &mut Ui, current_conn_gen: Option<u64>) {
    let live_restored: Vec<(crate::workspace::state::ProjectScope, String)> = {
        let mut keys = Vec::new();
        for entry in &ui.entries {
            let Tab::Workspace(w) = &entry.saved else {
                continue;
            };
            let scope = crate::workspace::state::ProjectScope::from_workspace(w);
            for id in entry
                .restored_drafts
                .keys()
                .chain(w.view.pending_prompts.keys())
            {
                if !is_local_draft_id(id)
                    && !keys.iter().any(
                        |(sc, existing): &(crate::workspace::state::ProjectScope, String)| {
                            sc.same_scope(&scope) && existing == id
                        },
                    )
                {
                    keys.push((scope.clone(), id.clone()));
                }
            }
        }
        for saved in &ui.closed {
            let scope = crate::workspace::state::ProjectScope::from_workspace(saved);
            for id in saved.view.pending_prompts.keys() {
                if !keys
                    .iter()
                    .any(|(sc, existing)| sc.same_scope(&scope) && existing == id)
                {
                    keys.push((scope.clone(), id.clone()));
                }
            }
        }
        keys
    };
    let in_live = |scope: &crate::workspace::state::ProjectScope, id: &str| {
        live_restored
            .iter()
            .any(|(sc, existing)| sc.same_scope(scope) && existing == id)
    };
    ui.restored_draft_checked
        .retain(|(sc, id, _)| in_live(sc, id));
    let in_flight = &ui.restored_draft_in_flight;
    ui.restored_draft_seen_present.retain(|(sc, id, _)| {
        in_live(sc, id)
            || in_flight
                .iter()
                .any(|(f_sc, f_id, _)| f_sc.same_scope(sc) && f_id == id)
    });
    ui.restored_draft_targets.retain(|target| {
        current_conn_gen.is_none_or(|cg| target.connection_generation == cg)
            && live_restored.iter().any(|(sc, id)| {
                sc.same_scope(&target.scope)
                    && !ui.restored_draft_checked.iter().any(|(c_sc, c_id, out)| {
                        c_sc.same_scope(sc)
                            && c_id == id
                            && (*out == RestoredProbeOutcome::Resolved
                                || *out
                                    == RestoredProbeOutcome::Transient(
                                        target.connection_generation,
                                    ))
                    })
            })
    });
}

fn session_currently_bound_in_scope(
    s: &State,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
) -> bool {
    let Some(ui) = &s.workspace else {
        return false;
    };
    let active_matches = ui
        .entries
        .get(ui.active)
        .is_some_and(|e| matches!(&e.saved, Tab::Workspace(w) if scope.matches(w)));
    if active_matches
        && !s.screen.is_launcher()
        && crate::workspace::state::active_session(s) == Some(id)
    {
        return true;
    }
    ui.entries.iter().any(|entry| {
        matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w) && w.active_session_id.as_deref() == Some(id))
            && entry.binding.as_ref().is_some_and(|b| b.session == id)
    })
}

fn pump_restored_draft_probes(s: &mut State) {
    let Some((conn_gen, backend_base)) = current_probe_connection(s) else {
        return;
    };
    let batches: Vec<(
        crate::workspace::state::ProjectScope,
        Backend,
        crate::catalog::Project,
        std::sync::Arc<std::sync::atomic::AtomicU64>,
        Vec<String>,
        codenomad_client::Sender<RestoredProbeResult>,
    )> = {
        let Some(ui) = &mut s.workspace else {
            return;
        };
        prune_restored_probe_state(ui, Some(conn_gen));
        let targets: Vec<(
            crate::workspace::state::ProjectScope,
            Backend,
            crate::catalog::Project,
        )> = ui
            .restored_draft_targets
            .iter()
            .filter(|t| t.connection_generation == conn_gen && t.backend.base == backend_base)
            .map(|t| (t.scope.clone(), t.backend.clone(), t.project.clone()))
            .collect();
        let mut launched = Vec::new();
        for (scope, backend, project) in targets {
            let in_flight_count = ui
                .restored_draft_in_flight
                .iter()
                .filter(|(sc, _, cg)| sc.same_scope(&scope) && *cg == conn_gen)
                .count();
            let available = RESTORED_DRAFT_PROBE_CAP.saturating_sub(in_flight_count);
            if available == 0 {
                continue;
            }
            let mut to_check = Vec::new();
            for id in probe_keys(ui, &scope) {
                if is_local_draft_id(id)
                    || to_check.iter().any(|existing| existing == id)
                    || ui
                        .restored_draft_checked
                        .iter()
                        .any(|(sc, existing_id, out)| {
                            sc.same_scope(&scope)
                                && existing_id == id
                                && (*out == RestoredProbeOutcome::Resolved
                                    || *out == RestoredProbeOutcome::Transient(conn_gen))
                        })
                    || ui
                        .restored_draft_in_flight
                        .iter()
                        .any(|(sc, existing_id, cg)| {
                            sc.same_scope(&scope) && existing_id == id && *cg == conn_gen
                        })
                {
                    continue;
                }
                to_check.push(id.clone());
                if to_check.len() >= available {
                    break;
                }
            }
            if to_check.is_empty() {
                continue;
            }
            let presence_epoch = ui.restored_draft_presence_epoch.clone();
            for id in &to_check {
                ui.restored_draft_in_flight
                    .push((scope.clone(), id.clone(), conn_gen));
            }
            launched.push((
                scope,
                backend,
                project,
                presence_epoch,
                to_check,
                ui.restored_draft_checks.0.clone(),
            ));
        }
        launched
    };
    let wake = s.wake.clone();
    for (scope, backend, project, presence_epoch, ids, out) in batches {
        let wake = wake.clone();
        let backend_base = backend.base.clone();
        crate::platform::spawn(async move {
            for id in ids {
                let started_epoch = presence_epoch
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    .wrapping_add(1);
                let absence = backend.probe_session_absence(&project, &id).await;
                if out
                    .send(RestoredProbeResult {
                        scope: scope.clone(),
                        id,
                        connection_generation: conn_gen,
                        backend_base: backend_base.clone(),
                        started_epoch,
                        absence,
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                wake();
            }
        });
    }
}

/// Records fresh presence proof for listed/created sessions in the active workspace scope
/// without cancelling any in-flight absence probes.
pub fn note_restored_draft_sessions_present(
    s: &mut State,
    listed: &std::collections::HashSet<String>,
) {
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let Some(Tab::Workspace(active_ws)) = ui.entries.get(ui.active).map(|e| &e.saved) else {
        return;
    };
    let scope = crate::workspace::state::ProjectScope::from_workspace(active_ws);
    for id in listed {
        note_session_present_in_scope(ui, &scope, id);
    }
}

/// Starts bounded, project-scoped absence checks for hydrated non-local draft session IDs not
/// already present in `listed`, checked, or in-flight. Runs immediately on project open (even
/// when the listing is paginated); only a confirmed 404 from the current connection that is not
/// contradicted by fresher presence proof triggers draft recovery.
pub fn check_restored_draft_sessions(
    s: &mut State,
    backend: &Backend,
    project: &crate::catalog::Project,
    listed: &std::collections::HashSet<String>,
) {
    let Some((conn_gen, backend_base)) = current_probe_connection(s) else {
        return;
    };
    if backend.base != backend_base {
        return;
    }
    if let Some(ui) = &mut s.workspace
        && let Some(Tab::Workspace(active_ws)) = ui.entries.get(ui.active).map(|e| &e.saved)
    {
        let scope = crate::workspace::state::ProjectScope::from_workspace(active_ws);
        for id in listed {
            note_session_present_in_scope(ui, &scope, id);
        }
        if let Some(existing) = ui
            .restored_draft_targets
            .iter_mut()
            .find(|t| t.scope.same_scope(&scope))
        {
            existing.backend = backend.clone();
            existing.project = project.clone();
            existing.connection_generation = conn_gen;
        } else {
            ui.restored_draft_targets.push(RestoredProbeTarget {
                scope,
                backend: backend.clone(),
                project: project.clone(),
                connection_generation: conn_gen,
            });
        }
    }
    pump_restored_draft_probes(s);
}

/// Resumes restored-draft absence checks for already-open projects belonging to the newly
/// reauthenticated connection (covering openings that completed while `authentication_required`
/// was armed and transient failures from an earlier connection generation). Never reuses
/// pre-reauthentication `listed_sessions` as fresh presence proof for the new generation.
pub fn resume_restored_draft_checks(
    s: &mut State,
    live_ids: Option<&std::collections::HashSet<String>>,
) {
    let Some((backend, backend_id, server_id, conn_gen)) = s.screen.launcher().and_then(|l| {
        if l.authentication_required {
            return None;
        }
        let backend = l.connection.clone()?;
        let backend_id = (!l.local_connection()).then(|| {
            if cfg!(target_arch = "wasm32") {
                "web".to_owned()
            } else {
                "external".to_owned()
            }
        });
        Some((
            backend,
            backend_id,
            l.server_id.clone(),
            l.connection_generation,
        ))
    }) else {
        return;
    };
    if let Some(ui) = &mut s.workspace {
        let mut scopes = Vec::new();
        for entry in &ui.entries {
            let Tab::Workspace(w) = &entry.saved else {
                continue;
            };
            let Some(project) = &entry.project else {
                continue;
            };
            if w.backend_id != backend_id
                || (backend_id.is_some() && w.server_id != server_id)
                || live_ids.is_some_and(|ids| !ids.contains(&project.id))
            {
                continue;
            }
            let scope = crate::workspace::state::ProjectScope::from_workspace(w);
            if !scopes.iter().any(
                |(sc, _): &(
                    crate::workspace::state::ProjectScope,
                    crate::catalog::Project,
                )| { sc.same_scope(&scope) },
            ) {
                scopes.push((scope, project.clone()));
            }
        }
        for (scope, project) in scopes {
            if let Some(existing) = ui
                .restored_draft_targets
                .iter_mut()
                .find(|t| t.scope.same_scope(&scope))
            {
                existing.backend = backend.clone();
                existing.project = project;
                existing.connection_generation = conn_gen;
            } else {
                ui.restored_draft_targets.push(RestoredProbeTarget {
                    scope,
                    backend: backend.clone(),
                    project,
                    connection_generation: conn_gen,
                });
            }
        }
    }
    pump_restored_draft_probes(s);
}

pub(in crate::workspace::state) fn poll_restored_draft_checks(s: &mut State) -> bool {
    let completed: Vec<_> = {
        let Some(ui) = &mut s.workspace else {
            return false;
        };
        let mut items = Vec::new();
        while let Ok(item) = ui.restored_draft_checks.1.try_recv() {
            items.push(item);
        }
        items
    };
    if completed.is_empty() {
        return false;
    }
    let active_conn = current_probe_connection(s);
    let mut deleted = Vec::new();
    for result in completed {
        let bound_now = session_currently_bound_in_scope(s, &result.scope, &result.id);
        let Some(ui) = &mut s.workspace else {
            break;
        };
        ui.restored_draft_in_flight
            .retain(|(existing_scope, existing_id, existing_gen)| {
                !(existing_scope.same_scope(&result.scope)
                    && existing_id == &result.id
                    && *existing_gen == result.connection_generation)
            });
        let Some((current_gen, ref current_base)) = active_conn else {
            continue;
        };
        if result.connection_generation != current_gen || result.backend_base != *current_base {
            continue;
        }
        let contradicted_by_presence = bound_now
            || ui
                .restored_draft_seen_present
                .iter()
                .any(|(sc, existing_id, epoch)| {
                    sc.same_scope(&result.scope)
                        && existing_id == &result.id
                        && *epoch > result.started_epoch
                });
        if contradicted_by_presence {
            set_restored_probe_outcome(
                ui,
                &result.scope,
                &result.id,
                RestoredProbeOutcome::Resolved,
            );
            continue;
        }
        match result.absence {
            Some(absence) => {
                set_restored_probe_outcome(
                    ui,
                    &result.scope,
                    &result.id,
                    RestoredProbeOutcome::Resolved,
                );
                if absence == Some(codenomad_client::catalog::SessionAbsence::NotFound) {
                    deleted.push((result.scope, result.id));
                }
            }
            None => {
                set_restored_probe_outcome(
                    ui,
                    &result.scope,
                    &result.id,
                    RestoredProbeOutcome::Transient(result.connection_generation),
                );
            }
        }
    }
    let mut changed = false;
    for (scope, id) in deleted {
        let target_idx = s.workspace.as_ref().and_then(|ui| {
            ui.entries
                .iter()
                .enumerate()
                .find_map(|(idx, entry)| {
                    (!entry.closing_deferred
                        && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
                    .then_some(idx)
                })
                .or_else(|| {
                    ui.entries.iter().position(
                        |entry| matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)),
                    )
                })
        });
        if let Some(idx) = target_idx {
            let revision = s.workspace.as_ref().map(|ui| ui.revision);
            changed |= recover_missing_session_draft_in(s, Some(idx), &id);
            changed |= revision != s.workspace.as_ref().map(|ui| ui.revision);
        } else if let Some(ui) = &mut s.workspace {
            // Exact deletion settles the receipt even when draft recovery has no destination yet.
            ui.forget_closed_unconfirmed_for_scope(&scope, &id);
            let mut updated = false;
            for (index, archived) in ui.closed.iter_mut().enumerate() {
                if scope.matches(archived) {
                    updated |= archived.view.pending_prompts.remove(&id).is_some();
                    if let Some(attempts) = ui.closed_unconfirmed_attempts.get_mut(index) {
                        attempts.remove(&id);
                    }
                }
            }
            if !ui
                .closed_pending_deleted
                .iter()
                .any(|(existing_scope, existing_id)| {
                    existing_scope.same_scope(&scope) && existing_id == &id
                })
            {
                ui.closed_pending_deleted.push((scope, id));
                updated = true;
            }
            if updated {
                ui.changed();
                ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
                changed = true;
            }
        }
    }
    pump_restored_draft_probes(s);
    changed
}
