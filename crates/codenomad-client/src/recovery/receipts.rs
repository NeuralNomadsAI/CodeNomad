//! One dispatch attempt and its correlated receipt.
use super::authentication::rejected_by_authentication;
#[cfg(test)]
use crate::prompt::Prompt;
use crate::{
    Sender, Wake,
    backend::Backend,
    prompt::PromptError,
    prompt_shell::ShellError,
    runtime, stream,
    transport::{Event, PromptOutcome, publish},
};

#[derive(Debug)]
pub enum ShellSettlement {
    Outcome(PromptOutcome),
    AuthExpired { outcome: PromptOutcome },
}

pub(crate) enum SlashReceipt {
    Settled,
    AuthenticationRequired { confirmed: bool },
}

pub(crate) enum PromptReceipt {
    Outcome(PromptOutcome),
    AuthenticationRequired { confirmed: bool },
}

pub(super) async fn admitted_command<E: From<PromptError>>(
    backend: &Backend,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
    admitted: impl Fn() -> bool,
    dispatch: impl Future<Output = Result<(), E>>,
) -> Result<(), E> {
    if !admitted() {
        return Err(PromptError::Rejected.into());
    }
    if let Some(instructions) = instructions {
        backend.sync_session_instructions(instructions).await?;
    }
    if !admitted() {
        return Err(PromptError::Rejected.into());
    }
    dispatch.await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn slash(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    wire: &stream::State,
    admitted: bool,
    attempt: String,
    name: String,
    text: String,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
) -> SlashReceipt {
    let result = admitted_command(
        backend,
        instructions,
        || admitted,
        backend.prompt_command(&name, &text),
    )
    .await;
    let outcome = match result {
        Ok(()) => PromptOutcome::Confirmed(attempt.clone()),
        Err(PromptError::Rejected) => PromptOutcome::Rejected,
        Err(PromptError::Unconfirmed) => PromptOutcome::Unconfirmed,
        Err(PromptError::AuthenticationRequired { before_dispatch }) => {
            if let Some(confirmed) =
                rejected_by_authentication(backend, &attempt, before_dispatch, out, wake, wire)
                    .await
            {
                return SlashReceipt::AuthenticationRequired { confirmed };
            }
            if before_dispatch {
                PromptOutcome::Rejected
            } else {
                // Without the pre-dispatch marker, a 401 may come from a detached write or upstream after dispatch.
                PromptOutcome::Unconfirmed
            }
        }
    };
    publish(
        out,
        wake,
        Event::PromptAcknowledged {
            attempted: attempt,
            outcome,
        },
    )
    .await;
    SlashReceipt::Settled
}

pub(crate) async fn shell(
    backend: &Backend,
    attempt: &str,
    command: &str,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
) -> ShellSettlement {
    if let Some(instructions) = instructions
        && let Err(error) = backend.sync_session_instructions(instructions).await
    {
        return match error {
            crate::prompt::PromptError::AuthenticationRequired { .. } => {
                if matches!(backend.authentication_status().await, Ok(false)) {
                    ShellSettlement::AuthExpired {
                        outcome: PromptOutcome::Rejected,
                    }
                } else {
                    ShellSettlement::Outcome(PromptOutcome::Rejected)
                }
            }
            crate::prompt::PromptError::Rejected | crate::prompt::PromptError::Unconfirmed => {
                ShellSettlement::Outcome(PromptOutcome::Rejected)
            }
        };
    }
    match backend.prompt_shell(attempt, command).await {
        Ok(()) => ShellSettlement::Outcome(PromptOutcome::Confirmed(attempt.into())),
        Err(ShellError::Rejected) => ShellSettlement::Outcome(PromptOutcome::Rejected),
        Err(ShellError::Unconfirmed) => ShellSettlement::Outcome(PromptOutcome::Unconfirmed),
        Err(ShellError::PreDispatchAuthenticationRequired) => {
            if matches!(backend.authentication_status().await, Ok(false)) {
                ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Rejected,
                }
            } else {
                ShellSettlement::Outcome(PromptOutcome::Rejected)
            }
        }
        Err(ShellError::UnconfirmedAuthenticationRequired) => {
            if matches!(backend.authentication_status().await, Ok(false)) {
                ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Unconfirmed,
                }
            } else {
                ShellSettlement::Outcome(PromptOutcome::Unconfirmed)
            }
        }
    }
}

