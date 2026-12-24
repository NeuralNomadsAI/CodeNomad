use crate::{State, backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    session_goal::{Action, CAPABILITY, CommandError, Goal, GoalStatus, Snapshot, valid_session},
    transport::Command,
};
use rune::{El, Tx};
use rune_theme_codenomad::status_panel::{self, AutomationBadgeTone, GoalLine};
use std::collections::HashMap;

/// Retained by the window across cached tabs and conversation switches.
#[derive(Default)]
pub(crate) struct Commands(HashMap<(String, String), Flight>);

#[derive(Clone, Default)]
pub(crate) struct ReadDrain {
    pending: Vec<Receiver<()>>,
    prefetches: Vec<Receiver<()>>,
    resume: bool,
}

impl ReadDrain {
    fn track(&mut self, done: Receiver<()>) {
        self.pending.retain(|done| !done.is_closed());
        self.pending.push(done);
    }

    fn drained(&self) -> bool {
        self.pending.iter().all(Receiver::is_closed)
    }

    pub(crate) fn track_prefetch(&mut self, done: Receiver<()>) {
        self.prefetches.retain(|done| !done.is_closed());
        self.prefetches.push(done);
    }

    fn prefetch_settled(&self) -> bool {
        self.prefetches.iter().all(Receiver::is_closed)
    }

    pub(crate) fn defer_resume(&mut self) -> bool {
        self.resume = !self.drained();
        self.resume
    }

    pub(crate) fn poll_resume(&mut self) -> bool {
        self.resume && self.drained() && std::mem::take(&mut self.resume)
    }

    pub(crate) fn pending(&self) -> Vec<Receiver<()>> {
        self.pending.clone()
    }

    pub(crate) async fn wait(self) {
        for done in self.pending {
            let _ = done.recv().await;
        }
    }
}

struct Flight {
    backend: Backend,
    receipt: Receiver<Result<(), CommandError>>,
}

fn command_scope(backend: &Backend) -> (&str, &str) {
    (
        backend.client.server_identity().unwrap_or(&backend.base),
        &backend.session,
    )
}

impl Commands {
    fn pending(&self, scope: (&str, &str)) -> bool {
        self.0
            .keys()
            .any(|(server, session)| (server.as_str(), session.as_str()) == scope)
    }
}

pub(super) struct Panel {
    backend: Option<Backend>,
    online: bool,
    demanded: bool,
    pub(super) expanded: bool,
    dirty: bool,
    stale: bool,
    stream_gap: bool,
    pub(super) goal: Option<Goal>,
    read: Option<(Sender<()>, Receiver<Snapshot>)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            backend: None,
            online: false,
            demanded: false,
            expanded: true,
            dirty: false,
            stale: false,
            stream_gap: false,
            goal: None,
            read: None,
        }
    }
}

impl Panel {
    pub(super) fn supported_in_panel(&self) -> bool {
        self.supported()
    }

    pub(super) fn bind(&mut self, backend: Option<&Backend>) {
        let next = backend.filter(|b| valid_session(&b.session) && !b.workspace.is_empty());
        if self.backend.as_ref().zip(next).is_some_and(|(prev, next)| {
            prev.base == next.base
                && prev.workspace == next.workspace
                && prev.session == next.session
                && prev.session_directory == next.session_directory
                && prev.client.same_connection(&next.client)
        }) {
            return;
        }
        let expanded = self.expanded;
        *self = Self {
            backend: next.cloned(),
            online: self.online,
            expanded,
            ..Self::default()
        };
    }

    pub(super) fn online(&mut self, online: bool) {
        self.online = online;
        if !online {
            self.stale = true;
            self.stream_gap = true;
            self.hide();
        }
    }

