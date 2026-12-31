//! Short queued instruction input in the workflow drawer targeting a Mission's coordinator.
use super::super::view::Scoped;
use crate::{missions::directory::Panel, platform, strings::t};
use codenomad_client::{
    Receiver, TryRecvError, Wake,
    backend::Backend,
    bounded,
    history::{Result, valid_id},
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

struct AskFlight {
    generation: u64,
    sent_text: String,
    backend: Backend,
    inbox: Receiver<Result<Acknowledgement>>,
}

pub(in crate::missions::reader) struct CoordinatorAskState {
    pub(in crate::missions::reader) input: TextEdit,
    pub(in crate::missions::reader) sending: bool,
    pub(in crate::missions::reader) sent_notice: bool,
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
            sent_notice: false,
            error: None,
            flight: None,
            generation: 0,
            auth_expired: None,
        }
    }
}

impl CoordinatorAskState {
    pub(super) fn is_composing(&self) -> bool {
        self.input.is_composing()
    }

    pub(super) fn input_mut(&mut self) -> &mut TextEdit {
        &mut self.input
    }

    pub(super) fn on_selection_change(&mut self) {
        self.sent_notice = false;
        self.error = None;
    }

    pub(super) fn reset(&mut self) {
        self.input = TextEdit::new("");
        self.sending = false;
        self.sent_notice = false;
        self.error = None;
        self.flight = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub(super) fn submit(
        &mut self,
        backend: &Backend,
        wake: &Wake,
        coordinator_session_id: &str,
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
        if trimmed.is_empty() {
            return;
        }
        let Ok(id) = message_id() else {
            self.error = Some("missions.workflow.ask.failed");
            return;
        };
        let text = match context_prefix.map(str::trim).filter(|s| !s.is_empty()) {
            Some(prefix) => format!("{prefix}\n\n{trimmed}"),
            None => trimmed.to_owned(),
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
        self.sent_notice = false;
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
            sent_text,
            backend: cmd_backend,
            inbox: rx,
        });
    }

    pub(super) fn poll(&mut self) -> (bool, bool) {
        let Some(flight) = &self.flight else {
            return (false, false);
        };
        let outcome = match flight.inbox.try_recv() {
            Ok(res) => Some(res),
            Err(TryRecvError::Closed) => None,
            Err(TryRecvError::Empty) => return (false, false),
        };
        let flight = self.flight.take().expect("flight checked");
        let active = flight.generation == self.generation;
        let mut sent_ok = false;
        match outcome {
            Some(Ok(_)) => {
                sent_ok = true;
                if active {
                    if self.input.text.trim() == flight.sent_text {
                        self.input = TextEdit::new("");
                    }
                    self.sending = false;
                    self.sent_notice = true;
                    self.error = None;
                }
            }
            Some(Err(err)) => {
                if active {
                    self.sending = false;
                    self.sent_notice = false;
                    if let Some(prompt_err) = err.downcast_ref::<PromptError>() {
                        match prompt_err {
                            PromptError::AuthenticationRequired { .. } => {
                                self.auth_expired = Some(flight.backend);
                                self.error = Some("missions.workflow.ask.failed");
                            }
                            PromptError::Unconfirmed => {
                                self.error = Some("missions.workflow.ask.uncertain");
                            }
                            PromptError::Rejected => {
                                self.error = Some("missions.workflow.ask.failed");
                            }
                        }
                    } else {
                        self.error = Some("missions.workflow.ask.failed");
                    }
                }
            }
            None => {
                if active {
                    self.sending = false;
                    self.sent_notice = false;
                    self.error = Some("missions.workflow.ask.failed");
                }
            }
        }
        (true, sent_ok)
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }
}

pub(super) fn render_ask_coordinator<S: 'static>(
    panel: &Panel,
    coordinator_session_id: &str,
    context_prefix: Option<String>,
    scoped: &Scoped<S>,
) -> Option<El> {
    if !valid_id(coordinator_session_id) || coordinator_session_id == "global" {
        return None;
    }
    let ask = &panel.reader.workflow.ask;
    let busy = ask.sending || ask.flight.is_some();
    let input_owner = scoped.clone();
    let submit_owner = scoped.clone();
    let input = form_controls::build_textarea(
        layout::hinted_textarea(&ask.input, t("missions.workflow.ask.placeholder"))
            .label(t("missions.workflow.ask.title"))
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

    let send_owner = scoped.clone();
    let coord = coordinator_session_id.to_owned();
    let can_send = !busy && !ask.input.text.trim().is_empty();
    let send_btn = Button::primary(t(if busy {
        "missions.workflow.ask.sending"
    } else {
        "direct.reply.send"
    }))
    .key("workflow-ask-send")
    .disabled(!can_send)
    .on_press_tx(move |state: &mut S, tx| {
        if let Some(panel) = send_owner.get(state) {
            panel.reader.workflow.ask.submit(
                &panel.backend,
                &panel.wake,
                &coord,
                context_prefix.as_deref(),
            );
            panel.wake();
            tx.instant();
        }
    })
    .build();

    let mut block = col()
        .key("workflow-ask-coordinator")
        .full_width()
        .separate(Space::Xs)
        .child(mtheme::reader_section_heading(t(
            "missions.workflow.ask.title",
        )))
        .child(input);
    if let Some(err_key) = ask.error {
        block = block.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("workflow-ask-error"),
        );
    } else if ask.sent_notice {
        block = block
            .child(feedback::status_note(t("missions.workflow.ask.sent")).key("workflow-ask-sent"));
    }
    Some(block.child(mtheme::action_bar().child(send_btn)))
}
