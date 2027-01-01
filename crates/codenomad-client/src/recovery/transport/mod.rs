//! Serialized command and SSE transport, epoch ownership and reconnect scheduling.
mod commands;
mod native_events;
mod settle;
mod stream_events;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod wake;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) use settle::{MAX_RX_BURST_BEFORE_INBOX, next_input};
pub(super) use settle::{Selected, select_input};

use settle::{
    PendingShells, close_and_reject_queued, finish_authentication_required,
    settle_departing_transport, settle_on_close,
};
use wake::{WakeCoalescer, reject_command};

use super::{
    Input, ReadingLane,
    reader::{InboxReply, Lane, Reader, SyncReply, Turn},
    receipts,
};
use crate::{
    Receiver, Sender,
    backend::Backend,
    history,
    runtime::{self, Instant},
    stream,
    transport::{Command, Event, PromptOutcome, publish},
};
use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

enum Step {
    Proceed,
    Continue,
    Break,
    Return(history::Result<()>),
}

struct TransportLoop<'a> {
    backend: Backend,
    out: Sender<Event>,
    pending_commands: Receiver<Command>,
    wake: crate::Wake,
    reading: Option<&'a ReadingLane>,
    placement: Option<crate::backend::HistoryFence>,
    tx: Sender<Input>,
    rx: Receiver<Input>,
    forward_done: Receiver<()>,
    epoch: u64,
    wire: Arc<stream::State>,
    opened: bool,
    ever_opened: bool,
    stream_gap: bool,
    upstream_gap: bool,
    connection_lost: bool,
    connection_closed: bool,
    retry: Option<Instant>,
    attempts: u32,
    reader: Reader,
    inbox_tx: Sender<InboxReply>,
    inbox_rx: Receiver<InboxReply>,
    sync_tx: Sender<SyncReply>,
    sync_rx: Receiver<SyncReply>,
    rx_burst: u8,
    pending_shells: PendingShells,
    shell_checks: BTreeSet<String>,
    shell_check_running: bool,
    shell_check_owed: bool,
    wake_coalescer: WakeCoalescer,
}

