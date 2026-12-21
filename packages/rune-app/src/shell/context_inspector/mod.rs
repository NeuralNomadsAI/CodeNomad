//! On-demand session context usage inspector state and visible cancellable read lifecycle.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub(crate) use view::{handle_key, overlay};

use crate::{
    State,
    backend::Backend,
    platform,
    shell::{blocked_by_higher_modal, handle_unauthorized, session_target},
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

pub(super) fn is_empty_usage(usage: &SessionContextUsage) -> bool {
    usage.window.measured == 0
        && usage.estimated_total == 0
        && !usage.compacted
        && usage.compaction_count == 0
        && usage.buckets.is_empty()
        && usage.steps.is_empty()
        && usage.cache.last.input == 0
        && usage.cache.last.cache_read == 0
        && usage.cache.last.cache_write == 0
        && usage.cache.session.input == 0
        && usage.cache.session.cache_read == 0
        && usage.cache.session.cache_write == 0
        && usage.cache.misses == 0
}

pub(crate) fn can_open(s: &State) -> bool {
    session_target::has_active_session_read_target(s)
}

pub(crate) fn is_open(s: &State) -> bool {
    let host = &s.shell.context_inspector;
    host.open
        && host
            .scope
            .as_ref()
            .is_some_and(|scope| s.current_scope(scope))
        && host
            .bound
            .as_ref()
            .is_some_and(|bound| session_target::matches_active_session_read_target(s, bound))
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if is_open(s) {
        close(s, tx);
    } else {
        if s.shell.context_inspector.open {
            s.shell.context_inspector.dismiss();
        }
        open(s, tx);
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if crate::shell::shortcuts::modal_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let Some(backend) = session_target::active_session_read_target(s) else {
        return;
    };
    crate::shell::Panels::dismiss_outside(s, tx);
    let scope = s.input_scope.clone();
    let host = &mut s.shell.context_inspector;
    host.dismiss();
    host.open = true;
    host.scope = Some(scope);
    host.bound = Some(backend.clone());
    host.return_focus = Some(CONTEXT_METER_KEY.to_owned());
    start_read(s, backend);
    tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
    tx.instant();
}

pub(crate) fn refresh(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        s.shell.context_inspector.dismiss();
        tx.instant();
        return;
    }
    let Some(backend) = session_target::active_session_read_target(s) else {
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
        host.dismiss();
        tx.instant();
        return;
    }
    host.error = None;
    host.cancelled = false;
    start_read(s, backend);
    tx.instant();
}

pub(crate) fn cancel_read(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        s.shell.context_inspector.dismiss();
        tx.instant();
        return;
    }
    let host = &mut s.shell.context_inspector;
    if host.in_flight.is_some() {
        host.cancel_flight();
        if host.data.is_none() {
            host.error = None;
        }
        host.cancelled = true;
        tx.instant();
    }
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    let return_focus = is_open(s).then(|| {
        s.shell
            .context_inspector
            .return_focus
            .take()
            .unwrap_or_else(|| CONTEXT_METER_KEY.to_owned())
    });
    s.shell.context_inspector.dismiss();
    if let Some(key) = return_focus {
        tx.return_focus(&key, tx.focus_visible());
    }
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
        if s.shell.context_inspector.in_flight.is_some()
            || s.shell.context_inspector.bound.is_some()
            || s.shell.context_inspector.data.is_some()
            || s.shell.context_inspector.error.is_some()
        {
            s.shell.context_inspector.dismiss();
            return true;
        }
        return false;
    }

    if !is_open(s) {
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
                && session_target::matches_active_session_read_target(s, &flight.backend);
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
                    ) || s
                        .shell
                        .context_inspector
                        .data
                        .as_ref()
                        .is_some_and(is_empty_usage)
                    {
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
