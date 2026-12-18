//! UI-thread task dispatch, cancellation-aware channel waits, and live `WindowContext` extraction.
use super::{AutomationBridge, MAIN_WINDOW_ID, WindowContext, actions, lock_recover};
use crate::State;
use rune::Tx;
use rune_theme_codenomad::shell::WindowFeed;
use serde_json::Value;
use std::{
    any::Any,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub(super) const UI_DISPATCH_TIMEOUT: Duration = Duration::from_millis(600);
pub(super) const TASK_PENDING: u8 = 0;
pub(super) const TASK_RUNNING: u8 = 1;
pub(super) const TASK_ABANDONED: u8 = 2;

pub(super) type UiTask = Box<dyn FnOnce(&mut dyn Any, &mut Tx) -> bool + Send>;
pub(super) type UiRead = Box<dyn FnOnce(&dyn Any) + Send>;

pub(crate) trait WindowDispatcher: Send + Sync {
    fn dispatch(&self, f: UiTask) -> bool;
    fn read_layout(&self, f: UiRead) -> bool {
        self.dispatch(Box::new(move |s, _| {
            f(s);
            true
        }))
    }
    fn quit(&self) {}
}

pub(super) struct AppHandleDispatcher<S: 'static>(pub(super) WindowFeed<S>);

impl<S: 'static> WindowDispatcher for AppHandleDispatcher<S> {
    fn dispatch(&self, f: UiTask) -> bool {
        self.0.update_if(move |s, tx| f(s, tx));
        true
    }

    fn read_layout(&self, f: UiRead) -> bool {
        self.0.update_if(move |s, _| {
            f(s);
            false
        });
        true
    }

    fn quit(&self) {
        self.0.quit();
    }
}

impl AutomationBridge {
    pub(in crate::platform) fn read_context(
        &self,
        session_id: Option<&str>,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<WindowContext> {
        let window = self.active_window()?;
        if window.window_id != MAIN_WINDOW_ID {
            return Some(WindowContext::minimal(
                &window.window_id,
                &window.window_instance,
            ));
        }
        let dispatcher = self.dispatcher()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let session_owned = session_id.map(str::to_owned);
        if !dispatcher.read_layout(Box::new(move |s| {
            let ctx = dispatched_context(
                s,
                &window.window_id,
                &window.window_instance,
                session_owned.as_deref(),
            );
            let _ = tx.try_send(ctx);
        })) {
            return None;
        }
        wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        )
    }

    pub(in crate::platform) fn sync_ui_turn(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<u64> {
        let dispatcher = self.dispatcher()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(TASK_PENDING));
        let task_state = state.clone();
        let frame_gen = self.frame_gen.clone();
        if !dispatcher.read_layout(Box::new(move |_| {
            if task_state
                .compare_exchange(
                    TASK_PENDING,
                    TASK_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return;
            }
            let _ = tx.try_send(frame_gen.load(Ordering::Acquire));
        })) {
            return None;
        }
        if let Some(gen_at_turn) = wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        ) {
            return Some(gen_at_turn);
        }
        if state
            .compare_exchange(
                TASK_PENDING,
                TASK_ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return None;
        }
        rx.recv_timeout(Duration::from_millis(50)).ok()
    }

    pub(in crate::platform) fn dispatch_tx(
        &self,
        f: impl FnOnce(&mut Tx) -> bool + Send + 'static,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<u64, Value> {
        if cancelled() || Instant::now() >= expires {
            return Err(actions::action_error(
                "Native request expired before execution",
            ));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(TASK_PENDING));
        let task_state = state.clone();
        let frame_gen = self.frame_gen.clone();
        let window = Arc::downgrade(&self.window);
        let task: UiTask = Box::new(move |_, ui_tx| {
            if task_state
                .compare_exchange(
                    TASK_PENDING,
                    TASK_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return false;
            }
            let applied = window.upgrade().and_then(|window| {
                let window = lock_recover(&window);
                window
                    .available()
                    .then(|| (f(ui_tx), frame_gen.load(Ordering::Acquire)))
            });
            let (changed, result) = match applied {
                Some((changed, generation)) => (changed, Ok(generation)),
                None => (
                    false,
                    Err(actions::target_error(
                        "CodeNomad window is unavailable; inspect again",
                    )),
                ),
            };
            let _ = tx.try_send(result);
            changed
        });
        let queued = {
            let window = lock_recover(&self.window);
            window.available()
                && window
                    .dispatcher
                    .as_ref()
                    .is_some_and(|dispatcher| dispatcher.dispatch(task))
        };
        if !queued {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        }
        if let Some(result) = wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        ) {
            return result;
        }
        if state
            .compare_exchange(
                TASK_PENDING,
                TASK_ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return Err(actions::action_error(
                "Timed out waiting for CodeNomad window to apply action",
            ));
        }
        // The UI thread already entered `f` right as the waiter timed out; finish waiting briefly
        // so we never report an executed action as failed.
        if let Ok(result) = rx.recv_timeout(Duration::from_millis(50)) {
            return result;
        }
        Err(actions::action_error(
            "Timed out waiting for CodeNomad window to apply action",
        ))
    }
}