pub(super) fn observe_shells(
    backend: Backend,
    done: Sender<super::Input>,
    wire: std::sync::Arc<stream::State>,
    epoch: u64,
    revision: u64,
    attempts: Vec<String>,
) {
    runtime::spawn(async move {
        let fence = backend.history_fence();
        for id in attempts {
            if !wire.history_current(revision) || !fence.is_current() {
                break;
            }
            let target = serde_json::json!({"kind":"around","messageID":id});
            let read = futures_lite::future::or(
                async { Some(backend.read_window(target).await) },
                async {
                    wire.wait_stopped().await;
                    None
                },
            );
            let page = runtime::until_closed(&done, read).await.flatten();
            if done.is_closed() || !fence.is_current() || !wire.history_current(revision) {
                break;
            }
            if let Some(Ok((page, _))) = page
                && page
                    .rows
                    .iter()
                    .any(|row| row.role == "shell" && row.id == id)
                && done
                    .send(super::Input::ShellEvidence(epoch, revision, Some(id)))
                    .await
                    .is_err()
            {
                return;
            }
        }
        let _ = done
            .send(super::Input::ShellEvidence(epoch, revision, None))
            .await;
    });
}

#[cfg(test)]
pub(crate) async fn prompt(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    wire: &stream::State,
    admitted: bool,
    id: &str,
    prompt: &Prompt,
) -> PromptReceipt {
    if !admitted {
        return PromptReceipt::Outcome(PromptOutcome::Rejected);
    }
    let Ok(body) = crate::prompt::encode(prompt) else {
        return PromptReceipt::Outcome(PromptOutcome::Rejected);
    };
    prompt_encoded(
        backend,
        out,
        wake,
        wire,
        id,
        body,
        prompt.instructions.as_ref(),
    )
    .await
}

pub(super) async fn prompt_encoded(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    wire: &stream::State,
    id: &str,
    body: Vec<u8>,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
) -> PromptReceipt {
    if let Some(instructions) = instructions
        && let Err(error) = backend.sync_session_instructions(instructions).await
    {
        return match error {
            crate::prompt::PromptError::AuthenticationRequired { before_dispatch } => {
                if let Some(confirmed) =
                    rejected_by_authentication(backend, id, before_dispatch, out, wake, wire).await
                {
                    return PromptReceipt::AuthenticationRequired { confirmed };
                }
                PromptReceipt::Outcome(PromptOutcome::Rejected)
            }
            crate::prompt::PromptError::Rejected | crate::prompt::PromptError::Unconfirmed => {
                PromptReceipt::Outcome(PromptOutcome::Rejected)
            }
        };
    }
    if out.is_closed()
        || wire.placement_closed()
        || wire.auth_expired.load(std::sync::atomic::Ordering::SeqCst)
    {
        return PromptReceipt::Outcome(PromptOutcome::Rejected);
    }
    let outcome = match backend.send_encoded_prompt(Some(id), body).await {
        Ok(ack) if ack.id == id => PromptOutcome::Confirmed(ack.id),
        Ok(_) => PromptOutcome::Unconfirmed,
        Err(error)
            if matches!(
                error.downcast_ref::<crate::prompt::PromptError>(),
                Some(crate::prompt::PromptError::AuthenticationRequired { .. })
            ) =>
        {
            let before_dispatch = matches!(
                error.downcast_ref::<crate::prompt::PromptError>(),
                Some(crate::prompt::PromptError::AuthenticationRequired {
                    before_dispatch: true
                })
            );
            if let Some(confirmed) =
                rejected_by_authentication(backend, id, before_dispatch, out, wake, wire).await
            {
                return PromptReceipt::AuthenticationRequired { confirmed };
            }
            if before_dispatch {
                PromptOutcome::Rejected
            } else {
                // Without the pre-dispatch marker, a 401 may come from a detached write or upstream after dispatch.
                PromptOutcome::Unconfirmed
            }
        }
        Err(error)
            if error.downcast_ref() == Some(&crate::prompt::PromptError::Rejected)
                || error.is::<crate::prompt::EncodeError>() =>
        {
            PromptOutcome::Rejected
        }
        Err(_) => PromptOutcome::Unconfirmed,
    };
    PromptReceipt::Outcome(outcome)
}
