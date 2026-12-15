//! One dispatch attempt and its correlated receipt.
use super::authentication::{probe_send_authentication, rejected_by_authentication};
use crate::{
    Sender, Wake,
    backend::Backend,
    prompt::{Prompt, PromptError},
    prompt_shell::ShellError,
    runtime, stream,
    transport::{Event, PromptOutcome, publish},
};

#[derive(Debug)]
pub enum ShellSettlement {
    Outcome(PromptOutcome),
    AuthExpired {
        outcome: PromptOutcome,
        confirmed: bool,
    },
}

impl ShellSettlement {
    pub(super) fn outcome(&self) -> &PromptOutcome {
        match self {
            Self::Outcome(outcome) | Self::AuthExpired { outcome, .. } => outcome,
        }
    }
}

pub(crate) enum SlashReceipt {
    Settled { unconfirmed: bool },
    AuthenticationRequired { confirmed: bool },
}

pub(crate) enum PromptReceipt {
    Outcome(PromptOutcome),
    AuthenticationRequired { confirmed: bool },
}

async fn prepare_send(
    backend: &Backend,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
    admitted: impl Fn() -> bool,
) -> Result<(), PromptError> {
    if !admitted() {
        return Err(PromptError::Rejected);
    }
    if let Some(instructions) = instructions {
        backend
            .sync_admitted_instructions(instructions, &admitted)
            .await?;
        if !admitted() {
            return Err(PromptError::Rejected);
        }
    }
    Ok(())
}

pub(super) async fn admitted_command<T, E: From<PromptError>>(
    backend: &Backend,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
    admitted: impl Fn() -> bool,
    dispatch: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    prepare_send(backend, instructions, admitted).await?;
    dispatch.await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn send_slash(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    wire: &stream::State,
    admitted: impl Fn() -> bool,
    attempt: String,
    name: String,
    text: String,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
) -> SlashReceipt {
    let result = admitted_command(
        backend,
        instructions,
        admitted,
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
    let unconfirmed = matches!(outcome, PromptOutcome::Unconfirmed);
    publish(
        out,
        wake,
        Event::PromptAcknowledged {
            attempted: attempt,
            outcome,
        },
    )
    .await;
    SlashReceipt::Settled { unconfirmed }
}

pub(super) async fn send_shell(
    backend: &Backend,
    attempt: &str,
    command: &str,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
    admitted: impl Fn() -> bool,
    begin_post: impl FnOnce() -> bool,
) -> ShellSettlement {
    let result = match prepare_send(backend, instructions, admitted).await {
        Ok(()) if begin_post() => backend.prompt_shell(attempt, command).await,
        Ok(()) => Err(ShellError::Rejected),
        Err(PromptError::AuthenticationRequired { .. }) => {
            Err(ShellError::PreDispatchAuthenticationRequired)
        }
        Err(_) => Err(ShellError::Rejected),
    };
    match result {
        Ok(()) => ShellSettlement::Outcome(PromptOutcome::Confirmed(attempt.into())),
        Err(ShellError::Rejected) => ShellSettlement::Outcome(PromptOutcome::Rejected),
        Err(ShellError::Unconfirmed) => ShellSettlement::Outcome(PromptOutcome::Unconfirmed),
        Err(ShellError::PreDispatchAuthenticationRequired) => {
            match probe_send_authentication(backend).await {
                Some(confirmed) => ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Rejected,
                    confirmed,
                },
                None => ShellSettlement::Outcome(PromptOutcome::Rejected),
            }
        }
        Err(ShellError::UnconfirmedAuthenticationRequired) => {
            match probe_send_authentication(backend).await {
                Some(confirmed) => ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Unconfirmed,
                    confirmed,
                },
                None => ShellSettlement::Outcome(PromptOutcome::Unconfirmed),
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

pub(super) async fn send_prompt(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    wire: &stream::State,
    admitted: impl Fn() -> bool,
    id: &str,
    prompt: &Prompt,
) -> PromptReceipt {
    if !admitted() {
        eprintln!("Prompt refused locally: conversation transport admission revoked");
        return PromptReceipt::Outcome(PromptOutcome::Rejected);
    }
    let Ok(body) = crate::prompt::encode(prompt) else {
        eprintln!("Prompt refused locally: request encoding failed");
        return PromptReceipt::Outcome(PromptOutcome::Rejected);
    };
    let result = admitted_command(
        backend,
        prompt.instructions.as_ref(),
        admitted,
        backend.send_encoded_prompt(Some(id), body),
    )
    .await;
    let outcome = match result {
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
    send_prompt(backend, out, wake, wire, || admitted, id, prompt).await
}

#[cfg(test)]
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
    send_slash(
        backend,
        out,
        wake,
        wire,
        || admitted,
        attempt,
        name,
        text,
        instructions,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn shell(
    backend: &Backend,
    attempt: &str,
    command: &str,
    instructions: Option<&crate::session_instructions::SessionInstructions>,
) -> ShellSettlement {
    send_shell(backend, attempt, command, instructions, || true, || true).await
}
