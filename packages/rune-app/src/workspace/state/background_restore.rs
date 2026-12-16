//! Opens restored inactive workspace tabs on the connected server in the background so
//! catalogue SSE events and active/pending session hydration surface activity and prompts
//! without requiring the user to visit each tab first.
use super::{State, Tab, Tx, Ui};
use crate::workspace::opening::Opening;
use codenomad_client::{Receiver, TryRecvError, bounded};

const MAX_BACKGROUND_RESTORES: usize = 2;

pub(super) struct InFlight {
    intent: String,
    connection_generation: u64,
    reply: Receiver<crate::history::Result<Opening>>,
}

impl InFlight {
    pub(super) fn intent(&self) -> &str {
        &self.intent
    }
}

pub(super) fn poll(s: &mut State, ui: &mut Ui, tx: &mut Tx) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let booting = l.booting();
    #[cfg(target_arch = "wasm32")]
    let booting = false;
    let auth_required = l.authentication_required;
    let connection_generation = l.connection_generation;
    let backend = l.connection.clone();
    let can_launch = ui.ready
        && !booting
        && !auth_required
        && !l.pending
        && backend
            .as_ref()
            .is_some_and(|b| !(l.server_id.is_none() && b.client.needs_capability_recheck()));

    let mut changed = false;
    let mut adopted_any = false;
    let mut active_in_flight = 0usize;

    for (index, entry) in ui.entries.iter_mut().enumerate() {
        let Some(in_flight) = entry.background_restore.take() else {
            continue;
        };
        let still_applicable = index != ui.active
            && entry.project.is_none()
            && entry.cache.is_none()
            && matches!(&entry.saved, Tab::Workspace(saved) if crate::launcher::matches_saved_backend(l, saved))
            && !auth_required
            && in_flight.connection_generation == connection_generation;
        if !still_applicable {
            ui.openings.revoke_intent(&in_flight.intent);
            continue;
        }
        match in_flight.reply.try_recv() {
            Ok(Ok(opening)) => {
                let project = opening.project.clone();
                let binding = opening.backend.clone();
                if backend
                    .as_ref()
                    .is_some_and(|b| b.client.same_connection(&binding.client))
                    && opening.adopt().is_ok()
                {
                    if let Tab::Workspace(saved) = &mut entry.saved {
                        saved.workspace_id = Some(project.id.clone());
                        saved.temporary = project.temporary;
                    }
                    entry.project = Some(project);
                    entry.binding = Some(binding);
                    entry.selected_server = crate::launcher::saved_server::capture(l);
                    entry.background_only = true;
                    adopted_any = true;
                    changed = true;
                }
            }
            Ok(Err(_)) | Err(TryRecvError::Closed) => {}
            Err(TryRecvError::Empty) => {
                entry.background_restore = Some(in_flight);
                active_in_flight += 1;
            }
        }
    }

    if adopted_any {
        if let Some(l) = s.screen.launcher_mut() {
            crate::launcher::watch_catalogue(l);
        }
        ui.changed();
        tx.instant();
    }

    if !can_launch || active_in_flight >= MAX_BACKGROUND_RESTORES {
        return changed;
    }
    let Some(backend) = backend else {
        return changed;
    };
    let Some(l) = s.screen.launcher() else {
        return changed;
    };
    let wake = s.wake.clone();

    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if active_in_flight >= MAX_BACKGROUND_RESTORES {
            break;
        }
        if index == ui.active
            || entry.project.is_some()
            || entry.cache.is_some()
            || entry.background_restore.is_some()
            || entry.background_restore_attempted == Some(connection_generation)
        {
            continue;
        }
        let Tab::Workspace(saved) = &entry.saved else {
            continue;
        };
        if saved.folder.is_empty() || !crate::launcher::matches_saved_backend(l, saved) {
            continue;
        }
        let intent = format!("bg-restore:{}", entry.key);
        let Ok(pending) = ui.openings.begin(backend.clone(), &intent) else {
            break;
        };
        entry.background_restore_attempted = Some(connection_generation);
        let folder = saved.folder.clone();
        let (out, reply) = bounded(1);
        let wake = wake.clone();
        crate::platform::spawn(async move {
            let result = pending.create(&folder).await;
            let _ = out.send(result).await;
            wake();
        });
        entry.background_restore = Some(InFlight {
            intent,
            connection_generation,
            reply,
        });
        active_in_flight += 1;
    }

    changed
}