impl<'a> TransportLoop<'a> {
    async fn finish_turn(&mut self, turn: &Turn) -> Option<history::Result<()>> {
        match turn {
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
                Some(Ok(()))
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
                Some(Ok(()))
            }
            Turn::Process | Turn::Next => None,
        }
    }

    async fn handle_cold_placement_changed(
        &mut self,
        error: history::Error,
    ) -> history::Result<()> {
        self.wire.close_placement();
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
        publish(
            &self.out,
            &self.wake,
            Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                workspace_id: self.backend.workspace.clone(),
                session_id: self.backend.session.clone(),
            }),
        )
        .await;
        Err(error)
    }

    fn send_admission(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let bound = self.reading.is_some() || !self.reader.historical && self.ever_opened;
        let revoked = self.reading.map(|lane| lane.revoked.clone());
        let client = self.backend.client.clone();
        let wire = self.wire.clone();
        let out = self.out.clone();
        move || {
            bound
                && !out.is_closed()
                && !client.server_identity_mismatch()
                && !wire.placement_closed()
                && !wire.auth_expired.load(SeqCst)
                && !revoked.as_ref().is_some_and(|flag| flag.load(SeqCst))
        }
    }

    async fn handle_input(&mut self, input: Option<Input>) -> Step {
        match input {
            Some(Input::Workspace(e, event)) if e == self.epoch => {
                let stopped = matches!(event, crate::transport::WorkspaceEvent::Stopped { .. });
                if !publish(&self.out, &self.wake, Event::Workspace(event)).await {
                    self.wire.cancel();
                    return Step::Return(Ok(()));
                }
                if stopped {
                    return Step::Break;
                }
            }
            Some(Input::Command(Command::Close)) => {
                self.reader.invalidate_sync_flight();
                self.pending_commands.close();
                if !self.shell_check_running && !self.pending_shells.is_empty() {
                    self.shell_check_running = true;
                    receipts::observe_shells(
                        self.backend.clone(),
                        self.tx.clone(),
                        self.wire.clone(),
                        self.epoch,
                        self.wire.history_revision.load(SeqCst),
                        self.pending_shells.keys().cloned().collect(),
                    );
                }
                let closed = self.out.clone();
                let drain = async {
                    // Shell rows may appear after the immediate read. Keep their source alive
                    // until the in-flight POSTs and their last exact-ID reads have drained.
                    while self.shell_check_running || !self.pending_shells.is_empty() {
                        let Ok(input) = self.rx.recv().await else {
                            break;
                        };
                        match input {
                            Input::ShellEvidence(_, _, None) => self.shell_check_running = false,
                            Input::ShellEvidence(probe_epoch, revision, Some(id)) => {
                                if probe_epoch == self.epoch && self.wire.history_current(revision)
                                {
                                    self.shell_checks.remove(&id);
                                    publish(&self.out, &self.wake, Event::ShellObserved { id })
                                        .await;
                                }
                            }
                            Input::Native(e, _, _, ref native)
                                if e == self.epoch
                                    && native["data"]["sessionID"] == self.backend.session
                                    && matches!(
                                        native["type"].as_str(),
                                        Some("session.shell.started" | "session.shell.ended")
                                    ) =>
                            {
                                self.shell_check_owed = !self.shell_checks.is_empty();
                            }
                            input => {
                                if let Input::ShellSettled(_, id, settlement) = &input {
                                    if matches!(settlement.outcome(), PromptOutcome::Unconfirmed) {
                                        self.shell_check_owed |= self.shell_checks.contains(id);
                                    } else {
                                        self.shell_checks.remove(id);
                                    }
                                }
                                settle_on_close(
                                    input,
                                    &self.out,
                                    &self.wake,
                                    (&self.backend.session, self.epoch),
                                    &mut self.pending_shells,
                                )
                                .await;
                            }
                        }
                        if self.shell_check_owed
                            && !self.shell_check_running
                            && !self.shell_checks.is_empty()
                        {
                            self.shell_check_owed = false;
                            self.shell_check_running = true;
                            receipts::observe_shells(
                                self.backend.clone(),
                                self.tx.clone(),
                                self.wire.clone(),
                                self.epoch,
                                self.wire.history_revision.load(SeqCst),
                                self.shell_checks.iter().cloned().collect(),
                            );
                        }
                    }
                    self.wire.cancel();
                    let departing_wire = self.wire.clone();
                    let departing_forward = self.forward_done.clone();
                    settle_departing_transport(
                        &self.rx,
                        async move {
                            departing_wire.wait_stopped().await;
                            let _ = departing_forward.recv().await;
                        },
                        std::mem::take(&mut self.pending_shells),
                        &self.out,
                        &self.wake,
                        (&self.backend.session, self.epoch),
                    )
                    .await;
                    while let Ok(command) = self.pending_commands.try_recv() {
                        reject_command(command, &self.out, &self.wake).await;
                    }
                };
                let _ = runtime::timeout(
                    Duration::from_secs(120),
                    futures_lite::future::or(drain, closed.closed()),
                )
                .await;
                self.wire.cancel();
                return Step::Return(Ok(()));
            }
            Some(Input::Opened(e)) if e == self.epoch => {
                if self
                    .placement
                    .take()
                    .is_some_and(|fence| !fence.placement_current())
                    && !self.wire.workspace_stopped()
                {
                    self.wire.close_placement();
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
                    publish(
                        &self.out,
                        &self.wake,
                        Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                            workspace_id: self.backend.workspace.clone(),
                            session_id: self.backend.session.clone(),
                        }),
                    )
                    .await;
                    return Step::Return(Err("session scope changed".into()));
                }
                self.opened = true;
                self.reader.stream_opened(
                    !self.ever_opened
                        && self.backend.client.supports("history-prefetch")
                        && self.reader.initial,
                );
                self.ever_opened = true;
                publish(&self.out, &self.wake, Event::AgentHint(true)).await;
            }
            Some(Input::Closed(e)) if e == self.epoch => {
                // Overflow can lose the final workspace.stopped after its definitive status.
                if self.wire.workspace_stopped() {
                    return Step::Break;
                }
                self.reader.initial_window = None;
                ReadingLane::invalidate_connection(self.reading);
                self.backend.forget_history_unreadable();
                self.stream_gap = self.opened && self.attempts == 0;
                self.opened = false;
                self.connection_closed = true;
                self.connection_lost = true;
                self.reader.dirty = true;
                self.reader.invalidate_sync_flight();
                self.reader.invalidate_inbox_flight();
                self.reader.inbox_published = false;
                publish(&self.out, &self.wake, Event::ConnectionLost).await;
                self.attempts = self.attempts.saturating_add(1);
                self.retry = Some(
                    Instant::now() + Duration::from_millis(250 * (1u64 << self.attempts.min(4))),
                );
                if !self.stream_gap {
                    if self.attempts <= 6 {
                        publish(&self.out, &self.wake, Event::Reconnecting).await;
                    } else if self.attempts == 7 && self.reading.is_none() && !self.ever_opened {
                        // Only fail an unestablished direct transport; once established, SSE outages
                        // must not revoke HTTP send authority.
                        publish(&self.out, &self.wake, Event::Failed(false)).await;
                    }
                }
            }
            Some(Input::AuthenticationRequired(e)) if e == self.epoch => {
                self.reader.invalidate_sync_flight();
                finish_authentication_required(
                    &self.pending_commands,
                    &self.rx,
                    &self.forward_done,
                    &self.out,
                    &self.wake,
                    (&self.backend, self.epoch),
                    false,
                    std::mem::take(&mut self.pending_shells),
                )
                .await;
                return Step::Return(Ok(()));
            }
            Some(Input::Unavailable(e, mark)) if e == self.epoch => {
                self.reader.initial_window = None;
                self.upstream_gap = true;
                self.connection_lost = true;
                // Upstream SSE unavailability over an open backend SSE stream is always a stream gap,
                // never a revocation of HTTP send authority. Always publish ConnectionLost so detached
                // history also reflects stream_offline for pagination buttons.
                self.stream_gap = self.opened;
                ReadingLane::invalidate_connection(self.reading);
                self.backend.forget_history_unreadable();
                self.reader.dirty = true;
                self.reader.invalidate_sync_flight();
                self.reader.invalidate_inbox_flight();
                self.reader.inbox_published = false;
                publish(
                    &self.out,
                    &self.wake,
                    Event::Workspace(crate::transport::WorkspaceEvent::NativeStreamStatus {
                        workspace_id: self.backend.workspace.clone(),
                        connected: false,
                    }),
                )
                .await;
                publish(
                    &self.out,
                    &self.wake,
                    if self.stream_gap || self.reading.is_some() || self.reader.historical {
                        Event::ConnectionLost
                    } else {
                        Event::Reconnecting
                    },
                )
                .await;
                self.wire.inbox.advance_applied(mark);
            }
            Some(Input::Available(e, v, mark)) if e == self.epoch => {
                let recovered_upstream = std::mem::take(&mut self.upstream_gap);
                publish(
                    &self.out,
                    &self.wake,
                    Event::Workspace(crate::transport::WorkspaceEvent::NativeStreamStatus {
                        workspace_id: self.backend.workspace.clone(),
                        connected: true,
                    }),
                )
                .await;
                if self.reading.is_some() {
                    publish(&self.out, &self.wake, Event::UpstreamReady).await;
                    if recovered_upstream || !self.backend.client.supports("history-prefetch") {
                        publish(&self.out, &self.wake, Event::AgentHint(true)).await;
                    }
                } else if !self.stream_gap && v > self.reader.fence && !self.reader.historical {
                    publish(&self.out, &self.wake, Event::Reconnecting).await;
                }
                if recovered_upstream || self.connection_lost || self.reader.parked {
                    self.reader.stream_opened(true);
                } else if !self.backend.client.supports("history-prefetch") {
                    self.reader.stream_opened(false);
                }
                self.wire.inbox.advance_applied(mark);
            }
            Some(Input::Hint(e, v, mark)) if e == self.epoch => {
                self.reader.schedule_inbox_sync(Duration::from_millis(100));
                if self.reader.missed_since(v) {
                    self.reader.read_after(Duration::from_millis(100));
                    if !self.stream_gap && self.reading.is_none() && !self.reader.historical {
                        publish(&self.out, &self.wake, Event::Reconnecting).await;
                    }
                }
                self.wire.inbox.advance_applied(mark);
            }
            Some(Input::Command(Command::Retry)) => {
                self.stream_gap = false;
                ReadingLane::invalidate_connection(self.reading);
                self.attempts = 0;
                self.reader.dirty = true;
                self.reader.unpark();
                self.reader.last_repair_at = None;
                self.reader.quiet = Instant::now();
                self.reader.invalidate_sync_flight();
                self.reader.invalidate_inbox_flight();
                self.wire.inbox.invalidate_published();
                self.reader.inbox_published = false;
                self.reader.schedule_inbox_sync(Duration::ZERO);
                if self.connection_closed {
                    self.retry = Some(Instant::now());
                }
                publish(&self.out, &self.wake, Event::Reconnecting).await;
            }
            Some(
                input @ (Input::Command(
                    Command::Older
                    | Command::Page(..)
                    | Command::BackfillOlder(..)
                    | Command::Anchor(_)
                    | Command::SyncInbox(_)
                    | Command::Latest
                    | Command::Slash { .. }
                    | Command::Goal { .. }
                    | Command::Shell { .. }
                    | Command::Prompt(_),
                )
                | Input::ShellSettled(..)
                | Input::ShellEvidence(..)),
            ) => return self.handle_command_input(input).await,
            Some(Input::Native(e, v, mark, native)) if e == self.epoch => {
                return self.handle_native_event(v, mark, native).await;
            }
            _ => {}
        }
        Step::Proceed
    }

    async fn run(mut self) -> history::Result<()> {
        loop {
            self.reader.demand(self.reading);
            self.wake_coalescer.flush_if_due(Instant::now(), &self.wake);
            if self.shell_check_owed && !self.shell_check_running {
                self.shell_check_owed = false;
                if !self.shell_checks.is_empty() {
                    self.shell_check_running = true;
                    receipts::observe_shells(
                        self.backend.clone(),
                        self.tx.clone(),
                        self.wire.clone(),
                        self.epoch,
                        self.wire.history_revision.load(SeqCst),
                        self.shell_checks.iter().cloned().collect(),
                    );
                }
            }
            let deadline = [
                self.retry,
                self.reader
                    .next_sync_at(self.opened, &self.wire, self.reading),
                self.reader
                    .inbox_deadline(self.opened, &self.wire, self.reading),
                self.wake_coalescer.deadline(),
            ]
            .into_iter()
            .flatten()
            .min();
            let selected = select_input(
                &self.rx,
                &self.inbox_rx,
                &self.sync_rx,
                &mut self.rx_burst,
                self.reading,
                self.reader.generation,
                self.reader.active_reader,
                deadline,
            )
            .await;
            self.reader.demand(self.reading);
            self.wake_coalescer.flush_if_due(Instant::now(), &self.wake);
            let input = match selected {
                Selected::Input(input) => input,
                Selected::Inbox(reply) => {
                    self.wake_coalescer.flush_now(&self.wake);
                    let lane = Lane {
                        backend: &self.backend,
                        reading: self.reading,
                        rx: &self.rx,
                        wire: &self.wire,
                        out: &self.out,
                        wake: &self.wake,
                    };
                    let turn = self
                        .reader
                        .finish_inbox_read(&lane, self.epoch, reply)
                        .await?;
                    if let Some(res) = self.finish_turn(&turn).await {
                        return res;
                    }
                    if matches!(turn, Turn::Next) {
                        continue;
                    }
                    None
                }
                Selected::Sync(reply) => {
                    self.wake_coalescer.flush_now(&self.wake);
                    let lane = Lane {
                        backend: &self.backend,
                        reading: self.reading,
                        rx: &self.rx,
                        wire: &self.wire,
                        out: &self.out,
                        wake: &self.wake,
                    };
                    let turn = match self
                        .reader
                        .finish_sync_read(&lane, self.epoch, &mut self.connection_lost, reply)
                        .await
                    {
                        Err(error) if error.is::<crate::backend::ColdPlacementChanged>() => {
                            return self.handle_cold_placement_changed(error).await;
                        }
                        result => result?,
                    };
                    if let Some(res) = self.finish_turn(&turn).await {
                        return res;
                    }
                    if matches!(turn, Turn::Next) {
                        continue;
                    }
                    None
                }
            };
            if self.retry.is_some_and(|at| Instant::now() >= at) {
                self.retry = None;
                self.connection_closed = false;
                self.epoch += 1;
                self.reader.fence = 0;
                self.reader.applied_version = 0;
                self.reader.observed_activity_version = 0;
                self.reader.invalidate_sync_flight();
                self.reader.caught_up = None;
                self.reader.clear_overlap();
                self.reader.streaming_reconcile = false;
                self.reader.last_repair_at = None;
                self.reader.settlement_reads = 0;
                self.wire = Arc::new(self.wire.reconnect());
                stream::start(
                    self.backend.clone(),
                    self.epoch,
                    self.tx.clone(),
                    self.wire.clone(),
                );
            }
            let is_coalesced_delta = matches!(
                &input,
                Some(Input::Native(e, _, _, native))
                    if *e == self.epoch
                        && matches!(
                            native["type"].as_str(),
                            Some(
                                "session.text.delta"
                                    | "session.reasoning.delta"
                                    | "session.tool.input.delta"
                                    | "session.tool.progress"
                            )
                        )
            );
            if !is_coalesced_delta && input.is_some() {
                self.wake_coalescer.flush_now(&self.wake);
            }
            match self.handle_input(input).await {
                Step::Proceed => {}
                Step::Continue => continue,
                Step::Break => break,
                Step::Return(result) => return result,
            }
            if self
                .reader
                .next_sync_at(self.opened, &self.wire, self.reading)
                .is_some_and(|at| Instant::now() >= at)
            {
                self.wake_coalescer.flush_now(&self.wake);
            }
            let lane = Lane {
                backend: &self.backend,
                reading: self.reading,
                rx: &self.rx,
                wire: &self.wire,
                out: &self.out,
                wake: &self.wake,
            };
            let turn = match self
                .reader
                .sync(
                    &lane,
                    self.epoch,
                    self.opened,
                    &mut self.connection_lost,
                    &self.sync_tx,
                )
                .await
            {
                Err(error) if error.is::<crate::backend::ColdPlacementChanged>() => {
                    return self.handle_cold_placement_changed(error).await;
                }
                result => result?,
            };
            if let Some(res) = self.finish_turn(&turn).await {
                return res;
            }
            if self.reader.parked {
                self.stream_gap = false;
            }
            if self.opened
                && self.wire.upstream.load(SeqCst)
                && (!self.reader.active_reader
                    || self.reader.historical
                    || (!self.reader.dirty
                        && !self.reader.has_sync_flight()
                        && !self.reader.parked))
            {
                self.attempts = 0;
                self.stream_gap = false;
            }
            self.reader.maybe_start_inbox(
                self.epoch,
                &self.backend,
                self.reading,
                &self.wire,
                self.opened,
                &self.inbox_tx,
            );
        }
        self.wire.close_placement();
        self.wire.cancel();
        ReadingLane::invalidate_connection(self.reading);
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
        publish(&self.out, &self.wake, Event::Failed(false)).await;
        Ok(())
    }
}

