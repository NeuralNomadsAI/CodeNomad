//! Tracks and controls the coordinator session's `/goal` while the Mission Reader
//! displays an overview of a Mission with `coordinatorGoal: true` (#1788).
use super::{
    super::detail::{CancelToken, Snapshot},
    ReaderTarget,
};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, TryRecvError, Wake,
    backend::Backend,
    bounded,
    session_goal::{
        Action, CAPABILITY, CommandError, Goal, GoalStatus, Snapshot as GoalSnapshot, valid_session,
    },
};

#[derive(Default)]
pub(super) struct CoordinatorGoal {
    scope: Option<(String, String)>,
    goal: Option<Goal>,
    dirty: bool,
    stale: bool,
    read: Option<(CancelToken, Receiver<GoalSnapshot>)>,
    command: Option<Receiver<Result<(), CommandError>>>,
}

impl CoordinatorGoal {
    pub(super) fn goal(&self) -> Option<&Goal> {
        self.goal.as_ref()
    }

    pub(super) fn busy(&self) -> bool {
        self.command.is_some()
    }

    pub(super) fn disabled(&self) -> bool {
        self.stale || self.command.is_some() || self.scope.is_none()
    }

    pub(super) fn clear(&mut self) {
        if let Some((cancel, _)) = self.read.take() {
            cancel.cancel();
        }
        self.scope = None;
        self.goal = None;
        self.dirty = false;
        self.stale = false;
        self.command = None;
    }

    pub(super) fn suspend(&mut self) {
        if let Some((cancel, _)) = self.read.take() {
            cancel.cancel();
        }
        if self.scope.is_some() {
            self.stale = true;
            self.dirty = true;
        }
    }

    pub(super) fn invalidate(&mut self) {
        if self.scope.is_some() {
            self.dirty = true;
        }
    }

    pub(super) fn changed(&mut self, workspace: &str, session: &str, snapshot: &GoalSnapshot) {
        if self
            .scope
            .as_ref()
            .is_some_and(|(ws, sid)| ws == workspace && sid == session)
        {
            match snapshot {
                GoalSnapshot::Goal(goal) => {
                    if let Some((cancel, _)) = self.read.take() {
                        cancel.cancel();
                    }
                    self.dirty = false;
                    self.stale = false;
                    self.goal.clone_from(goal);
                }
                GoalSnapshot::Unsupported => {
                    if let Some((cancel, _)) = self.read.take() {
                        cancel.cancel();
                    }
                    self.dirty = false;
                    self.stale = false;
                    self.goal = None;
                }
                GoalSnapshot::Unavailable => {
                    self.stale = true;
                    self.dirty = true;
                }
            }
        }
    }

    pub(super) fn poll(
        &mut self,
        backend: &Backend,
        target: Option<&ReaderTarget>,
        snapshot: Option<&Snapshot>,
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        let mut changed = false;
        let wanted = match (target, snapshot) {
            (Some(ReaderTarget::Overview { mission_id }), Some(snap))
                if snap.header.root.id == *mission_id
                    && snap.header.root.coordinator_goal()
                    && !backend.workspace.is_empty()
                    && !backend.client.server_identity_mismatch()
                    && backend.client.supports(CAPABILITY) =>
            {
                let sid = snap.header.root.coordinator_session_id();
                valid_session(sid).then(|| (backend.workspace.clone(), sid.to_owned()))
            }
            _ => None,
        };
        if self.scope != wanted {
            if let Some((cancel, _)) = self.read.take() {
                cancel.cancel();
            }
            self.scope = wanted;
            self.goal = None;
            self.stale = false;
            self.command = None;
            self.dirty = self.scope.is_some();
            changed = true;
        }

        if let Some(rx) = &self.command {
            match rx.try_recv() {
                Ok(_) | Err(TryRecvError::Closed) => {
                    self.command = None;
                    self.dirty = self.scope.is_some();
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some((_, rx)) = &self.read {
            match rx.try_recv() {
                Ok(result) => {
                    self.read = None;
                    if !self.dirty {
                        match result {
                            GoalSnapshot::Goal(goal) => {
                                self.goal = goal;
                                self.stale = false;
                            }
                            GoalSnapshot::Unsupported => {
                                self.goal = None;
                                self.stale = false;
                            }
                            GoalSnapshot::Unavailable => {}
                        }
                    }
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    self.read = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some((_, session_id)) = &self.scope
            && self.dirty
            && self.read.is_none()
            && self.command.is_none()
        {
            self.dirty = false;
            let (cancel, signal) = CancelToken::new();
            let (out, rx) = bounded(1);
            let mut session_backend = backend.clone();
            session_backend.session = session_id.clone();
            let reads = reads.clone();
            let wake = wake.clone();
            platform::spawn(async move {
                let Some(snapshot) = signal
                    .with_background(&reads, session_backend.session_goal())
                    .await
                else {
                    return;
                };
                if !signal.is_cancelled() && out.send(snapshot).await.is_ok() {
                    wake();
                }
            });
            self.read = Some((cancel, rx));
        }

        changed
    }

    pub(super) fn run(&mut self, backend: &Backend, wake: &Wake, goal_id: &str, action: Action) {
        if self.disabled() {
            return;
        }
        let Some(goal) = &self.goal else {
            return;
        };
        if goal.id != goal_id
            || matches!(
                (action, goal.status),
                (Action::Pause, GoalStatus::Paused | GoalStatus::Complete)
                    | (Action::Resume, GoalStatus::Active | GoalStatus::Complete)
            )
        {
            return;
        }
        let Some((_, session_id)) = &self.scope else {
            return;
        };
        if let Some((cancel, _)) = self.read.take() {
            cancel.cancel();
        }
        let (tx, rx) = bounded(1);
        let mut session_backend = backend.clone();
        session_backend.session = session_id.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let result = session_backend.session_goal_command(action).await;
            let _ = tx.try_send(result);
            wake();
        });
        self.command = Some(rx);
        self.dirty = true;
    }
}
