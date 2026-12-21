//! On-demand session context usage inspector state and visible cancellable read lifecycle.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub(crate) use view::{handle_key, overlay};

use crate::{
    State,
    backend::Backend,
    platform,
    shell::{blocked_by_higher_modal, handle_unauthorized, launcher_replaces_project},
    workspace,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    context_usage::{ContextUsageError, SessionContextUsage},
};
use rune::Tx;
use rune_theme_codenomad::shell::{CONTEXT_METER_KEY, context_inspector as theme};
use std::rc::Rc;

struct Flight {
    generation: u64,
    backend: Backend,
    cancel: Sender<()>,
    rx: Receiver<Result<SessionContextUsage, ContextUsageError>>,
}

#[derive(Default)]
pub(crate) struct Host {
    open: bool,
    scope: Option<Rc<()>>,
    bound: Option<Backend>,
    generation: u64,
    in_flight: Option<Flight>,
    data: Option<SessionContextUsage>,
    error: Option<ContextUsageError>,
    cancelled: bool,
    info_open: bool,
    hovered_prompt: Option<usize>,
    hovered_delta: Option<usize>,
    return_focus: Option<String>,
    viewport: (f32, f32),
}

impl Host {
    fn cancel_flight(&mut self) {
        if let Some(flight) = self.in_flight.take() {
            flight.cancel.close();
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn dismiss(&mut self) {
        self.cancel_flight();
        self.open = false;
        self.scope = None;
        self.bound = None;
        self.data = None;
        self.error = None;
        self.cancelled = false;
        self.info_open = false;
        self.hovered_prompt = None;
        self.hovered_delta = None;
        self.return_focus = None;
    }

    pub(super) fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }
}

pub(crate) fn active_session_backend(s: &State) -> Option<Backend> {
    if s.screen.is_launcher()
        || launcher_replaces_project(s)
        || crate::launcher::pending_selection(s).is_some()
        || s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
    {
        return None;
    }
    let active_sid = workspace::active_session(s);
    if let Some(backend) = s.transcript_display.messages.backend().cloned()
        && !backend.workspace.is_empty()
        && !backend.session.is_empty()
        && !backend.session.starts_with("ses_cn_schedule_")
        && active_sid.is_none_or(|sid| sid == backend.session)
    {
        return Some(backend);
    }
    let launcher = s.screen.launcher()?;
    let project = launcher.project.as_ref()?;
    let sid = active_sid?;
    if project.id.is_empty() || sid.is_empty() || sid.starts_with("ses_cn_schedule_") {
        return None;
    }
    let mut backend = launcher.connection.clone()?;
    backend.workspace = project.id.clone();
    backend.session = sid.to_owned();
    Some(backend)
}

pub(crate) fn can_open(s: &State) -> bool {
    !blocked_by_higher_modal(s) && active_session_backend(s).is_some()
}

pub(crate) fn is_open(s: &State) -> bool {
    s.shell.context_inspector.open
        && s.shell
            .context_inspector
            .scope
            .as_ref()
            .is_some_and(|scope| s.current_scope(scope))
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if is_open(s) {
        close(s, tx);
    } else {
        open(s, tx);
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if crate::shell::shortcuts::modal_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    crate::shell::Panels::dismiss_outside(s, tx);
    let scope = s.input_scope.clone();
    let host = &mut s.shell.context_inspector;
    if host
        .bound
        .as_ref()
        .is_none_or(|prev| !prev.same_session_scope(&backend))
    {
        host.data = None;
        host.error = None;
        host.hovered_prompt = None;
        host.hovered_delta = None;
    }
    host.open = true;
    host.scope = Some(scope);
    host.bound = Some(backend.clone());
    host.cancelled = false;
    host.info_open = false;
    host.return_focus = Some(CONTEXT_METER_KEY.to_owned());
    start_read(s, backend);
    tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
    tx.instant();
}

pub(crate) fn refresh(s: &mut State, tx: &mut Tx) {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        s.shell.context_inspector.dismiss();
        tx.instant();
        return;
    };
    let host = &mut s.shell.context_inspector;
    if host
        .bound
        .as_ref()
        .is_none_or(|prev| !prev.same_session_scope(&backend))
    {
        host.data = None;
        host.error = None;
        host.hovered_prompt = None;
        host.hovered_delta = None;
        host.bound = Some(backend.clone());
    }
    host.cancelled = false;
    start_read(s, backend);
    tx.instant();
}

pub(crate) fn cancel_read(s: &mut State, tx: &mut Tx) {
    if s.shell.context_inspector.in_flight.is_some() {
        s.shell.context_inspector.cancel_flight();
        s.shell.context_inspector.cancelled = true;
        tx.instant();
    }
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    let return_focus = s
        .shell
        .context_inspector
        .return_focus
        .take()
        .unwrap_or_else(|| CONTEXT_METER_KEY.to_owned());
    s.shell.context_inspector.dismiss();
    tx.return_focus(&return_focus, tx.focus_visible());
    tx.instant();
}

fn start_read(s: &mut State, backend: Backend) {
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let host = &mut s.shell.context_inspector;
    host.cancel_flight();
    let generation = host.generation;
    let (cancel, cancel_rx) = bounded(1);
    let (out_tx, rx) = bounded(1);
    let req_backend = backend.clone();
    platform::spawn(async move {
        let Some(_permit) = reads.visible(&cancel_rx).await else {
            return;
        };
        let Some(outcome) =
            platform::reads::cancellable(&cancel_rx, req_backend.session_context_usage()).await
        else {
            return;
        };
        let mapped = match outcome {
            Ok(usage) => Ok(usage),
            Err(err) => Err(err
                .downcast_ref::<ContextUsageError>()
                .cloned()
                .unwrap_or(ContextUsageError::UnexpectedResponse)),
        };
        if !cancel_rx.is_closed() {
            let _ = out_tx.send(mapped).await;
            wake();
        }
    });
    host.in_flight = Some(Flight {
        generation,
        backend,
        cancel,
        rx,
    });
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.shell.context_inspector.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        if is_open(s) {
            tx.instant();
        }
        true
    } else {
        false
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.shell.context_inspector.open {
        if s.shell.context_inspector.in_flight.is_some() {
            s.shell.context_inspector.cancel_flight();
            return true;
        }
        return false;
    }

    let scope_matches = s
        .shell
        .context_inspector
        .scope
        .as_ref()
        .is_some_and(|scope| s.current_scope(scope));
    let current = active_session_backend(s);
    let same_target = scope_matches
        && current.as_ref().is_some_and(|cur| {
            s.shell
                .context_inspector
                .bound
                .as_ref()
                .is_some_and(|bound| bound.same_session_scope(cur))
        });
    if !same_target {
        s.shell.context_inspector.dismiss();
        tx.instant();
        return true;
    }

    let Some(flight) = s.shell.context_inspector.in_flight.take() else {
        return false;
    };
    match flight.rx.try_recv() {
        Ok(result) => {
            let matches_flight = flight.generation == s.shell.context_inspector.generation
                && current
                    .as_ref()
                    .is_some_and(|cur| flight.backend.same_session_scope(cur));
            if !matches_flight {
                return false;
            }
            match result {
                Ok(usage) => {
                    if usage.session_id != flight.backend.session {
                        s.shell.context_inspector.error =
                            Some(ContextUsageError::UnexpectedResponse);
                    } else {
                        s.shell.context_inspector.data = Some(usage);
                        s.shell.context_inspector.error = None;
                        s.shell.context_inspector.hovered_prompt = None;
                        s.shell.context_inspector.hovered_delta = None;
                    }
                    s.shell.context_inspector.cancelled = false;
                }
                Err(err) => {
                    if err == ContextUsageError::Unauthorized {
                        handle_unauthorized(s, &flight.backend);
                    }
                    if matches!(
                        err,
                        ContextUsageError::Unavailable
                            | ContextUsageError::Unauthorized
                            | ContextUsageError::WorkspaceUnavailable
                            | ContextUsageError::SessionUnavailable
                            | ContextUsageError::Forbidden(_)
                    ) {
                        s.shell.context_inspector.data = None;
                    }
                    s.shell.context_inspector.error = Some(err);
                    s.shell.context_inspector.cancelled = false;
                }
            }
            tx.instant();
            true
        }
        Err(TryRecvError::Empty) => {
            s.shell.context_inspector.in_flight = Some(flight);
            false
        }
        Err(TryRecvError::Closed) => {
            if flight.generation == s.shell.context_inspector.generation {
                s.shell.context_inspector.error = Some(ContextUsageError::Transport(String::new()));
                s.shell.context_inspector.cancelled = false;
                tx.instant();
                true
            } else {
                false
            }
        }
    }
}