pub(crate) async fn run_with_reading(
    backend: Backend,
    out: Sender<Event>,
    commands: Receiver<Command>,
    wake: crate::Wake,
    reading: Option<ReadingLane>,
) -> history::Result<()> {
    run_with_reading_fenced(backend, out, commands, wake, reading, None, None).await
}

pub(crate) async fn run_with_reading_fenced(
    backend: Backend,
    out: Sender<Event>,
    commands: Receiver<Command>,
    wake: crate::Wake,
    reading: Option<ReadingLane>,
    placement: Option<crate::backend::HistoryFence>,
    initial_window: Option<super::InitialWindow>,
) -> history::Result<()> {
    let reading = reading.as_ref();
    let pending_commands = commands.clone();
    let (tx, rx) = crate::bounded(128);
    let (forward_done_tx, forward_done) = crate::bounded(1);
    let forward = tx.clone();
    runtime::spawn(async move {
        while let Ok(command) = commands.recv().await {
            if forward.send(Input::Command(command)).await.is_err() {
                break;
            }
        }
        let _ = forward.send(Input::Command(Command::Close)).await;
        drop(forward_done_tx);
    });
    let epoch = 1;
    let provider_usage = backend
        .client
        .supports("provider-usage")
        .then(crate::provider_usage::Watch::default);
    if let Some(watch) = &provider_usage
        && !publish(&out, &wake, Event::ProviderUsageWatch(watch.clone())).await
    {
        return Ok(());
    }
    let wire = Arc::new(
        stream::State::observing_preferences(out.clone(), wake.clone())
            .with_provider_usage(provider_usage)
            .with_session_deleted(reading.and_then(|r| r.on_session_deleted.clone())),
    );
    stream::start(backend.clone(), epoch, tx.clone(), wire.clone());
    let mut reader = Reader::new();
    reader.initial_window = initial_window;
    reader.cold_start = placement.is_some();
    let (inbox_tx, inbox_rx) = crate::bounded::<InboxReply>(8);
    let (sync_tx, sync_rx) = crate::bounded::<SyncReply>(4);
    TransportLoop {
        backend,
        out,
        pending_commands,
        wake,
        reading,
        placement,
        tx,
        rx,
        forward_done,
        epoch,
        wire,
        opened: false,
        ever_opened: false,
        stream_gap: false,
        upstream_gap: false,
        connection_lost: false,
        connection_closed: false,
        retry: None,
        attempts: 0,
        reader,
        inbox_tx,
        inbox_rx,
        sync_tx,
        sync_rx,
        rx_burst: 0,
        pending_shells: PendingShells::new(),
        shell_checks: BTreeSet::new(),
        shell_check_running: false,
        shell_check_owed: false,
        wake_coalescer: WakeCoalescer::default(),
    }
    .run()
    .await
}
