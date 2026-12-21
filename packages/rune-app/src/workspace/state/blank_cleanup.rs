//! Automatic blank-session cleanup sweep (`autoCleanupBlankSessions`), matching Solid
//! `stores/blank-session-cleanup.ts` and `stores/session-state.ts:cleanupBlankSessions`.

mod poll;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod sweep_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(super) use poll::poll;

use super::{Entry, State, Tab, Ui};
use crate::{backend::Backend, catalog::Project, settings};
use codenomad_client::{Receiver, Sender, blank_session_cleanup::BlankCleanupError};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Preflight,
    Dispatch,
}

struct InFlight {
    session_id: String,
    step: Step,
    aborted: bool,
    cancel: Option<Sender<()>>,
    reply: Receiver<Result<bool, BlankCleanupError>>,
}

struct Sweep {
    backend: Backend,
    project: Project,
    watch_generation: Option<(u64, u64)>,
    protected: HashSet<String>,
    candidates: VecDeque<String>,
    in_flight: Option<InFlight>,
    deleted_count: usize,
}

#[derive(Default)]
pub(super) struct Runner {
    sweep: Option<Sweep>,
}

impl Runner {
    pub(super) fn clear(&mut self) {
        self.sweep = None;
    }

    #[cfg(test)]
    pub(super) fn active(&self) -> bool {
        self.sweep.is_some()
    }
}

pub(crate) fn schedule(s: &mut State, exclude_session_id: &str) {
    if !settings::auto_cleanup_blank_sessions(s) {
        return;
    }
    let Some(l) = s.screen.launcher() else {
        return;
    };
    if l.authentication_required {
        return;
    }
    let (Some(backend), Some(project)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let watch_generation = l.catalogue_watch.as_ref().map(|w| (w.id(), w.generation()));
    let mut seen = HashSet::new();
    let mut candidates = VecDeque::new();
    for row in l.sessions.iter().chain(l.linked.rows.iter()) {
        if row.id != exclude_session_id
            && !row.id.starts_with("ses_cn_schedule_")
            && seen.insert(row.id.clone())
        {
            candidates.push_back(row.id.clone());
        }
    }
    if candidates.is_empty() {
        return;
    }
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let entry = &mut ui.entries[ui.active];
    if entry.project.as_ref().map(|p| p.id.as_str()) != Some(project.id.as_str()) {
        return;
    }
    if let Some(existing) = &mut entry.blank_cleanup.sweep
        && existing.project.id == project.id
        && existing.watch_generation == watch_generation
        && existing.backend.client.same_connection(&backend.client)
    {
        // Reuse the in-flight sweep on the same connection (matching Solid `automaticCleanupRequests`)
        // so creating another blank session never restarts a sweep that could delete the first one.
        existing.protected.insert(exclude_session_id.to_owned());
        return;
    }
    let mut protected = HashSet::new();
    protected.insert(exclude_session_id.to_owned());
    entry.blank_cleanup.sweep = Some(Sweep {
        backend,
        project,
        watch_generation,
        protected,
        candidates,
        in_flight: None,
        deleted_count: 0,
    });
    (s.wake)();
}

/// Returns `true` while an automatic `POST /session-cleanup/:sessionId` deletion is already
/// in flight on the server for `(project_id, session_id)`.
pub(crate) fn is_deleting_session(s: &State, project_id: &str, session_id: &str) -> bool {
    s.workspace.as_ref().is_some_and(|ui| {
        ui.entries.iter().any(|entry| {
            entry.blank_cleanup.sweep.as_ref().is_some_and(|sweep| {
                sweep.project.id == project_id
                    && sweep.in_flight.as_ref().is_some_and(|active| {
                        active.step == Step::Dispatch && active.session_id == session_id
                    })
            })
        })
    })
}

/// Synchronously aborts any in-flight automatic preflight targeting `session_id` (and removes it
/// from pending candidates) when the user selects or edits it. Once `POST` deletion has already
/// been dispatched, keep waiting for its authoritative server outcome.
pub(crate) fn abort_for_session(s: &mut State, session_id: &str) {
    let mut woke = false;
    if let Some(ui) = &mut s.workspace {
        for entry in &mut ui.entries {
            let Some(sweep) = entry.blank_cleanup.sweep.as_mut() else {
                continue;
            };
            sweep.protected.insert(session_id.to_owned());
            sweep.candidates.retain(|id| id != session_id);
            if let Some(active) = sweep.in_flight.as_mut()
                && active.step == Step::Preflight
                && active.session_id == session_id
            {
                active.cancel = None;
                active.reply.close();
                active.aborted = true;
                if active.reply.is_empty() {
                    sweep.in_flight = None;
                }
                woke = true;
            }
        }
    }
    if woke {
        (s.wake)();
    }
}

/// Synchronously aborts any automatic blank-cleanup sweep bound to `project_id`.
pub(crate) fn abort_for_project(s: &mut State, project_id: &str) {
    if let Some(ui) = &mut s.workspace {
        for entry in &mut ui.entries {
            if entry
                .blank_cleanup
                .sweep
                .as_ref()
                .is_some_and(|sweep| sweep.project.id == project_id)
            {
                entry.blank_cleanup.clear();
            }
        }
    }
}

/// Synchronously aborts any in-flight automatic preflight whose target just became locally
/// protected (draft, attachment, unconfirmed prompt, command receipt, or rebind).
pub(crate) fn abort_if_protected(s: &mut State) {
    let targets: Vec<String> = s
        .workspace
        .as_ref()
        .map(|ui| {
            ui.entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let sweep = entry.blank_cleanup.sweep.as_ref()?;
                    let active = sweep.in_flight.as_ref()?;
                    if active.step != Step::Preflight {
                        return None;
                    }
                    locally_protected(ui, index, s, &active.session_id)
                        .then(|| active.session_id.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    for session_id in targets {
        abort_for_session(s, &session_id);
    }
}

fn entry_has_session(entry: &Entry, active: bool, s: &State, session_id: &str) -> bool {
    if active {
        s.screen.launcher().is_some_and(|l| {
            l.sessions.iter().any(|row| row.id == session_id)
                || l.linked.rows.iter().any(|row| row.id == session_id)
        })
    } else {
        entry.sessions.iter().any(|row| row.id == session_id)
            || entry.linked.rows.iter().any(|row| row.id == session_id)
    }
}

fn locally_protected(ui: &Ui, owner_index: usize, s: &State, session_id: &str) -> bool {
    let owner = &ui.entries[owner_index];
    if !entry_has_session(owner, owner_index == ui.active, s, session_id) {
        return true;
    }
    if !matches!(owner.saved, Tab::Workspace(_)) {
        return true;
    }
    super::cleanup::session_protected_in_workspace(s, ui, session_id)
}