    pub(super) fn hide(&mut self) {
        self.demand(false);
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn invalidate_for_directory(&mut self, directory: Option<&str>) {
        if let Some(dir) = directory
            && let Some(session_dir) = self
                .backend
                .as_ref()
                .and_then(|backend| backend.session_directory.as_deref())
            && !codenomad_client::plugins::location_matches(session_dir, dir)
        {
            return;
        }
        self.invalidate();
    }

    pub(super) fn location_moved(&mut self) {
        self.goal = None;
        self.hide();
    }

    pub(super) fn changed(&mut self, workspace: &str, session: &str, snapshot: &Snapshot) {
        if self
            .backend
            .as_ref()
            .is_some_and(|b| b.workspace == workspace && b.session == session)
        {
            if self.online
                && let Snapshot::Goal(goal) = snapshot
            {
                self.read = None;
                self.dirty = false;
                self.goal.clone_from(goal);
                self.stale = false;
                self.stream_gap = false;
            } else {
                self.stale = true;
                self.stream_gap = true;
                self.invalidate();
            }
        }
    }

    fn demand(&mut self, eligible: bool) -> bool {
        let demanded = eligible && self.online && self.supported();
        if self.demanded == demanded {
            return false;
        }
        self.demanded = demanded;
        self.invalidate();
        if !demanded {
            self.stale = true;
            self.read = None;
        }
        true
    }

    fn supported(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|b| !b.client.server_identity_mismatch() && b.client.supports(CAPABILITY))
    }

    fn allows(&self, id: &str, action: Action) -> bool {
        self.demanded
            && self.supported()
            && !self.stale
            && self.goal.as_ref().is_some_and(|goal| {
                goal.id == id
                    && !matches!(
                        (action, goal.status),
                        (Action::Pause, GoalStatus::Paused | GoalStatus::Complete)
                            | (Action::Resume, GoalStatus::Active | GoalStatus::Complete)
                    )
            })
    }

    fn read_if_needed(
        &mut self,
        reads: &platform::reads::Reads,
        drain: &mut ReadDrain,
        wake: &rune::Waker,
    ) {
        if !self.demanded || !self.dirty || self.read.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.dirty = false;
        let (cancel, cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let (done, drained) = bounded::<()>(1);
        drain.track(drained);
        let (reads, wake) = (reads.clone(), wake.clone());
        platform::spawn(async move {
            let result = async {
                let _permit = reads.background(&cancelled).await?;
                platform::reads::cancellable(&cancelled, backend.session_goal()).await
            }
            .await;
            drop(done);
            if let Some(snapshot) = result {
                let _ = out.try_send(snapshot);
            }
            wake();
        });
        self.read = Some((cancel, rx));
    }
}

pub(super) fn is_visible(s: &State) -> bool {
    if s.panel_scripts.covers_status() {
        return false;
    }
    super::right_panel_visible(s)
        && s.shell.floating_sessions().is_none()
        && !crate::preview::is_active_sidecar(s)
        && super::right_panel::effective_active_tab(s) == crate::workspace::RightPanelTab::Status
        && !super::right_panel_customize::current()
            .is_section_hidden(super::right_panel_customize::SECTION_GOAL)
}

fn transcript_settled(s: &State) -> bool {
    s.goal_read_drain.prefetch_settled()
        && !crate::chat::reader::placement_pending(s)
        && s.reader.as_ref().is_some_and(|reader| {
            reader.unreadable() || reader.has_visible_window() && !reader.provisional()
        })
}

fn run(s: &mut State, id: &str, action: Action) {
    if s.status_permissions.settling() || s.composer.input_waiting() {
        return;
    }
    let panel = &s.status_services.goal;
    if !panel.allows(id, action) {
        return;
    }
    let Some(backend) = &panel.backend else {
        return;
    };
    let (server, session) = command_scope(backend);
    if s.goal_commands.pending((server, session)) {
        return;
    }
    let key = (server.to_owned(), session.to_owned());
    let (settled, receipt) = bounded(1);
    let command = Command::Goal {
        action,
        instructions: crate::composer::current_session_instructions(s),
        settled,
    };
    if s.commands
        .as_ref()
        .is_some_and(|pipe| pipe.try_send(command).is_ok())
    {
        s.goal_commands.0.insert(
            key,
            Flight {
                backend: backend.clone(),
                receipt,
            },
        );
        let panel = &mut s.status_services.goal;
        panel.read = None;
        panel.invalidate();
    } else {
        command_failed(s);
    }
}

fn command_failed(s: &mut State) {
    super::notifications::emit_outcome(
        s,
        super::notifications::Category::Sessions,
        None,
        t("instanceShell.goal.error"),
        true,
    );
}

pub(super) fn poll(s: &mut State, visible: bool) -> bool {
    let eligible = visible && transcript_settled(s);
    let panel = &mut s.status_services.goal;
    let mut changed = panel.demand(eligible);
    let scope = panel.backend.as_ref().map(command_scope);
    let mut settled = false;
    let mut errors = Vec::new();
    s.goal_commands.0.retain(|(server, session), flight| {
        let error = match flight.receipt.try_recv() {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(
                error
                    .message
                    .unwrap_or_else(|| t("instanceShell.goal.error").to_owned()),
            ),
            Err(TryRecvError::Closed) => Some(t("instanceShell.goal.error").to_owned()),
            Err(TryRecvError::Empty) => return true,
        };
        if scope == Some((server.as_str(), session.as_str())) {
            settled = true;
        }
        if let Some(message) = error {
            errors.push((flight.backend.clone(), message));
        }
        false
    });
    let pending = scope.is_some_and(|scope| s.goal_commands.pending(scope));
    if settled {
        panel.invalidate();
        changed = true;
    }
    if let Some(snapshot) = panel.read.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
        panel.read = None;
        // A notification during this flight owns the next observation.
        if !panel.dirty {
            match snapshot {
                Snapshot::Goal(goal) => {
                    panel.goal = goal;
                    panel.stale = false;
                    panel.stream_gap = false;
                }
                Snapshot::Unsupported => panel.goal = None,
                Snapshot::Unavailable if !panel.stream_gap => panel.stale = false,
                Snapshot::Unavailable => {}
            }
        }
        changed = true;
    }
    if !pending {
        panel.read_if_needed(&s.reads, &mut s.goal_read_drain, &s.wake);
    }
    for (backend, message) in errors {
        super::notifications::emit_from(
            s,
            backend,
            super::notifications::Category::Sessions,
            message,
            true,
        );
        changed = true;
    }
    changed
}

