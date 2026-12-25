//! Scoped async session actions triggered from the Command Palette and global hotkeys:
//! compact, undo, redo, and session-wide tool/reasoning pruning.
mod prune;
mod prune_view;
mod session;

pub(crate) use prune::run_remove_technical_parts;
pub(super) use prune::{cancel_prune, confirm_prune};
pub(super) use prune_view::prune_confirm_overlay;
pub(crate) use session::{run_compact, run_redo, run_undo};

use crate::{State, backend::Backend, shell::shortcuts, workspace};
use codenomad_client::{
    Receiver,
    message_actions::{CleanupOutcome, CleanupPlan, CleanupSelection},
};
use rune::Tx;
use std::rc::Rc;

pub(super) struct PruneConfirm {
    pub scope: Rc<()>,
    backend: Backend,
    plan: Option<CleanupPlan>,
    selection: CleanupSelection,
    counts: Option<(usize, usize, usize)>,
    older_count: usize,
    pub submitting: bool,
    pub return_focus: Option<String>,
}

enum PruneScanError {
    Unauthorized,
    Unavailable,
    Blocked(String),
    Failed(String),
}

enum Flight {
    Compact {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<(), (String, bool)>>,
    },
    Undo {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<Option<(String, String)>, bool>>,
    },
    Redo {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<Option<String>, bool>>,
    },
    PruneScan {
        scope: Rc<()>,
        backend: Backend,
        return_focus: Option<String>,
        rx: Receiver<Result<CleanupPlan, PruneScanError>>,
    },
    PruneApply {
        scope: Rc<()>,
        backend: Backend,
        title: String,
        return_focus: Option<String>,
        rx: Receiver<CleanupOutcome>,
    },
}

impl Flight {
    fn scope(&self) -> &Rc<()> {
        match self {
            Flight::Compact { scope, .. }
            | Flight::Undo { scope, .. }
            | Flight::Redo { scope, .. }
            | Flight::PruneScan { scope, .. }
            | Flight::PruneApply { scope, .. } => scope,
        }
    }
}

#[derive(Default)]
pub(super) struct Host {
    flight: Option<Flight>,
    // A scope change can replace the foreground action, never a submitted write.
    cleanups: Vec<Flight>,
    pub prune_confirm: Option<Box<PruneConfirm>>,
}

impl Host {
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.flight.is_some() || !self.cleanups.is_empty()
    }

    pub(super) fn busy_for(&self, s: &State) -> bool {
        self.flight.iter().chain(&self.cleanups).any(|flight| {
            s.current_scope(flight.scope())
                || matches!(flight, Flight::PruneApply { backend, .. }
                    if active_session_backend(s).is_some_and(|active| active.same_session_scope(backend)))
        })
    }

    pub(super) fn dismiss_confirm(&mut self) {
        self.prune_confirm = None;
    }
}

pub(super) fn active_session_backend(s: &State) -> Option<Backend> {
    if !shortcuts::has_active_session(s) || crate::chat::reader::placement_pending(s) {
        return None;
    }
    if let Some(backend) = s.composer.picker.backend()
        && !backend.workspace.is_empty()
        && !backend.session.is_empty()
    {
        return Some(backend.clone());
    }
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    let project = l.project.as_ref()?;
    let session_id = workspace::active_session(s)?;
    let mut backend = l.connection.clone()?;
    backend.workspace = project.id.clone();
    backend.session = session_id.to_owned();
    Some(backend)
}

pub(in crate::shell) fn can_compact(s: &State) -> bool {
    active_session_backend(s).is_some() && !s.command_palette.actions.busy_for(s)
}

pub(in crate::shell) fn can_undo(s: &State) -> bool {
    crate::chat::message_actions::has_authoritative_history(s)
        && !s.history_detached
        && active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
        && s.messages.iter().any(|m| m.role == "user")
}

pub(in crate::shell) fn can_redo(s: &State) -> bool {
    s.transcript_display.messages.can_restore()
        && crate::timeline::history_unreadable(s).is_none()
        && active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
}

pub(in crate::shell) fn can_prune(s: &State) -> bool {
    crate::timeline::history_unreadable(s).is_none()
        && active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
        && !super::prune_confirm_open(s)
}

pub(super) fn prune_scanning(s: &State) -> bool {
    matches!(
        &s.command_palette.actions.flight,
        Some(Flight::PruneScan { scope, .. }) if s.current_scope(scope)
    )
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    // A cleanup plan is bound to the connection and folder ID which computed it.
    if let Some(confirm) = s.command_palette.actions.prune_confirm.as_ref()
        && (!s.current_scope(&confirm.scope)
            || !confirm.submitting
                && active_session_backend(s)
                    .is_some_and(|active| !active.same_session_scope(&confirm.backend)))
    {
        s.command_palette.actions.prune_confirm = None;
        changed = true;
    }

    for cleanup in std::mem::take(&mut s.command_palette.actions.cleanups) {
        changed |= poll_flight(s, tx, cleanup);
    }
    if let Some(flight) = s.command_palette.actions.flight.take() {
        changed |= poll_flight(s, tx, flight);
    }
    if changed {
        tx.instant();
    }
    changed
}

fn poll_flight(s: &mut State, tx: &mut Tx, flight: Flight) -> bool {
    match flight {
        Flight::Compact {
            scope,
            backend,
            session_id,
            rx,
        } => session::poll_compact(s, tx, scope, backend, session_id, rx),
        Flight::Undo {
            scope,
            backend,
            session_id,
            rx,
        } => session::poll_undo(s, tx, scope, backend, session_id, rx),
        Flight::Redo {
            scope,
            backend,
            session_id,
            rx,
        } => session::poll_redo(s, tx, scope, backend, session_id, rx),
        Flight::PruneScan {
            scope,
            backend,
            return_focus,
            rx,
        } => prune::poll_scan(s, tx, scope, backend, return_focus, rx),
        Flight::PruneApply {
            scope,
            backend,
            title,
            return_focus,
            rx,
        } => prune::poll_apply(s, tx, scope, backend, title, return_focus, rx),
    }
}
