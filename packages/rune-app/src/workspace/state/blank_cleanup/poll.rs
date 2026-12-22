use super::super::super::hooks;
use super::super::{State, Tx, Ui, strip};
use super::{InFlight, Step, Sweep, locally_protected};
use crate::{
    backend::Backend,
    catalog::Project,
    settings::{self, notification_routing::Category},
    strings::t,
};
use codenomad_client::{TryRecvError, blank_session_cleanup::BlankCleanupError, bounded};

fn handle_unauthorized(s: &mut State, backend: &Backend) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = crate::settings::authentication_required(s, backend);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        crate::platform::pairing::observe(s);
    }
}

fn sweep_current(ui: &Ui, index: usize, s: &State, sweep: &Sweep) -> bool {
    let entry = &ui.entries[index];
    if entry.project.as_ref().map(|p| p.id.as_str()) != Some(sweep.project.id.as_str()) {
        return false;
    }
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if l.authentication_required
        || l.catalogue_watch.as_ref().map(|w| (w.id(), w.generation())) != sweep.watch_generation
    {
        return false;
    }
    l.connection
        .as_ref()
        .is_some_and(|conn| conn.client.same_connection(&sweep.backend.client))
}

fn remove_deleted_session(ui: &mut Ui, s: &mut State, source: &Backend, session_id: &str) {
    if source.client.server_identity_mismatch() {
        return;
    }
    let server = source.client.server_identity();
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        // A confirmed write still belongs to its connection after the last stream closes.
        let matches = match &entry.binding {
            Some(target) => {
                target.base == source.base
                    && !target.client.server_identity_mismatch()
                    && (target.client.same_connection(&source.client)
                        || server.is_some_and(|id| target.client.server_identity() == Some(id)))
            }
            None => strip::matches_launcher_host(entry, s),
        };
        if !matches {
            continue;
        }
        entry.idle_markers.remove(session_id);
        if index == ui.active {
            if let Some(l) = s.screen.launcher_mut() {
                let before = l.sessions.len() + l.linked.rows.len();
                l.sessions.retain(|row| row.id != session_id);
                l.linked.rows.retain(|row| row.id != session_id);
                l.listed_sessions.remove(session_id);
                l.search_results.forget_session(session_id);
                l.visits.forget(&[session_id.to_owned()]);
                if l.sessions.len() + l.linked.rows.len() != before {
                    l.bump_sessions_revision();
                }
            }
        } else {
            entry.sessions.retain(|row| row.id != session_id);
            entry.linked.rows.retain(|row| row.id != session_id);
            entry.listed_sessions.remove(session_id);
            entry.visits.forget(&[session_id.to_owned()]);
        }
    }
}

fn spawn_step(
    s: &State,
    backend: Backend,
    project: Project,
    session_id: String,
    step: Step,
) -> InFlight {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded::<()>(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let sid = session_id.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            match step {
                Step::Preflight => {
                    backend
                        .verify_blank_session_cancellable(&project, &sid, &cancelled)
                        .await
                }
                Step::Dispatch => {
                    backend
                        .delete_blank_session_cancellable(&project, &sid, &cancelled)
                        .await
                }
            }
        };
        if let Some(outcome) = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten()
            && !cancelled.is_closed()
            && out.try_send(outcome).is_ok()
        {
            wake();
        }
    });
    InFlight {
        session_id,
        step,
        aborted: false,
        cancel: Some(cancel),
        reply,
    }
}

pub(in crate::workspace::state) fn poll(s: &mut State, ui: &mut Ui, _tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut toasts: Vec<(Backend, usize)> = Vec::new();
    let mut removed = Vec::new();
    let mut unauthorized: Vec<Backend> = Vec::new();

    for index in 0..ui.entries.len() {
        let Some(mut sweep) = ui.entries[index].blank_cleanup.sweep.take() else {
            continue;
        };
        if !sweep_current(ui, index, s, &sweep) {
            continue;
        }
        if !settings::auto_cleanup_blank_sessions(s) {
            if sweep
                .in_flight
                .as_ref()
                .is_none_or(|active| active.step != Step::Dispatch)
            {
                continue;
            }
            sweep.candidates.clear();
        }

        if let Some(in_flight) = sweep.in_flight.as_mut()
            && in_flight.step == Step::Preflight
            && (sweep.protected.contains(&in_flight.session_id)
                || locally_protected(ui, index, s, &in_flight.session_id))
        {
            // Cancel HTTP preflight and close `reply` atomically before reading any queued
            // outcome so a received 401 is preserved while a completed preflight never posts.
            in_flight.cancel = None;
            in_flight.reply.close();
            in_flight.aborted = true;
        }

        let mut stop_sweep = false;
        if let Some(in_flight) = sweep.in_flight.take() {
            match in_flight.reply.try_recv() {
                Ok(Err(BlankCleanupError::Unauthorized)) => {
                    unauthorized.push(sweep.backend);
                    continue;
                }
                Ok(Err(err)) if err.is_unavailable() => {
                    stop_sweep = true;
                }
                Ok(Ok(true)) => match in_flight.step {
                    Step::Preflight => {
                        if !in_flight.aborted
                            && !sweep.protected.contains(&in_flight.session_id)
                            && !locally_protected(ui, index, s, &in_flight.session_id)
                        {
                            sweep.in_flight = Some(spawn_step(
                                s,
                                sweep.backend.clone(),
                                sweep.project.clone(),
                                in_flight.session_id,
                                Step::Dispatch,
                            ));
                        }
                    }
                    Step::Dispatch => {
                        sweep.deleted_count += 1;
                        removed.push((sweep.backend.clone(), in_flight.session_id));
                        changed = true;
                    }
                },
                Ok(Ok(false)) | Ok(Err(_)) => {}
                Err(TryRecvError::Closed) => {
                    if !in_flight.aborted {
                        stop_sweep = true;
                    }
                }
                Err(TryRecvError::Empty) => {
                    sweep.in_flight = Some(in_flight);
                }
            }
        }

        if stop_sweep {
            sweep.candidates.clear();
        }

        while sweep.in_flight.is_none() {
            let Some(candidate) = sweep.candidates.pop_front() else {
                break;
            };
            if sweep.protected.contains(&candidate) || locally_protected(ui, index, s, &candidate) {
                continue;
            }
            sweep.in_flight = Some(spawn_step(
                s,
                sweep.backend.clone(),
                sweep.project.clone(),
                candidate,
                Step::Preflight,
            ));
        }

        if sweep.in_flight.is_some() {
            ui.entries[index].blank_cleanup.sweep = Some(sweep);
        } else if sweep.deleted_count > 0 {
            toasts.push((sweep.backend, sweep.deleted_count));
        }
    }

    for (source, session_id) in removed {
        remove_deleted_session(ui, s, &source, &session_id);
    }
    for (backend, count) in toasts {
        let key = if count == 1 {
            "sessionState.cleanup.toast.one"
        } else {
            "sessionState.cleanup.toast.other"
        };
        let message = t(key).replace("{count}", &count.to_string());
        hooks::emit_notification_from(s, backend, Category::Sessions, message, false);
        changed = true;
    }
    for backend in unauthorized {
        handle_unauthorized(s, &backend);
        changed = true;
    }
    changed
}