const GOAL_INFO_KEY: &str = "goal";

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.goal;
    if !panel.supported() || !transcript_settled(s) {
        return None;
    }
    let goal = panel.goal.as_ref()?;
    let busy = s.composer.input_waiting()
        || panel
            .backend
            .as_ref()
            .is_some_and(|b| s.goal_commands.pending(command_scope(b)));
    let (status, tone) = match goal.status {
        GoalStatus::Active => (
            "instanceShell.goal.status.active",
            AutomationBadgeTone::Active,
        ),
        GoalStatus::Paused => (
            "instanceShell.goal.status.paused",
            AutomationBadgeTone::Paused,
        ),
        GoalStatus::Complete => (
            "instanceShell.goal.status.complete",
            AutomationBadgeTone::Done,
        ),
    };
    let status_text = t(status);
    let rounds = goal.rounds.to_string();
    let max = goal.max_rounds.to_string();
    let rounds_compact = format!("{rounds}/{max}");
    let rounds_label = t("instanceShell.goal.rounds")
        .replace("{rounds}", &rounds)
        .replace("{max}", &max);
    let title = t("instanceShell.goal.label");
    let info = super::right_panel::section_info_tip(
        s,
        "status-goal-info",
        GOAL_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.goal.tooltip"),
    );
    let collapsed_extra = (!panel.expanded)
        .then(|| status_panel::goal_collapsed_summary(status_text, tone, &rounds_compact));
    let collapsed_summary = (!panel.expanded).then(|| format!("{status_text} · {rounds_compact}"));

    let body = if panel.expanded {
        let action_handler = |action| {
            let scope = s.input_scope.clone();
            let id = goal.id.clone();
            move |s: &mut State, _: &mut Tx| {
                if s.current_scope(&scope) && is_visible(s) && transcript_settled(s) {
                    run(s, &id, action);
                }
            }
        };
        let toggle = match goal.status {
            GoalStatus::Active => Some((
                &status_panel::PAUSE,
                t("instanceShell.goal.actions.pause"),
                action_handler(Action::Pause),
            )),
            GoalStatus::Paused => Some((
                &status_panel::PLAY,
                t("instanceShell.goal.actions.resume"),
                action_handler(Action::Resume),
            )),
            GoalStatus::Complete => None,
        };
        Some(status_panel::goal_section_row(
            GoalLine {
                label: title,
                status: status_text,
                tone,
                objective: &goal.objective,
                reason: goal.reason.as_deref().unwrap_or_default(),
                rounds: &rounds_compact,
                rounds_label: &rounds_label,
                disabled: !panel.demanded
                    || panel.stale
                    || busy
                    || s.commands.is_none()
                    || s.status_permissions.settling(),
                busy,
            },
            toggle,
            t("instanceShell.goal.actions.clear"),
            action_handler(Action::Clear),
        ))
    } else {
        None
    };

    Some(super::right_panel::status_section_with_header(
        s,
        "status-goal",
        title,
        panel.expanded,
        collapsed_extra,
        collapsed_summary.as_deref(),
        Some(info),
        body,
        crate::screen::action(&s.input_scope, |s| {
            s.status_services.goal.expanded = !s.status_services.goal.expanded;
            super::right_panel::close_info_tip(s, GOAL_INFO_KEY);
        }),
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::Http;
    use serde_json::json;

    #[test]
    fn cached_cold_reader_resumes_only_after_a_cancelled_goal_read_drains() {
        for evicted in [false, true] {
            let mut s = crate::init();
            let (mut reader, _lane) = crate::chat::reader::Reader::open();
            if evicted {
                reader.install(false);
            }
            reader.stop_content();
            s.reader = Some(reader);
            let (running, done) = bounded(1);
            s.goal_read_drain.track(done);

            let mut tx = Tx::default();
            crate::chat::resume(&mut s, &mut tx);
            assert!(!s.reader.as_ref().unwrap().is_resuming());
            assert!(!s.goal_read_drain.poll_resume());
            drop(running);
            assert!(s.goal_read_drain.poll_resume());
            crate::chat::resume(&mut s, &mut tx);
            assert!(s.reader.as_ref().unwrap().is_resuming());
        }
    }

    #[test]
    fn goal_waits_for_the_transcript_and_cancels_when_status_is_hidden() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session = "ses_goal".into();
            let attestation = {
                let backend = backend.clone();
                tokio::spawn(async move { backend.attest_server().await })
            };
            http.accept()
                .await
                .reply(
                    200,
                    json!({
                        "serverId":"fixture","apiContract":1,"capabilities":[CAPABILITY]
                    }),
                )
                .await;
            attestation.await.unwrap().unwrap();

            let mut s = crate::init();
            s.status_services.goal.bind(Some(&backend));
            s.status_services.goal.online(true);
            poll(&mut s, true);
            http.quiet().await;

            // A failed initial window may be retried; it does not release the read gate.
            s.reader = Some(crate::chat::reader::Reader::open().0);
            s.history_error = true;
            poll(&mut s, true);
            http.quiet().await;
            s.history_error = false;
            s.reader.as_mut().unwrap().install(false);
            let (prefetch, completion) = bounded(1);
            s.goal_read_drain.track_prefetch(completion);
            poll(&mut s, true);
            http.quiet().await;
            drop(prefetch);
            poll(&mut s, false);
            http.quiet().await;
            poll(&mut s, true);
            let flight = http.accept().await;
            assert!(
                flight
                    .header
                    .starts_with("GET /api/workspaces/owned/sessions/ses_goal/goal ")
            );
            s.status_services.show(false);
            s.goal_read_drain.clone().wait().await;
            flight.disconnected().await;
            s.status_services
                .goal
                .changed("owned", "ses_goal", &Snapshot::Unavailable);
            poll(&mut s, false);
            http.quiet().await;

            poll(&mut s, true);
            let superseded = http.accept().await;
            s.status_services
                .goal
                .changed("other", "ses_goal", &Snapshot::Goal(None));
            assert!(s.status_services.goal.read.is_some());
            s.status_services
                .goal
                .changed("owned", "ses_goal", &Snapshot::Goal(None));
            superseded.disconnected().await;
            poll(&mut s, true);
            http.quiet().await;

            let active = Snapshot::Goal(Some(Goal {
                id: "goal-id".into(),
                objective: "Ship it".into(),
                reason: None,
                status: GoalStatus::Active,
                rounds: 0.0,
                max_rounds: 3.0,
                updated_at: 1.0,
            }));
            s.status_services.goal.changed("owned", "ses_goal", &active);
            s.status_services.show(false);
            poll(&mut s, true);
            http.accept()
                .await
                .reply(200, json!({"status":"unavailable"}))
                .await;
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while s.status_services.goal.read.is_some() {
                    poll(&mut s, true);
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(s.status_services.goal.allows("goal-id", Action::Pause));

            let (commands, input) = bounded(1);
            s.commands = Some(commands);
            s.status_services.show(false);
            let mut replacement = active.clone();
            if let Snapshot::Goal(Some(goal)) = &mut replacement {
                goal.id = "replacement".into();
            }
            s.status_services
                .goal
                .changed("owned", "ses_goal", &replacement);
            poll(&mut s, true);
            let reopened = http.accept().await;
            run(&mut s, "goal-id", Action::Clear);
            assert!(input.try_recv().is_err());
            s.status_services.goal.changed("owned", "ses_goal", &active);
            reopened.disconnected().await;
            s.phase = crate::Phase::Streaming;
            s.draft = rune::edit::TextEdit::new("Follow-up");
            let mut tx = Tx::default();
            s.commands
                .as_ref()
                .unwrap()
                .try_send(Command::SyncInbox(1))
                .unwrap();
            crate::composer::send(&mut s, &mut tx, false);
            assert!(matches!(input.try_recv(), Ok(Command::SyncInbox(1))));
            run(&mut s, "goal-id", Action::Pause);
            assert!(
                input.is_empty(),
                "a goal action cannot bypass the waiting follow-up"
            );
            assert!(crate::composer::poll_queued_input(&mut s, &mut tx));
            assert!(
                matches!(input.try_recv(), Ok(Command::Prompt(prompt)) if prompt.text == "Follow-up")
            );
            run(&mut s, "goal-id", Action::Pause);
            let Ok(Command::Goal {
                action: Action::Pause,
                settled,
                ..
            }) = input.try_recv()
            else {
                panic!("goal action must enter the session command transport");
            };
            // A new panel for the same conversation cannot dispatch until the old transport settles.
            s.status_services.goal.bind(None);
            s.status_services.goal.bind(Some(&backend));
            poll(&mut s, true);
            s.status_services.goal.changed("owned", "ses_goal", &active);
            run(&mut s, "goal-id", Action::Clear);
            assert!(input.try_recv().is_err());
            settled.try_send(Ok(())).unwrap();
            poll(&mut s, true);
            assert!(http.accept().await.header.contains("/ses_goal/goal "));
        });
    }

    #[test]
    fn unrelated_directory_plugins_changed_and_config_changes_do_not_retrigger_goal_read() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session = "ses_goal".into();
            backend.session_directory = Some("/repo/current".into());
            let attestation = {
                let backend = backend.clone();
                tokio::spawn(async move { backend.attest_server().await })
            };
            http.accept()
                .await
                .reply(
                    200,
                    json!({
                        "serverId":"fixture","apiContract":1,"capabilities":[CAPABILITY]
                    }),
                )
                .await;
            attestation.await.unwrap().unwrap();

            let mut s = crate::init();
            s.status_services.goal.bind(Some(&backend));
            s.status_services.goal.online(true);
            s.reader = Some(crate::chat::reader::Reader::open().0);
            s.reader.as_mut().unwrap().install(false);
            poll(&mut s, true);
            http.accept()
                .await
                .reply(200, json!({"status":"unavailable"}))
                .await;
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while s.status_services.goal.read.is_some() {
                    poll(&mut s, true);
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();

            // Unrelated worktree plugin updates and MCP/config updates must not re-read goal.
            s.status_services.invalidate_plugins(Some("/repo/other"));
            s.status_services.invalidate_services_config();
            poll(&mut s, true);
            http.quiet().await;

            // Matching directory plugin update does re-read goal.
            s.status_services.invalidate_plugins(Some("/repo/current"));
            poll(&mut s, true);
            assert!(http.accept().await.header.contains("/ses_goal/goal "));
        });
    }
}
