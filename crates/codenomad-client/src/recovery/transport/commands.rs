//! Interactive command and shell-receipt handlers for the recovery transport loop.
use super::super::{
    Input,
    reader::{Lane, Turn},
    receipts,
};
use super::{
    Step, TransportLoop,
    settle::{close_and_reject_queued, finish_authentication_required},
    wake::reject_attempt,
};
use crate::{
    runtime::{self, Instant},
    transport::{Command, Event, PromptOutcome, publish},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

impl TransportLoop<'_> {
    pub(super) async fn handle_command_input(&mut self, input: Input) -> Step {
        match Some(input) {
            Some(Input::Command(
                command @ (Command::Older
                | Command::Page(..)
                | Command::BackfillOlder(..)
                | Command::Anchor(_)),
            )) => {
                let lane = Lane {
                    backend: &self.backend,
                    reading: self.reading,
                    rx: &self.rx,
                    wire: &self.wire,
                    out: &self.out,
                    wake: &self.wake,
                };
                let page_turn = match command {
                    Command::Anchor(jump) => {
                        if matches!(
                            self.reader.anchor(&lane, self.opened, jump).await,
                            Turn::AuthenticationExpired
                        ) {
                            finish_authentication_required(
                                &self.pending_commands,
                                &self.rx,
                                &self.forward_done,
                                &self.out,
                                &self.wake,
                                (&self.backend, self.epoch),
                                true,
                                std::mem::take(&mut self.pending_shells),
                            )
                            .await;
                            return Step::Return(Ok(()));
                        }
                        return Step::Continue;
                    }
                    Command::BackfillOlder(signal) => {
                        self.reader.backfill_older(&lane, self.opened, signal).await
                    }
                    Command::Page(edge, signal) => {
                        self.reader
                            .page(&lane, self.opened, edge, Some(&signal))
                            .await
                    }
                    _ => {
                        self.reader
                            .page(
                                &lane,
                                self.opened,
                                crate::transport::HistoryEdge::Before,
                                None,
                            )
                            .await
                    }
                };
                let page_turn = match page_turn {
                    Ok(turn) => turn,
                    Err(err) => return Step::Return(Err(err)),
                };
                match page_turn {
                    Turn::Process => {}
                    Turn::Next => return Step::Continue,
                    Turn::Stop => {
                        self.wire.cancel();
                        close_and_reject_queued(
                            &self.pending_commands,
                            &self.rx,
                            &self.forward_done,
                            &self.out,
                            &self.wake,
                            (&self.backend.session, self.epoch),
                            std::mem::take(&mut self.pending_shells),
                        )
                        .await;
                        return Step::Return(Ok(()));
                    }
                    Turn::AuthenticationExpired => {
                        finish_authentication_required(
                            &self.pending_commands,
                            &self.rx,
                            &self.forward_done,
                            &self.out,
                            &self.wake,
                            (&self.backend, self.epoch),
                            true,
                            std::mem::take(&mut self.pending_shells),
                        )
                        .await;
                        return Step::Return(Ok(()));
                    }
                }
            }
            Some(Input::Command(Command::SyncInbox(min_epoch))) => {
                self.reader.inbox_sync_epoch = self.reader.inbox_sync_epoch.max(min_epoch);
                self.reader.schedule_inbox_sync(Duration::ZERO);
            }
            Some(Input::Command(Command::Latest)) => {
                self.stream_gap = false;
                self.reader.clear_window();
                self.reader.dirty = true;
                self.reader.unpark();
                self.reader.quiet = Instant::now();
                self.reader.inbox_published = false;
                self.reader.schedule_inbox_sync(Duration::ZERO);
                if self.connection_closed {
                    self.retry = Some(Instant::now());
                }
                publish(&self.out, &self.wake, Event::Reconnecting).await;
            }
            Some(Input::Command(Command::Slash {
                attempt,
                name,
                text,
                instructions,
            })) => match receipts::send_slash(
                &self.backend,
                &self.out,
                &self.wake,
                &self.wire,
                self.send_admission(),
                attempt,
                name,
                text,
                instructions.as_ref(),
            )
            .await
            {
                receipts::SlashReceipt::Settled { unconfirmed } => {
                    let had_flight = self.reader.has_sync_flight();
                    self.reader.invalidate_sync_flight();
                    if unconfirmed {
                        self.reader.dirty = true;
                        self.reader.quiet = Instant::now();
                    } else if had_flight && !self.reader.dirty {
                        self.reader.dirty = true;
                        self.reader.quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
                receipts::SlashReceipt::AuthenticationRequired { confirmed } => {
                    finish_authentication_required(
                        &self.pending_commands,
                        &self.rx,
                        &self.forward_done,
                        &self.out,
                        &self.wake,
                        (&self.backend, self.epoch),
                        confirmed,
                        std::mem::take(&mut self.pending_shells),
                    )
                    .await;
                    return Step::Return(Ok(()));
                }
            },
            Some(Input::Command(Command::Goal {
                action,
                instructions,
                settled,
            })) => {
                let admitted = self.send_admission();
                let result = receipts::admitted_command(
                    &self.backend,
                    Some(&instructions),
                    || !self.pending_commands.is_closed() && admitted(),
                    self.backend.session_goal_command(action),
                )
                .await;
                let auth_required = result.as_ref().is_err_and(|error| {
                    matches!(
                        error.kind,
                        crate::prompt::PromptError::AuthenticationRequired { .. }
                    )
                });
                let _ = settled.try_send(result);
                (self.wake)();
                if auth_required
                    && let Some(confirmed) =
                        super::super::authentication::check_send_authentication(
                            &self.backend,
                            &self.wire,
                            &self.out,
                        )
                        .await
                {
                    finish_authentication_required(
                        &self.pending_commands,
                        &self.rx,
                        &self.forward_done,
                        &self.out,
                        &self.wake,
                        (&self.backend, self.epoch),
                        confirmed,
                        std::mem::take(&mut self.pending_shells),
                    )
                    .await;
                    return Step::Return(Ok(()));
                }
            }
            Some(Input::Command(Command::Shell {
                attempt,
                command,
                instructions,
            })) => {
                let admitted = self.send_admission();
                if !admitted() {
                    reject_attempt(attempt, &self.out, &self.wake).await;
                    return Step::Continue;
                }
                let dispatch_epoch = self.epoch;
                let shell_backend = self.backend.clone();
                let done = self.tx.clone();
                let preparing = Arc::new(AtomicBool::new(true));
                self.pending_shells
                    .insert(attempt.clone(), preparing.clone());
                if self.shell_checks.len() >= 100
                    && let Some(old) = self
                        .shell_checks
                        .iter()
                        .find(|id| !self.pending_shells.contains_key(*id))
                        .cloned()
                {
                    self.shell_checks.remove(&old);
                }
                if self.shell_checks.len() < 100 {
                    self.shell_checks.insert(attempt.clone());
                }
                runtime::spawn(async move {
                    if let Some(settlement) = runtime::until_closed(
                        &done,
                        receipts::send_shell(
                            &shell_backend,
                            &attempt,
                            &command,
                            instructions.as_ref(),
                            admitted,
                            || preparing.swap(false, SeqCst),
                        ),
                    )
                    .await
                    {
                        let _ = done
                            .send(Input::ShellSettled(dispatch_epoch, attempt, settlement))
                            .await;
                    }
                });
            }
            Some(Input::ShellSettled(dispatch_epoch, attempt, settlement)) => {
                self.pending_shells.remove(&attempt);
                let (outcome, auth_expired) = match settlement {
                    receipts::ShellSettlement::Outcome(outcome) => (outcome, None),
                    receipts::ShellSettlement::AuthExpired { outcome, confirmed } => {
                        (outcome, Some(confirmed))
                    }
                };
                if matches!(outcome, PromptOutcome::Unconfirmed) {
                    self.shell_check_owed |= !self.reader.active_reader || self.reader.historical;
                } else {
                    self.shell_checks.remove(&attempt);
                }
                if let Some(confirmed) = auth_expired
                    && dispatch_epoch == self.epoch
                {
                    super::super::authentication::close_for_authentication(&self.wire, &self.out)
                        .await;
                    publish(
                        &self.out,
                        &self.wake,
                        Event::PromptAcknowledged {
                            attempted: attempt,
                            outcome,
                        },
                    )
                    .await;
                    finish_authentication_required(
                        &self.pending_commands,
                        &self.rx,
                        &self.forward_done,
                        &self.out,
                        &self.wake,
                        (&self.backend, self.epoch),
                        confirmed,
                        std::mem::take(&mut self.pending_shells),
                    )
                    .await;
                    return Step::Return(Ok(()));
                }
                if matches!(
                    outcome,
                    PromptOutcome::Confirmed(_) | PromptOutcome::Unconfirmed
                ) {
                    self.reader.invalidate_sync_flight();
                    self.reader.dirty = true;
                    self.reader.quiet = Instant::now();
                }
                publish(
                    &self.out,
                    &self.wake,
                    Event::PromptAcknowledged {
                        attempted: attempt,
                        outcome,
                    },
                )
                .await;
            }
            Some(Input::ShellEvidence(_, _, None)) => self.shell_check_running = false,
            Some(Input::ShellEvidence(probe_epoch, revision, Some(id))) => {
                if probe_epoch == self.epoch
                    && self.wire.history_current(revision)
                    && self.shell_checks.remove(&id)
                {
                    publish(&self.out, &self.wake, Event::ShellObserved { id }).await;
                }
            }
            Some(Input::Command(Command::Prompt(prompt))) => {
                let Some(id) = &prompt.id else {
                    return Step::Continue;
                };
                let outcome = match receipts::send_prompt(
                    &self.backend,
                    &self.out,
                    &self.wake,
                    &self.wire,
                    self.send_admission(),
                    id,
                    &prompt,
                )
                .await
                {
                    receipts::PromptReceipt::Outcome(outcome) => outcome,
                    receipts::PromptReceipt::AuthenticationRequired { confirmed } => {
                        finish_authentication_required(
                            &self.pending_commands,
                            &self.rx,
                            &self.forward_done,
                            &self.out,
                            &self.wake,
                            (&self.backend, self.epoch),
                            confirmed,
                            std::mem::take(&mut self.pending_shells),
                        )
                        .await;
                        return Step::Return(Ok(()));
                    }
                };
                if !matches!(outcome, PromptOutcome::Rejected) {
                    let had_flight = self.reader.has_sync_flight();
                    self.reader.invalidate_sync_flight();
                    if prompt.delivery == Some(crate::prompt::Delivery::Queue) || self.reader.busy {
                        self.reader.schedule_inbox_sync(Duration::from_millis(50));
                    } else {
                        self.reader.busy = true;
                        self.reader.last_repair_at = None;
                        self.reader.settlement_reads = 0;
                    }
                    if matches!(outcome, PromptOutcome::Unconfirmed) {
                        self.reader.dirty = true;
                        self.reader.quiet = Instant::now();
                    } else if had_flight && !self.reader.dirty {
                        self.reader.dirty = true;
                        self.reader.quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
                publish(
                    &self.out,
                    &self.wake,
                    Event::PromptAcknowledged {
                        attempted: id.clone(),
                        outcome,
                    },
                )
                .await;
            }
            _ => {}
        }
        Step::Proceed
    }
}