pub(in crate::platform) fn wait_channel<T>(
    rx: &mpsc::Receiver<T>,
    deadline: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<T> {
    loop {
        if cancelled() {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return rx.try_recv().ok();
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(value) => return Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

pub(super) fn dispatched_context(
    state: &dyn Any,
    window_id: &str,
    window_instance: &str,
    session_id: Option<&str>,
) -> WindowContext {
    if window_id == MAIN_WINDOW_ID
        && let Some(state) = state.downcast_ref::<State>()
    {
        return extract_context(state, window_id, window_instance, session_id);
    }
    WindowContext::minimal(window_id, window_instance)
}

/// Extract live window/tab/workspace/session context from `crate::State` without touching
/// `workspace/` or `launcher/` internals.
pub(crate) fn extract_context(
    s: &State,
    window_id: &str,
    window_instance: &str,
    invoking_session: Option<&str>,
) -> WindowContext {
    let mut ctx = WindowContext::minimal(window_id, window_instance);

    let mut active_is_local = true;
    if let Some((tab_key, saved)) = s.workspace.as_ref().and_then(|ui| ui.active_workspace()) {
        ctx.tab_id = Some(tab_key.to_owned());
        if let Some(ref backend_id) = saved.backend_id {
            active_is_local = false;
            let ws = saved.workspace_id.as_deref().unwrap_or("");
            ctx.instance_id = Some(format!("{backend_id}~{ws}"));
        } else {
            ctx.instance_id = saved.workspace_id.clone().or_else(|| {
                s.screen
                    .launcher()
                    .and_then(|l| l.project.as_ref())
                    .map(|p| p.id.clone())
            });
        }
        if !s.screen.is_launcher() {
            ctx.session_id = saved.active_session_id.clone();
        }
    } else if let Some(launcher) = s.screen.launcher() {
        ctx.instance_id = launcher.project.as_ref().map(|p| p.id.clone());
    }

    if let Some(target_session) = invoking_session.filter(|id| !id.is_empty()) {
        let visible_local = active_is_local && ctx.session_id.as_deref() == Some(target_session);
        let open_in_other_tab = s
            .screen
            .launcher()
            .and_then(|l| l.connection.as_ref())
            .is_some_and(|conn| {
                s.workspace
                    .as_ref()
                    .and_then(|ui| ui.open_session_tab_target(s, conn, target_session))
                    .is_some()
            });
        let listed_in_local_launcher = active_is_local
            && s.screen.launcher().is_some_and(|l| {
                l.listed_sessions.contains(target_session)
                    || l.sessions.iter().any(|row| row.id == target_session)
            });
        ctx.session_open = visible_local || open_in_other_tab || listed_in_local_launcher;
    }

    ctx
}
