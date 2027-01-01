//! Short queued instruction, unblock, or rerun input in the workflow drawer.
use super::super::view::Scoped;
use crate::{missions::directory::Panel, platform, strings::t};
use codenomad_client::{
    Receiver, TryRecvError, Wake,
    backend::Backend,
    bounded,
    history::{Result, valid_id},
    missions::{WorkflowControlAction, WorkflowControlOutcome, WorkflowControlRequest},
    prompt::{Acknowledgement, Delivery, Prompt, PromptError, message_id},
};
use rune::{El, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space,
    button::Button,
    feedback, form_controls,
    layout::{self, Layout},
    missions::{self as mtheme, CalloutTone},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum AskMode {
    Coordinate,
    Unblock,
    Rerun {
        task_title: String,
        task_key: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum MissionDispatch {
    Running,
    PausedOpen { mission_id: String, revision: u64 },
    NoOpenPass { mission_id: String, revision: u64 },
}

enum AskFlightKind {
    Prompt(Receiver<Result<Acknowledgement>>),
    Control {
        action: WorkflowControlAction,
        inbox: Receiver<Result<WorkflowControlOutcome>>,
    },
}

struct AskFlight {
    generation: u64,
    target_mission_id: String,
    sent_text: String,
    backend: Backend,
    kind: AskFlightKind,
}

pub(in crate::missions::reader) struct CoordinatorAskState {
    pub(in crate::missions::reader) input: TextEdit,
    pub(in crate::missions::reader) sending: bool,
    pub(in crate::missions::reader) notice: Option<&'static str>,
    pub(in crate::missions::reader) error: Option<&'static str>,
    flight: Option<AskFlight>,
    generation: u64,
    auth_expired: Option<Backend>,
}

impl Default for CoordinatorAskState {
    fn default() -> Self {
        Self {
            input: TextEdit::new(""),
            sending: false,
            notice: None,
            error: None,
            flight: None,
            generation: 0,
            auth_expired: None,
        }
    }
}

fn outgoing_text(mode: &AskMode, context_prefix: Option<&str>, trimmed: &str) -> Option<String> {
    if trimmed.is_empty() {
        return match mode {
            AskMode::Rerun {
                task_title,
                task_key,
            } => Some(format!("Rerun step {task_title} ({task_key}).")),
            _ => None,
        };
    }
    Some(
        match context_prefix.map(str::trim).filter(|s| !s.is_empty()) {
            Some(prefix) => format!("{prefix}\n\n{trimmed}"),
            None => trimmed.to_owned(),
        },
    )
}

impl CoordinatorAskState {
    pub(super) fn is_composing(&self) -> bool {
        self.input.is_composing()
    }

    pub(super) fn input_mut(&mut self) -> &mut TextEdit {
        &mut self.input
    }

    pub(super) fn on_selection_change(&mut self) {
        self.notice = None;
        self.error = None;
    }

    pub(super) fn reset(&mut self) {
        self.input = TextEdit::new("");
        self.sending = false;
        self.notice = None;
        self.error = None;
        self.flight = None;
        self.generation = self.generation.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn submit(
        &mut self,
        backend: &Backend,
        wake: &Wake,
        target_mission_id: &str,
        coordinator_session_id: &str,
        mode: &AskMode,
        context_prefix: Option<&str>,
    ) {
        if self.sending
            || self.flight.is_some()
            || !valid_id(coordinator_session_id)
            || coordinator_session_id == "global"
        {
            return;
        }
        let trimmed = self.input.text.trim();
        let Some(text) = outgoing_text(mode, context_prefix, trimmed) else {
            return;
        };
        let Ok(id) = message_id() else {
            self.error = Some("missions.workflow.ask.failed");
            return;
        };
        let mut session_backend = backend.clone();
        session_backend.session = coordinator_session_id.to_owned();
        // Omit any unrelated active chat directory when targeting a Mission coordinator.
        session_backend.session_directory = None;
        let prompt = Prompt {
            id: Some(id),
            text,
            delivery: Some(Delivery::Queue),
            ..Prompt::default()
        };
        self.sending = true;
        self.notice = None;
        self.error = None;
        let sent_text = trimmed.to_owned();
        let generation = self.generation;
        let cmd_backend = session_backend.clone();
        let wake = wake.clone();
        let (tx, rx) = bounded(1);
        platform::spawn(async move {
            let result = session_backend.prompt(&prompt).await;
            let _ = tx.try_send(result);
            wake();
        });
        self.flight = Some(AskFlight {
            generation,
            target_mission_id: target_mission_id.to_owned(),
            sent_text,
            backend: cmd_backend,
            kind: AskFlightKind::Prompt(rx),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn submit_control(
        &mut self,
        backend: &Backend,
        wake: &Wake,
        mission_id: &str,
        expected_revision: u64,
        action: WorkflowControlAction,
        mode: &AskMode,
        context_prefix: Option<&str>,
    ) {
        if self.sending || self.flight.is_some() || !valid_id(mission_id) {
            return;
        }
        let trimmed = self.input.text.trim();
        let Some(message) = outgoing_text(mode, context_prefix, trimmed) else {
            return;
        };
        let req = WorkflowControlRequest {
            action,
            expected_revision,
            message,
        };
        if req.validate().is_err() {
            self.error = Some("missions.workflow.ask.failed");
            return;
        }
        self.sending = true;
        self.notice = None;
        self.error = None;
        let sent_text = trimmed.to_owned();
        let generation = self.generation;
        let cmd_backend = backend.clone();
        let target_id = mission_id.to_owned();
        let spawn_id = target_id.clone();
        let wake = wake.clone();
        let (tx, rx) = bounded(1);
        platform::spawn(async move {
            let result = cmd_backend
                .control_mission_with_message(&spawn_id, &req)
                .await;
            let _ = tx.try_send(result);
            wake();
        });
        self.flight = Some(AskFlight {
            generation,
            target_mission_id: target_id,
            sent_text,
            backend: backend.clone(),
            kind: AskFlightKind::Control { action, inbox: rx },
        });
    }

    pub(super) fn poll(&mut self) -> (bool, Option<String>) {
        let Some(flight) = &self.flight else {
            return (false, None);
        };
        enum Ready {
            Prompt(Option<Result<Acknowledgement>>),
            Control(
                WorkflowControlAction,
                Option<Result<WorkflowControlOutcome>>,
            ),
        }
        let ready = match &flight.kind {
            AskFlightKind::Prompt(rx) => match rx.try_recv() {
                Ok(res) => Ready::Prompt(Some(res)),
                Err(TryRecvError::Closed) => Ready::Prompt(None),
                Err(TryRecvError::Empty) => return (false, None),
            },
            AskFlightKind::Control { action, inbox } => match inbox.try_recv() {
                Ok(res) => Ready::Control(*action, Some(res)),
                Err(TryRecvError::Closed) => Ready::Control(*action, None),
                Err(TryRecvError::Empty) => return (false, None),
            },
        };
        let flight = self.flight.take().expect("flight checked");
        let active = flight.generation == self.generation;
        let mut refresh_target = None;
        match ready {
            Ready::Prompt(Some(Ok(_))) => {
                refresh_target = Some(flight.target_mission_id);
                if active {
                    if self.input.text.trim() == flight.sent_text {
                        self.input = TextEdit::new("");
                    }
                    self.sending = false;
                    self.notice = Some("missions.workflow.ask.sent");
                    self.error = None;
                }
            }
            Ready::Prompt(Some(Err(err))) => {
                let auth = matches!(
                    err.downcast_ref::<PromptError>(),
                    Some(PromptError::AuthenticationRequired { .. })
                );
                if auth {
                    self.auth_expired = Some(flight.backend);
                }
                if active {
                    self.sending = false;
                    self.notice = None;
                    self.error = Some(match err.downcast_ref::<PromptError>() {
                        Some(PromptError::Unconfirmed) => "missions.workflow.ask.uncertain",
                        _ => "missions.workflow.ask.failed",
                    });
                }
            }
            Ready::Prompt(None) => {
                if active {
                    self.sending = false;
                    self.notice = None;
                    self.error = Some("missions.workflow.ask.failed");
                }
            }
            Ready::Control(action, Some(Ok(outcome))) => match outcome {
                WorkflowControlOutcome::Applied { .. } => {
                    refresh_target = Some(flight.target_mission_id);
                    if active {
                        if self.input.text.trim() == flight.sent_text {
                            self.input = TextEdit::new("");
                        }
                        self.sending = false;
                        self.notice = Some(match action {
                            WorkflowControlAction::Resume => "missions.workflow.ask.resumed",
                            WorkflowControlAction::Start => "missions.workflow.ask.started",
                        });
                        self.error = None;
                    }
                }
                WorkflowControlOutcome::RevisionConflict => {
                    refresh_target = Some(flight.target_mission_id);
                    if active {
                        self.sending = false;
                        self.notice = None;
                        self.error = Some("missions.workflow.editStep.conflict");
                    }
                }
                WorkflowControlOutcome::AuthExpired => {
                    self.auth_expired = Some(flight.backend);
                    if active {
                        self.sending = false;
                        self.notice = None;
                        self.error = Some("missions.workflow.ask.failed");
                    }
                }
                WorkflowControlOutcome::Uncertain => {
                    if active {
                        self.sending = false;
                        self.notice = None;
                        self.error = Some("missions.workflow.ask.uncertain");
                    }
                }
                WorkflowControlOutcome::Invalid { .. }
                | WorkflowControlOutcome::MissionNotFound
                | WorkflowControlOutcome::Forbidden => {
                    if active {
                        self.sending = false;
                        self.notice = None;
                        self.error = Some("missions.workflow.ask.failed");
                    }
                }
            },
            Ready::Control(_, Some(Err(_)) | None) => {
                if active {
                    self.sending = false;
                    self.notice = None;
                    self.error = Some("missions.workflow.ask.failed");
                }
            }
        }
        (true, refresh_target)
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }
}

pub(super) fn render_ask_coordinator<S: 'static>(
    panel: &Panel,
    mission_id: &str,
    coordinator_session_id: &str,
    context_prefix: Option<String>,
    mode: AskMode,
    dispatch: MissionDispatch,
    scoped: &Scoped<S>,
) -> Option<El> {
    let has_coord = valid_id(coordinator_session_id) && coordinator_session_id != "global";
    if !has_coord && matches!(dispatch, MissionDispatch::Running) {
        return None;
    }
    let ask = &panel.reader.workflow.ask;
    let busy = ask.sending || ask.flight.is_some();
    let (title_key, placeholder_key) = match &mode {
        AskMode::Coordinate => (
            "missions.workflow.ask.title",
            "missions.workflow.ask.placeholder",
        ),
        AskMode::Unblock => (
            "missions.workflow.reply.title",
            "missions.workflow.reply.placeholder",
        ),
        AskMode::Rerun { .. } => (
            "missions.workflow.rerun.title",
            "missions.workflow.rerun.placeholder",
        ),
    };
    let input_owner = scoped.clone();
    let submit_owner = scoped.clone();
    let input = form_controls::build_textarea(
        layout::hinted_textarea(&ask.input, t(placeholder_key))
            .label(t(title_key))
            .disabled(busy)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = input_owner.get_with_fallback(state);
                panel
                    .map(|p| p.reader.workflow.ask.input_mut())
                    .unwrap_or(fallback)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = submit_owner.get(state) {
                    panel.reader.workflow.ask.input_mut().insert("\n");
                }
            }),
    )
    .key("workflow-ask-input");

    let can_send =
        !busy && (!ask.input.text.trim().is_empty() || matches!(mode, AskMode::Rerun { .. }));
    let mut actions = mtheme::action_bar();
    let make_send_btn = |primary: bool| {
        let send_owner = scoped.clone();
        let target_mid = mission_id.to_owned();
        let coord = coordinator_session_id.to_owned();
        let send_mode = mode.clone();
        let send_prefix = context_prefix.clone();
        let label = t(if busy {
            "missions.workflow.ask.sending"
        } else if primary && matches!(mode, AskMode::Rerun { .. }) {
            "missions.workflow.rerun.action"
        } else {
            "direct.reply.send"
        });
        let btn = if primary {
            Button::primary(label)
        } else {
            Button::secondary(label)
        };
        btn.key("workflow-ask-send")
            .disabled(!can_send)
            .on_press_tx(move |state: &mut S, tx| {
                if let Some(panel) = send_owner.get(state) {
                    panel.reader.workflow.ask.submit(
                        &panel.backend,
                        &panel.wake,
                        &target_mid,
                        &coord,
                        &send_mode,
                        send_prefix.as_deref(),
                    );
                    panel.wake();
                    tx.instant();
                }
            })
            .build()
    };
    match dispatch {
        MissionDispatch::Running => {
            actions = actions.child(make_send_btn(true));
        }
        MissionDispatch::PausedOpen {
            mission_id: ctrl_mid,
            revision,
        } => {
            let ctrl_owner = scoped.clone();
            let ctrl_mode = mode.clone();
            let ctrl_prefix = context_prefix.clone();
            let label = t(if busy {
                "missions.workflow.ask.sending"
            } else {
                match mode {
                    AskMode::Unblock => "missions.workflow.reply.unblockAndResume",
                    AskMode::Rerun { .. } => "missions.workflow.rerun.andResume",
                    AskMode::Coordinate => "missions.workflow.action.sendAndResume",
                }
            });
            actions = actions.child(
                Button::primary(label)
                    .key("workflow-ask-control")
                    .disabled(!can_send)
                    .on_press_tx(move |state: &mut S, tx| {
                        if let Some(panel) = ctrl_owner.get(state) {
                            panel.reader.workflow.ask.submit_control(
                                &panel.backend,
                                &panel.wake,
                                &ctrl_mid,
                                revision,
                                WorkflowControlAction::Resume,
                                &ctrl_mode,
                                ctrl_prefix.as_deref(),
                            );
                            panel.wake();
                            tx.instant();
                        }
                    })
                    .build(),
            );
            if has_coord {
                actions = actions.child(make_send_btn(false));
            }
        }
        MissionDispatch::NoOpenPass {
            mission_id: ctrl_mid,
            revision,
        } => {
            let ctrl_owner = scoped.clone();
            let ctrl_mode = mode.clone();
            let ctrl_prefix = context_prefix.clone();
            let label = t(if busy {
                "missions.workflow.ask.sending"
            } else {
                match mode {
                    AskMode::Rerun { .. } => "missions.workflow.rerun.andStart",
                    AskMode::Unblock | AskMode::Coordinate => {
                        "missions.workflow.action.sendAndStart"
                    }
                }
            });
            actions = actions.child(
                Button::primary(label)
                    .key("workflow-ask-control")
                    .disabled(!can_send)
                    .on_press_tx(move |state: &mut S, tx| {
                        if let Some(panel) = ctrl_owner.get(state) {
                            panel.reader.workflow.ask.submit_control(
                                &panel.backend,
                                &panel.wake,
                                &ctrl_mid,
                                revision,
                                WorkflowControlAction::Start,
                                &ctrl_mode,
                                ctrl_prefix.as_deref(),
                            );
                            panel.wake();
                            tx.instant();
                        }
                    })
                    .build(),
            );
        }
    }

    let mut block = col()
        .key("workflow-ask-coordinator")
        .full_width()
        .separate(Space::Xs)
        .child(mtheme::reader_section_heading(t(title_key)))
        .child(input);
    if let Some(err_key) = ask.error {
        block = block.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("workflow-ask-error"),
        );
    } else if let Some(notice_key) = ask.notice {
        block = block.child(feedback::status_note(t(notice_key)).key("workflow-ask-sent"));
    }
    Some(block.child(actions))
}
