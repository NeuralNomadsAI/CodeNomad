//! Serialized command and SSE transport, epoch ownership and reconnect scheduling.
use super::{
    Input, ReadingLane,
    reader::{
        InboxReply, Lane, Reader, Turn, can_restart, reader_event, reader_event_deferred,
        reader_inbox_delta,
    },
    receipts,
};
use crate::{
    Receiver, Sender,
    backend::Backend,
    content::{self, Part, TextFit},
    history,
    runtime::{self, Instant},
    stream,
    transport::{Command, Event, PromptOutcome, publish},
};
use std::{
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

pub(super) const DELTA_WAKE_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Default)]
pub(super) struct WakeCoalescer {
    last_delta_wake: Option<Instant>,
    pending_at: Option<Instant>,
}

impl WakeCoalescer {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending_at
    }

    pub(super) fn should_wake_now(&mut self, now: Instant) -> bool {
        match self.last_delta_wake {
            None => {
                self.last_delta_wake = Some(now);
                self.pending_at = None;
                true
            }
            Some(last) => match now.checked_duration_since(last) {
                Some(elapsed) if elapsed >= DELTA_WAKE_INTERVAL => {
                    self.last_delta_wake = Some(now);
                    self.pending_at = None;
                    true
                }
                _ => {
                    self.pending_at.get_or_insert(last + DELTA_WAKE_INTERVAL);
                    false
                }
            },
        }
    }

    pub(super) fn note_backpressure_wake(&mut self, now: Instant) {
        self.last_delta_wake = Some(now);
        self.pending_at = None;
    }

    pub(super) fn note_immediate_wake(&mut self) {
        self.pending_at = None;
        self.last_delta_wake = None;
    }

    pub(super) fn flush_if_due(&mut self, now: Instant, wake: &crate::Wake) -> bool {
        if self.pending_at.is_some_and(|at| now >= at) {
            self.pending_at = None;
            self.last_delta_wake = Some(now);
            wake();
            true
        } else {
            false
        }
    }

    pub(super) fn flush_now(&mut self, wake: &crate::Wake) -> bool {
        self.last_delta_wake = None;
        if self.pending_at.take().is_some() {
            wake();
            true
        } else {
            false
        }
    }
}

async fn emit_reader_event(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    coalescer: &mut WakeCoalescer,
    coalesce_delta: bool,
    event: Event,
) -> bool {
    if coalesce_delta {
        if coalescer.should_wake_now(Instant::now()) {
            reader_event(reading, generation, out, wake, event).await
        } else {
            let (ok, woke_now) = reader_event_deferred(reading, generation, out, wake, event).await;
            if woke_now {
                coalescer.note_backpressure_wake(Instant::now());
            }
            ok
        }
    } else {
        let ok = reader_event(reading, generation, out, wake, event).await;
        coalescer.note_immediate_wake();
        ok
    }
}

async fn reject_command(command: Command, out: &Sender<Event>, wake: &crate::Wake) {
    let attempted = match command {
        Command::Prompt(prompt) => prompt.id,
        Command::Slash { attempt, .. } | Command::Shell { attempt, .. } => Some(attempt),
        Command::Goal { settled, .. } => {
            let _ = settled.try_send(Err(crate::prompt::PromptError::Rejected.into()));
            wake();
            None
        }
        _ => None,
    };
    if let Some(attempted) = attempted {
        publish(
            out,
            wake,
            Event::PromptAcknowledged {
                attempted,
                outcome: PromptOutcome::Rejected,
            },
        )
        .await;
    }
}

fn inbox_delta(kind: &str, native: &serde_json::Value) -> Option<crate::inbox::InboxDelta> {
    use crate::inbox::{self, InboxDelta};
    match kind {
        "session.inbox.enqueued" => inbox::decode_enqueued(native).map(InboxDelta::Upsert),
        "session.inbox.delivery.changed" => inbox::decode_delivery_changed(native)
            .map(|(id, delivery)| InboxDelta::Delivery { id, delivery }),
        "session.inbox.delivered" | "session.inbox.cancelled" => {
            inbox::decode_inbox_id(native).map(|id| InboxDelta::Removed(id.to_owned()))
        }
        _ => None,
    }
}

async fn settle_on_close(
    input: Input,
    out: &Sender<Event>,
    wake: &crate::Wake,
    scope: (&str, u64),
) {
    match input {
        Input::Command(command) => reject_command(command, out, wake).await,
        Input::ShellSettled(_, attempted, settlement) => {
            let outcome = match settlement {
                receipts::ShellSettlement::Outcome(outcome)
                | receipts::ShellSettlement::AuthExpired { outcome } => outcome,
            };
            publish(out, wake, Event::PromptAcknowledged { attempted, outcome }).await;
        }
        Input::Native(epoch, _, _, native)
            if epoch == scope.1 && native["data"]["sessionID"] == scope.0 =>
        {
            // An enqueue can already be in the SSE queue while its HTTP receipt is pending.
            if let Some(delta) = inbox_delta(native["type"].as_str().unwrap_or_default(), &native) {
                publish(out, wake, Event::InboxDelta(delta)).await;
            }
        }
        _ => {}
    }
}

async fn close_and_reject_queued(
    commands: &Receiver<Command>,
    rx: &Receiver<Input>,
    forward_done: &Receiver<()>,
    out: &Sender<Event>,
    wake: &crate::Wake,
    scope: (&str, u64),
) {
    // Close admission before draining so no caller can enqueue after revocation starts.
    commands.close();
    loop {
        while let Ok(queued) = rx.try_recv() {
            settle_on_close(queued, out, wake, scope).await;
        }
        if forward_done.is_closed() {
            break;
        }
        if let Some(queued) = runtime::recv_timeout(rx, Duration::from_millis(5)).await {
            settle_on_close(queued, out, wake, scope).await;
        }
    }
    while let Ok(queued) = rx.try_recv() {
        settle_on_close(queued, out, wake, scope).await;
    }
    while let Ok(command) = commands.try_recv() {
        reject_command(command, out, wake).await;
    }
}

async fn settle_departing_transport(
    rx: &Receiver<Input>,
    producers_done: impl std::future::Future<Output = ()>,
    mut pending_shells: std::collections::HashSet<String>,
    out: &Sender<Event>,
    wake: &crate::Wake,
    scope: (&str, u64),
) {
    futures_lite::pin!(producers_done);
    let mut producers_stopped = false;
    loop {
        let input = match rx.try_recv() {
            Ok(input) => Some(Ok(input)),
            Err(_) if producers_stopped && pending_shells.is_empty() => break,
            Err(_) if producers_stopped => Some(rx.recv().await),
            Err(_) => {
                futures_lite::future::or(async { Some(rx.recv().await) }, async {
                    producers_done.as_mut().await;
                    None
                })
                .await
            }
        };
        let input = match input {
            Some(Ok(input)) => input,
            Some(Err(_)) => break,
            None => {
                producers_stopped = true;
                continue;
            }
        };
        if let Input::ShellSettled(_, id, _) = &input {
            pending_shells.remove(id);
        }
        settle_on_close(input, out, wake, scope).await;
    }
}

async fn finish_authentication_required(
    commands: &Receiver<Command>,
    rx: &Receiver<Input>,
    forward_done: &Receiver<()>,
    out: &Sender<Event>,
    wake: &crate::Wake,
    (backend, epoch): (&Backend, u64),
    confirmed: bool,
    pending_shells: std::collections::HashSet<String>,
) {
    commands.close();
    let drain = settle_departing_transport(
        rx,
        async {
            let _ = forward_done.recv().await;
        },
        pending_shells,
        out,
        wake,
        (&backend.session, epoch),
    );
    let _ = runtime::timeout(
        Duration::from_secs(120),
        futures_lite::future::or(drain, out.closed()),
    )
    .await;
    while let Ok(command) = commands.try_recv() {
        reject_command(command, out, wake).await;
    }
    publish(
        out,
        wake,
        Event::AuthenticationRequired(crate::transport::Authentication {
            backend: backend.clone(),
            confirmed,
        }),
    )
    .await;
}

fn can_admit_send(
    backend: &Backend,
    wire: &stream::State,
    reading: Option<&ReadingLane>,
    reader: &Reader,
    ever_opened: bool,
    out: &Sender<Event>,
) -> bool {
    !out.is_closed()
        && !backend.client.server_identity_mismatch()
        && !wire.placement_closed()
        && !wire.auth_expired.load(SeqCst)
        && !reading.is_some_and(|lane| lane.revoked.load(SeqCst))
        && (reading.is_some() || !reader.historical && ever_opened)
}

pub(super) async fn next_input(
    rx: &Receiver<Input>,
    reading: Option<&ReadingLane>,
    generation: u64,
    active_reader: bool,
    deadline: Option<Instant>,
) -> Option<Input> {
    if let Ok(input) = rx.try_recv() {
        return Some(input);
    }
    let wait = deadline.map(|at| at.saturating_duration_since(Instant::now()));
    if wait.is_some_and(|duration| duration.is_zero()) {
        return None;
    }
    let receive = async { Some(rx.recv().await.unwrap_or(Input::Command(Command::Close))) };
    let demand = async {
        if let Some(reading) = reading {
            let changed = reading.demand.changed_after(generation).await;
            if changed.is_some() || active_reader {
                return None;
            }
        }
        std::future::pending::<Option<Input>>().await
    };
    let timer = async {
        if let Some(duration) = wait {
            runtime::sleep(duration).await;
            None
        } else {
            std::future::pending::<Option<Input>>().await
        }
    };
    futures_lite::future::or(receive, futures_lite::future::or(demand, timer)).await
}

pub(super) const MAX_RX_BURST_BEFORE_INBOX: u8 = 8;

pub(super) async fn select_input(
    rx: &Receiver<Input>,
    inbox_rx: &Receiver<InboxReply>,
    rx_burst: &mut u8,
    reading: Option<&ReadingLane>,
    generation: u64,
    active_reader: bool,
    deadline: Option<Instant>,
) -> (Option<Input>, Option<InboxReply>) {
    if *rx_burst >= MAX_RX_BURST_BEFORE_INBOX
        && let Ok(reply) = inbox_rx.try_recv()
    {
        *rx_burst = 0;
        return (None, Some(reply));
    }
    if let Ok(input) = rx.try_recv() {
        if !inbox_rx.is_empty() {
            *rx_burst = rx_burst.saturating_add(1);
        } else {
            *rx_burst = 0;
        }
        return (Some(input), None);
    }
    if let Ok(reply) = inbox_rx.try_recv() {
        *rx_burst = 0;
        return (None, Some(reply));
    }
    *rx_burst = 0;
    let selected = futures_lite::future::or(
        async {
            (
                next_input(rx, reading, generation, active_reader, deadline).await,
                None,
            )
        },
        async {
            match inbox_rx.recv().await {
                Ok(reply) => (None, Some(reply)),
                Err(_) => std::future::pending().await,
            }
        },
    )
    .await;
    if selected.0.is_some() && !inbox_rx.is_empty() {
        *rx_burst = 1;
    }
    selected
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
    mut placement: Option<crate::backend::HistoryFence>,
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
    let mut epoch = 1;
    let provider_usage = backend
        .client
        .supports("provider-usage")
        .then(crate::provider_usage::Watch::default);
    if let Some(watch) = &provider_usage
        && !publish(&out, &wake, Event::ProviderUsageWatch(watch.clone())).await
    {
        return Ok(());
    }
    let make_wire = || {
        Arc::new(
            stream::State::observing_preferences(out.clone(), wake.clone())
                .with_provider_usage(provider_usage.clone())
                .with_session_deleted(reading.and_then(|r| r.on_session_deleted.clone())),
        )
    };
    let mut wire = make_wire();
    stream::start(backend.clone(), epoch, tx.clone(), wire.clone());
    let mut opened = false;
    let mut ever_opened = false;
    let mut stream_gap = false;
    let mut upstream_gap = false;
    let mut connection_lost = false;
    let mut connection_closed = false;
    let mut retry: Option<Instant> = None;
    let mut attempts = 0u32;
    let mut reader = Reader::new();
    reader.initial_window = initial_window;
    reader.cold_start = placement.is_some();
    let (inbox_tx, inbox_rx) = crate::bounded::<InboxReply>(8);
    let mut rx_burst = 0u8;
    let mut pending_shells = std::collections::HashSet::new();
    let mut shell_checks = std::collections::BTreeSet::new();
    let mut shell_check_running = false;
    let mut shell_check_owed = false;
    let mut wake_coalescer = WakeCoalescer::default();
    loop {
        reader.demand(reading);
        wake_coalescer.flush_if_due(Instant::now(), &wake);
        if shell_check_owed && !shell_check_running {
            shell_check_owed = false;
            if !shell_checks.is_empty() {
                shell_check_running = true;
                receipts::observe_shells(
                    backend.clone(),
                    tx.clone(),
                    wire.clone(),
                    epoch,
                    wire.history_revision.load(SeqCst),
                    shell_checks.iter().cloned().collect(),
                );
            }
        }
        let deadline = [
            retry,
            reader.next_sync_at(opened, &wire, reading),
            reader.inbox_deadline(opened, &wire, reading),
            wake_coalescer.deadline(),
        ]
        .into_iter()
        .flatten()
        .min();
        let (input, inbox_reply) = select_input(
            &rx,
            &inbox_rx,
            &mut rx_burst,
            reading,
            reader.generation,
            reader.active_reader,
            deadline,
        )
        .await;
        reader.demand(reading);
        wake_coalescer.flush_if_due(Instant::now(), &wake);
        if let Some(reply) = inbox_reply {
            wake_coalescer.flush_now(&wake);
            let lane = Lane {
                backend: &backend,
                reading,
                rx: &rx,
                wire: &wire,
                out: &out,
                wake: &wake,
            };
            match reader.finish_inbox_read(&lane, epoch, reply).await? {
                Turn::Process => {}
                Turn::Next => continue,
                Turn::Stop => {
                    wire.cancel();
                    close_and_reject_queued(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    return Ok(());
                }
                Turn::AuthenticationExpired => {
                    finish_authentication_required(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend, epoch),
                        true,
                        pending_shells,
                    )
                    .await;
                    return Ok(());
                }
            }
        }
        if retry.is_some_and(|at| Instant::now() >= at) {
            retry = None;
            connection_closed = false;
            epoch += 1;
            reader.fence = 0;
            reader.overlap_fence = None;
            reader.overlap_snapshot_ids.clear();
            reader.streaming_reconcile = false;
            reader.last_repair_at = None;
            reader.settlement_reads = 0;
            wire = make_wire();
            stream::start(backend.clone(), epoch, tx.clone(), wire.clone());
        }
        let is_coalesced_delta = matches!(
            &input,
            Some(Input::Native(e, _, _, native))
                if *e == epoch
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
            wake_coalescer.flush_now(&wake);
        }
        match input {
            Some(Input::Workspace(e, event)) if e == epoch => {
                let stopped = matches!(event, crate::transport::WorkspaceEvent::Stopped { .. });
                if !publish(&out, &wake, Event::Workspace(event)).await {
                    wire.cancel();
                    return Ok(());
                }
                if stopped {
                    wire.close_placement();
                    wire.cancel();
                    ReadingLane::invalidate_connection(reading);
                    close_and_reject_queued(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    publish(&out, &wake, Event::Failed).await;
                    return Ok(());
                }
            }
            Some(Input::Command(Command::Close)) => {
                pending_commands.close();
                if !shell_check_running && !pending_shells.is_empty() {
                    shell_check_running = true;
                    receipts::observe_shells(
                        backend.clone(),
                        tx.clone(),
                        wire.clone(),
                        epoch,
                        wire.history_revision.load(SeqCst),
                        pending_shells.iter().cloned().collect(),
                    );
                }
                let drain = async {
                    // Shell rows may appear after the immediate read. Keep their source alive
                    // until the in-flight POSTs and their last exact-ID reads have drained.
                    while shell_check_running || !pending_shells.is_empty() {
                        let Ok(input) = rx.recv().await else { break };
                        match input {
                            Input::ShellEvidence(_, _, None) => shell_check_running = false,
                            Input::ShellEvidence(probe_epoch, revision, Some(id)) => {
                                if probe_epoch == epoch && wire.history_current(revision) {
                                    shell_checks.remove(&id);
                                    publish(&out, &wake, Event::ShellObserved { id }).await;
                                }
                            }
                            Input::Native(e, _, _, ref native)
                                if e == epoch
                                    && native["data"]["sessionID"] == backend.session
                                    && matches!(
                                        native["type"].as_str(),
                                        Some("session.shell.started" | "session.shell.ended")
                                    ) =>
                            {
                                shell_check_owed = !shell_checks.is_empty();
                            }
                            input => {
                                if let Input::ShellSettled(_, id, settlement) = &input {
                                    pending_shells.remove(id);
                                    if matches!(
                                        settlement,
                                        receipts::ShellSettlement::Outcome(
                                            PromptOutcome::Unconfirmed
                                        )
                                    ) {
                                        shell_check_owed |= shell_checks.contains(id);
                                    } else {
                                        shell_checks.remove(id);
                                    }
                                }
                                settle_on_close(input, &out, &wake, (&backend.session, epoch))
                                    .await;
                            }
                        }
                        if shell_check_owed && !shell_check_running && !shell_checks.is_empty() {
                            shell_check_owed = false;
                            shell_check_running = true;
                            receipts::observe_shells(
                                backend.clone(),
                                tx.clone(),
                                wire.clone(),
                                epoch,
                                wire.history_revision.load(SeqCst),
                                shell_checks.iter().cloned().collect(),
                            );
                        }
                    }
                    wire.cancel();
                    settle_departing_transport(
                        &rx,
                        async {
                            wire.wait_stopped().await;
                            let _ = forward_done.recv().await;
                        },
                        pending_shells,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    while let Ok(command) = pending_commands.try_recv() {
                        reject_command(command, &out, &wake).await;
                    }
                };
                let _ = runtime::timeout(
                    Duration::from_secs(120),
                    futures_lite::future::or(drain, out.closed()),
                )
                .await;
                wire.cancel();
                return Ok(());
            }
            Some(Input::Opened(e)) if e == epoch => {
                if placement
                    .take()
                    .is_some_and(|fence| !fence.placement_current())
                {
                    wire.cancel();
                    close_and_reject_queued(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    publish(
                        &out,
                        &wake,
                        Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                            workspace_id: backend.workspace.clone(),
                            session_id: backend.session.clone(),
                        }),
                    )
                    .await;
                    return Err("session scope changed".into());
                }
                opened = true;
                reader.stream_opened(
                    !ever_opened && backend.client.supports("history-prefetch") && reader.initial,
                );
                ever_opened = true;
                publish(&out, &wake, Event::AgentHint(true)).await;
            }
            Some(Input::Closed(e)) if e == epoch => {
                reader.initial_window = None;
                ReadingLane::invalidate_connection(reading);
                stream_gap = opened && attempts == 0;
                opened = false;
                connection_closed = true;
                connection_lost = true;
                reader.dirty = true;
                reader.invalidate_inbox_flight();
                reader.inbox_published = false;
                publish(&out, &wake, Event::ConnectionLost).await;
                attempts = attempts.saturating_add(1);
                retry =
                    Some(Instant::now() + Duration::from_millis(250 * (1u64 << attempts.min(4))));
                if !stream_gap {
                    if attempts <= 6 {
                        publish(&out, &wake, Event::Reconnecting).await;
                    } else if attempts == 7 && reading.is_none() && !ever_opened {
                        // Only fail an unestablished direct transport; once established, SSE outages
                        // must not revoke HTTP send authority.
                        publish(&out, &wake, Event::Failed).await;
                    }
                }
            }
            Some(Input::AuthenticationRequired(e)) if e == epoch => {
                finish_authentication_required(
                    &pending_commands,
                    &rx,
                    &forward_done,
                    &out,
                    &wake,
                    (&backend, epoch),
                    false,
                    pending_shells,
                )
                .await;
                return Ok(());
            }
            Some(Input::Unavailable(e, mark)) if e == epoch => {
                reader.initial_window = None;
                upstream_gap = true;
                // Upstream SSE unavailability over an open backend SSE stream is always a stream gap,
                // never a revocation of HTTP send authority. Always publish ConnectionLost so detached
                // history also reflects stream_offline for pagination buttons.
                stream_gap = opened;
                ReadingLane::invalidate_connection(reading);
                reader.dirty = true;
                reader.invalidate_inbox_flight();
                reader.inbox_published = false;
                publish(
                    &out,
                    &wake,
                    Event::Workspace(crate::transport::WorkspaceEvent::NativeStreamStatus {
                        workspace_id: backend.workspace.clone(),
                        connected: false,
                    }),
                )
                .await;
                publish(
                    &out,
                    &wake,
                    if stream_gap || reading.is_some() || reader.historical {
                        Event::ConnectionLost
                    } else {
                        Event::Reconnecting
                    },
                )
                .await;
                wire.inbox.advance_applied(mark);
            }
            Some(Input::Available(e, v, mark)) if e == epoch => {
                let recovered_upstream = std::mem::take(&mut upstream_gap);
                publish(
                    &out,
                    &wake,
                    Event::Workspace(crate::transport::WorkspaceEvent::NativeStreamStatus {
                        workspace_id: backend.workspace.clone(),
                        connected: true,
                    }),
                )
                .await;
                if reading.is_some() {
                    publish(&out, &wake, Event::UpstreamReady).await;
                    if recovered_upstream || !backend.client.supports("history-prefetch") {
                        publish(&out, &wake, Event::AgentHint(true)).await;
                    }
                } else if !stream_gap && v > reader.fence && !reader.historical {
                    publish(&out, &wake, Event::Reconnecting).await;
                }
                if recovered_upstream || connection_lost || reader.parked {
                    reader.stream_opened(true);
                } else if !backend.client.supports("history-prefetch") {
                    reader.stream_opened(false);
                }
                wire.inbox.advance_applied(mark);
            }
            Some(Input::Hint(e, v, mark)) if e == epoch => {
                reader.schedule_inbox_sync(Duration::from_millis(100));
                if v > reader.fence {
                    reader.dirty = true;
                    reader.quiet = Instant::now() + Duration::from_millis(100);
                    if !stream_gap && reading.is_none() && !reader.historical {
                        publish(&out, &wake, Event::Reconnecting).await;
                    }
                }
                wire.inbox.advance_applied(mark);
            }
            Some(Input::Command(Command::Retry)) => {
                stream_gap = false;
                ReadingLane::invalidate_connection(reading);
                attempts = 0;
                reader.dirty = true;
                reader.unpark();
                reader.last_repair_at = None;
                reader.quiet = Instant::now();
                reader.invalidate_inbox_flight();
                wire.inbox.invalidate_published();
                reader.inbox_published = false;
                reader.schedule_inbox_sync(Duration::ZERO);
                if connection_closed {
                    retry = Some(Instant::now());
                }
                publish(&out, &wake, Event::Reconnecting).await;
            }
            Some(Input::Command(
                command @ (Command::Older | Command::Page(..) | Command::Anchor(_)),
            )) => {
                let lane = Lane {
                    backend: &backend,
                    reading,
                    rx: &rx,
                    wire: &wire,
                    out: &out,
                    wake: &wake,
                };
                let (edge, cancellation) = match command {
                    Command::Anchor(jump) => {
                        if matches!(
                            reader.anchor(&lane, opened, jump).await,
                            Turn::AuthenticationExpired
                        ) {
                            finish_authentication_required(
                                &pending_commands,
                                &rx,
                                &forward_done,
                                &out,
                                &wake,
                                (&backend, epoch),
                                true,
                                pending_shells,
                            )
                            .await;
                            return Ok(());
                        }
                        continue;
                    }
                    Command::Page(edge, signal) => (edge, Some(signal)),
                    _ => (crate::transport::HistoryEdge::Before, None),
                };
                match reader
                    .page(&lane, opened, edge, cancellation.as_ref())
                    .await?
                {
                    Turn::Process => {}
                    Turn::Next => continue,
                    Turn::Stop => {
                        wire.cancel();
                        close_and_reject_queued(
                            &pending_commands,
                            &rx,
                            &forward_done,
                            &out,
                            &wake,
                            (&backend.session, epoch),
                        )
                        .await;
                        return Ok(());
                    }
                    Turn::AuthenticationExpired => {
                        finish_authentication_required(
                            &pending_commands,
                            &rx,
                            &forward_done,
                            &out,
                            &wake,
                            (&backend, epoch),
                            true,
                            pending_shells,
                        )
                        .await;
                        return Ok(());
                    }
                }
            }
            Some(Input::Command(Command::SyncInbox(min_epoch))) => {
                reader.inbox_sync_epoch = reader.inbox_sync_epoch.max(min_epoch);
                reader.schedule_inbox_sync(Duration::ZERO);
            }
            Some(Input::Command(Command::Latest)) => {
                stream_gap = false;
                reader.clear_window();
                reader.dirty = true;
                reader.unpark();
                reader.quiet = Instant::now();
                reader.inbox_published = false;
                reader.schedule_inbox_sync(Duration::ZERO);
                if connection_closed {
                    retry = Some(Instant::now());
                }
                publish(&out, &wake, Event::Reconnecting).await;
            }
            Some(Input::Command(Command::Slash {
                attempt,
                name,
                text,
                instructions,
            })) => {
                let admitted = can_admit_send(&backend, &wire, reading, &reader, ever_opened, &out);
                if let receipts::SlashReceipt::AuthenticationRequired { confirmed } =
                    receipts::slash(
                        &backend,
                        &out,
                        &wake,
                        &wire,
                        admitted,
                        attempt,
                        name,
                        text,
                        instructions.as_ref(),
                    )
                    .await
                {
                    finish_authentication_required(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend, epoch),
                        confirmed,
                        pending_shells,
                    )
                    .await;
                    return Ok(());
                }
            }
            Some(Input::Command(Command::Goal {
                action,
                instructions,
                settled,
            })) => {
                let result = receipts::admitted_command(
                    &backend,
                    Some(&instructions),
                    || {
                        !pending_commands.is_closed()
                            && can_admit_send(&backend, &wire, reading, &reader, ever_opened, &out)
                    },
                    backend.session_goal_command(action),
                )
                .await;
                let auth_required = result.as_ref().is_err_and(|error| {
                    matches!(
                        error.kind,
                        crate::prompt::PromptError::AuthenticationRequired { .. }
                    )
                });
                let _ = settled.try_send(result);
                wake();
                if auth_required
                    && let Some(confirmed) =
                        super::authentication::check_send_authentication(&backend, &wire, &out)
                            .await
                {
                    finish_authentication_required(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend, epoch),
                        confirmed,
                        pending_shells,
                    )
                    .await;
                    return Ok(());
                }
            }
            Some(Input::Command(Command::Shell {
                attempt,
                command,
                instructions,
            })) => {
                let admitted = can_admit_send(&backend, &wire, reading, &reader, ever_opened, &out);
                if !admitted {
                    publish(
                        &out,
                        &wake,
                        Event::PromptAcknowledged {
                            attempted: attempt,
                            outcome: PromptOutcome::Rejected,
                        },
                    )
                    .await;
                    continue;
                }
                let dispatch_epoch = epoch;
                let backend = backend.clone();
                let done = tx.clone();
                pending_shells.insert(attempt.clone());
                if shell_checks.len() >= 100
                    && let Some(old) = shell_checks
                        .iter()
                        .find(|id| !pending_shells.contains(*id))
                        .cloned()
                {
                    shell_checks.remove(&old);
                }
                if shell_checks.len() < 100 {
                    shell_checks.insert(attempt.clone());
                }
                runtime::spawn(async move {
                    if let Some(settlement) = runtime::until_closed(
                        &done,
                        receipts::shell(&backend, &attempt, &command, instructions.as_ref()),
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
                pending_shells.remove(&attempt);
                let (outcome, auth_expired) = match settlement {
                    receipts::ShellSettlement::Outcome(outcome) => (outcome, false),
                    receipts::ShellSettlement::AuthExpired { outcome } => (outcome, true),
                };
                if matches!(outcome, PromptOutcome::Unconfirmed) {
                    shell_check_owed |= !reader.active_reader || reader.historical;
                } else {
                    shell_checks.remove(&attempt);
                }
                if auth_expired && dispatch_epoch == epoch {
                    super::authentication::close_for_authentication(&wire, &out).await;
                    publish(
                        &out,
                        &wake,
                        Event::PromptAcknowledged {
                            attempted: attempt,
                            outcome,
                        },
                    )
                    .await;
                    finish_authentication_required(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend, epoch),
                        true,
                        pending_shells,
                    )
                    .await;
                    return Ok(());
                }
                if matches!(
                    outcome,
                    PromptOutcome::Confirmed(_) | PromptOutcome::Unconfirmed
                ) {
                    reader.dirty = true;
                    reader.quiet = Instant::now();
                }
                publish(
                    &out,
                    &wake,
                    Event::PromptAcknowledged {
                        attempted: attempt,
                        outcome,
                    },
                )
                .await;
            }
            Some(Input::ShellEvidence(_, _, None)) => shell_check_running = false,
            Some(Input::ShellEvidence(probe_epoch, revision, Some(id))) => {
                if probe_epoch == epoch
                    && wire.history_current(revision)
                    && shell_checks.remove(&id)
                {
                    publish(&out, &wake, Event::ShellObserved { id }).await;
                }
            }
            Some(Input::Command(Command::Prompt(prompt))) => {
                let Some(id) = &prompt.id else { continue };
                // The compose gesture owns one attempt even if its tab suspends before dispatch.
                let encoded =
                    if can_admit_send(&backend, &wire, reading, &reader, ever_opened, &out) {
                        crate::prompt::encode(&prompt)
                            .inspect_err(|_| {
                                eprintln!("Prompt refused locally: request encoding failed")
                            })
                            .ok()
                    } else {
                        eprintln!(
                            "Prompt refused locally: conversation transport admission revoked"
                        );
                        None
                    };
                // Re-check placement and revocation right after encoding, before dispatching the POST.
                let outcome = match encoded {
                    Some(body)
                        if can_admit_send(&backend, &wire, reading, &reader, ever_opened, &out) =>
                    {
                        match receipts::prompt_encoded(
                            &backend,
                            &out,
                            &wake,
                            &wire,
                            id,
                            body,
                            prompt.instructions.as_ref(),
                        )
                        .await
                        {
                            receipts::PromptReceipt::Outcome(outcome) => outcome,
                            receipts::PromptReceipt::AuthenticationRequired { confirmed } => {
                                finish_authentication_required(
                                    &pending_commands,
                                    &rx,
                                    &forward_done,
                                    &out,
                                    &wake,
                                    (&backend, epoch),
                                    confirmed,
                                    pending_shells,
                                )
                                .await;
                                return Ok(());
                            }
                        }
                    }
                    Some(_) => {
                        eprintln!(
                            "Prompt refused locally: conversation transport admission revoked during encoding"
                        );
                        PromptOutcome::Rejected
                    }
                    None => PromptOutcome::Rejected,
                };
                if !matches!(outcome, PromptOutcome::Rejected)
                    && (reader.busy || prompt.delivery == Some(crate::prompt::Delivery::Queue))
                {
                    reader.schedule_inbox_sync(Duration::from_millis(50));
                }
                if !matches!(outcome, PromptOutcome::Rejected)
                    && !reader.busy
                    && prompt.delivery != Some(crate::prompt::Delivery::Queue)
                {
                    reader.busy = true;
                    reader.last_repair_at = None;
                    reader.settlement_reads = 0;
                }
                if matches!(outcome, PromptOutcome::Unconfirmed) {
                    reader.dirty = true;
                    reader.quiet = Instant::now();
                }
                publish(
                    &out,
                    &wake,
                    Event::PromptAcknowledged {
                        attempted: id.clone(),
                        outcome,
                    },
                )
                .await;
            }
            Some(Input::Native(e, v, mark, native)) if e == epoch => {
                struct AdvanceApplied<'a>(&'a crate::inbox::InboxWire, u64);
                impl Drop for AdvanceApplied<'_> {
                    fn drop(&mut self) {
                        self.0.advance_applied(self.1);
                    }
                }
                let _applied = AdvanceApplied(&wire.inbox, mark);
                let kind = native["type"].as_str().unwrap_or_default();
                if matches!(kind, "session.shell.started" | "session.shell.ended")
                    && native["data"]["sessionID"] == backend.session
                    && (!reader.active_reader
                        || reader.historical
                        || reader.latest_snapshot_pending())
                {
                    // Shell lifecycle events carry a shell ID, not the submitted message ID.
                    shell_check_owed = true;
                }
                if native["data"]["sessionID"] != backend.session
                    && let Some(change) = content::FamilyChange::decode(&native)
                {
                    publish(&out, &wake, Event::FamilyUsage(change)).await;
                    continue;
                }
                let foreign_pending_session = if kind == "form.created" {
                    native["data"]["form"]["sessionID"].as_str()
                } else {
                    native["data"]["sessionID"].as_str()
                };
                if matches!(
                    kind,
                    "permission.asked"
                        | "permission.replied"
                        | "form.created"
                        | "form.replied"
                        | "form.cancelled"
                ) && let Some(sid) =
                    foreign_pending_session.filter(|sid| *sid != backend.session)
                {
                    let event = match crate::stream::session_attention(&native, sid) {
                        Some(crate::transport::WorkspaceEvent::SessionRequestResolved {
                            form,
                            id,
                        }) => Event::ExternalRequestResolved { form, id },
                        _ => Event::AgentControl(crate::transport::AgentLane::ExternalRequests),
                    };
                    publish(&out, &wake, event).await;
                    continue;
                }
                if kind == "session.moved" {
                    if !crate::stream::session_moved_away(&backend, &native) {
                        continue;
                    }
                    wire.cancel();
                    close_and_reject_queued(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    publish(
                        &out,
                        &wake,
                        Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                            workspace_id: backend.workspace.clone(),
                            session_id: backend.session.clone(),
                        }),
                    )
                    .await;
                    return Err("session scope changed".into());
                }
                let attention_handled = crate::history::valid_id(&backend.session)
                    && matches!(
                        crate::stream::session_attention(&native, &backend.session),
                        Some(
                            crate::transport::WorkspaceEvent::SessionRequest { .. }
                                | crate::transport::WorkspaceEvent::SessionRequestResolved { .. }
                        )
                    );
                if !attention_handled {
                    if kind.starts_with("permission.") {
                        publish(
                            &out,
                            &wake,
                            Event::AgentControl(crate::transport::AgentLane::Permissions),
                        )
                        .await;
                    } else if kind.starts_with("form.") {
                        publish(
                            &out,
                            &wake,
                            Event::AgentControl(crate::transport::AgentLane::Forms),
                        )
                        .await;
                    } else if kind.contains("model") {
                        publish(
                            &out,
                            &wake,
                            Event::AgentControl(crate::transport::AgentLane::Session),
                        )
                        .await;
                    }
                }
                if kind == "session.usage.updated" {
                    if let Some(usage) = content::Usage::decode(&native["data"]) {
                        publish(&out, &wake, Event::SessionUsage(usage)).await;
                    }
                    continue;
                }
                if matches!(kind, "session.revert.staged" | "session.revert.cleared") {
                    publish(&out, &wake, Event::RevertChanged).await;
                    reader.clear_window_on_revert();
                    reader.unpark();
                    reader.dirty = reader.active_reader;
                    reader.quiet = Instant::now();
                    continue;
                }
                if kind == "session.deleted" {
                    backend.clear_session_errors();
                    wire.cancel();
                    close_and_reject_queued(
                        &pending_commands,
                        &rx,
                        &forward_done,
                        &out,
                        &wake,
                        (&backend.session, epoch),
                    )
                    .await;
                    publish(&out, &wake, Event::SessionDeleted).await;
                    return Err("session scope changed".into());
                }
                if matches!(
                    kind,
                    "session.revert.committed" | "rpc.codenomad.session-pruning.pruned"
                ) {
                    publish(&out, &wake, Event::HistoryInvalidated).await;
                    reader.clear_window_on_revert();
                    reader.unpark();
                    reader.dirty = reader.active_reader;
                    reader.quiet = Instant::now();
                    continue;
                }
                if kind.starts_with("session.inbox.") {
                    if reader.active_reader {
                        reader.inbox_supported = true;
                        reader.inbox_retries = 0;
                        match kind {
                            "session.inbox.enqueued" => {
                                if let Some(item) = crate::inbox::decode_enqueued(&native) {
                                    if let Some(created) = item.created.filter(|ms| *ms > 0) {
                                        backend.record_message_created_if_absent(&item.id, created);
                                    }
                                    let collides = reader.known.contains(&item.id);
                                    if !collides {
                                        if let Some(existing) =
                                            reader.inbox.iter_mut().find(|row| row.id == item.id)
                                        {
                                            *existing = item.clone();
                                        } else if reader.inbox.len() < crate::inbox::MAX_ITEMS {
                                            reader.inbox.push(item.clone());
                                        }
                                        reader_inbox_delta(
                                            reading,
                                            reader.generation,
                                            &out,
                                            &wake,
                                            crate::inbox::InboxDelta::Upsert(item),
                                        )
                                        .await;
                                    } else if !reader.historical && reader.inbox_overlap_repairs < 2
                                    {
                                        reader.inbox_overlap_repairs += 1;
                                        reader.dirty = true;
                                        reader.quiet = Instant::now();
                                    }
                                    reader.schedule_inbox_sync(Duration::from_millis(100));
                                } else {
                                    reader.schedule_inbox_sync(Duration::from_millis(100));
                                    if !reader.historical {
                                        reader.dirty = true;
                                        reader.quiet = Instant::now() + Duration::from_millis(100);
                                    }
                                }
                            }
                            "session.inbox.delivery.changed" => {
                                if let Some((inbox_id, delivery)) =
                                    crate::inbox::decode_delivery_changed(&native)
                                {
                                    if let Some(existing) =
                                        reader.inbox.iter_mut().find(|row| row.id == inbox_id)
                                    {
                                        existing.delivery = delivery;
                                    }
                                    reader_inbox_delta(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        crate::inbox::InboxDelta::Delivery {
                                            id: inbox_id,
                                            delivery,
                                        },
                                    )
                                    .await;
                                }
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                            }
                            "session.inbox.delivered" => {
                                let delivered =
                                    crate::inbox::decode_inbox_id(&native).map(|inbox_id| {
                                        let item = reader
                                            .inbox
                                            .iter()
                                            .position(|row| row.id == inbox_id)
                                            .map(|index| reader.inbox.remove(index));
                                        (inbox_id.to_owned(), item)
                                    });
                                if let Some((inbox_id, item)) = delivered {
                                    reader_inbox_delta(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        crate::inbox::InboxDelta::Removed(inbox_id),
                                    )
                                    .await;
                                    if let Some(item) = item
                                        && !reader.historical
                                        && reader.resident.len() < history::MAX_ROWS
                                        && reader.known.insert(item.id.clone())
                                    {
                                        if let Some(created) = item
                                            .created
                                            .or_else(|| native["created"].as_u64())
                                            .filter(|ms| *ms > 0)
                                        {
                                            backend.record_message_created_if_absent(
                                                &item.id, created,
                                            );
                                        }
                                        let row = item.into_message();
                                        if !reader.push_resident_checked(row.clone().into()) {
                                            reader.known.remove(&row.id);
                                        } else {
                                            reader_event(
                                                reading,
                                                reader.generation,
                                                &out,
                                                &wake,
                                                Event::Message(row),
                                            )
                                            .await;
                                        }
                                    }
                                }
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                                if !reader.parked {
                                    reader.dirty = true;
                                    reader.quiet = Instant::now() + Duration::from_millis(100);
                                }
                            }
                            "session.inbox.cancelled" => {
                                let inbox_id = crate::inbox::decode_inbox_id(&native);
                                let was_known =
                                    inbox_id.is_some_and(|id| reader.known.contains(id));
                                if let Some(inbox_id) = inbox_id {
                                    reader.inbox.retain(|row| row.id != inbox_id);
                                    reader_inbox_delta(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        crate::inbox::InboxDelta::Removed(inbox_id.to_owned()),
                                    )
                                    .await;
                                }
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                                if !reader.parked && (was_known || !reader.historical) {
                                    reader.dirty = true;
                                    reader.quiet = Instant::now() + Duration::from_millis(100);
                                }
                            }
                            _ => {
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                            }
                        }
                    } else if let Some(delta) = inbox_delta(kind, &native) {
                        publish(&out, &wake, Event::InboxDelta(delta)).await;
                    }
                    continue;
                }
                if kind == "server.connected" {
                    if reader.active_reader {
                        reader.schedule_inbox_sync(Duration::from_millis(100));
                        if !reader.historical && !reader.parked && v > reader.fence {
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                    }
                    continue;
                }
                match kind {
                    "session.retry.scheduled" => {
                        if let Some(msg) = Backend::extract_error_message(&native["data"]["error"])
                        {
                            backend.set_session_retry(Some(msg));
                        }
                    }
                    "session.execution.failed" => {
                        backend.set_session_retry(None);
                        if let Some(msg) = Backend::extract_error_message(&native["data"]["error"])
                        {
                            if let Some(msg_id) = native["data"]["assistantMessageID"]
                                .as_str()
                                .or_else(|| native["id"].as_str())
                                .filter(|id| history::valid_id(id))
                            {
                                backend.record_message_error(msg_id, msg.clone());
                            }
                            backend.set_pending_execution_error(Some(msg));
                        }
                    }
                    "session.execution.started"
                    | "session.step.started"
                    | "session.step.streamed"
                    | "session.execution.succeeded"
                    | "session.execution.interrupted" => {
                        backend.set_session_retry(None);
                    }
                    _ if kind.starts_with("session.text.")
                        || kind.starts_with("session.reasoning.")
                        || kind.starts_with("session.tool.") =>
                    {
                        backend.set_session_retry(None);
                    }
                    _ => {}
                }
                let waiting_for_tail = reading.is_some() && reader.latest_snapshot_pending();
                if !reader.active_reader
                    || reading.is_some() && reader.historical
                    || waiting_for_tail
                {
                    match kind {
                        "session.step.started" => {
                            reader.execution_settlement = 0;
                            reader.execution_ended_at = None;
                            reader.busy = true;
                            publish(
                                &out,
                                &wake,
                                Event::ObservedRunning {
                                    running: true,
                                    version: v,
                                },
                            )
                            .await;
                        }
                        "session.execution.succeeded"
                        | "session.execution.failed"
                        | "session.execution.interrupted" => {
                            reader.execution_settlement =
                                super::reader::EXECUTION_SETTLEMENT_ATTEMPTS;
                            reader.execution_ended_at =
                                native["created"].as_u64().filter(|&at| at > 0);
                            reader.last_repair_at = None;
                            reader.busy = false;
                            if waiting_for_tail {
                                reader.unpark();
                                reader.dirty = true;
                                reader.quiet = Instant::now();
                            }
                            publish(
                                &out,
                                &wake,
                                Event::ObservedRunning {
                                    running: false,
                                    version: v,
                                },
                            )
                            .await;
                        }
                        "session.tool.success" | "session.tool.failed" if waiting_for_tail => {
                            if let Some((id, call)) = native["data"]["assistantMessageID"]
                                .as_str()
                                .filter(|id| history::valid_id(id))
                                .zip(
                                    native["data"]["id"]
                                        .as_str()
                                        .filter(|id| !id.is_empty() && id.len() <= 256),
                                )
                                && reader.owed_tools.len() < 64
                            {
                                reader
                                    .owed_tools
                                    .entry((id.into(), call.into()))
                                    .or_insert(0);
                            }
                        }
                        "session.shell.started"
                        | "session.shell.ended"
                        | "session.compaction.started"
                            if waiting_for_tail =>
                        {
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        "session.compaction.ended"
                        | "session.compaction.failed"
                        | "session.step.failed"
                            if waiting_for_tail =>
                        {
                            reader.unpark();
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        _ => {}
                    }
                    if !waiting_for_tail {
                        continue;
                    }
                } else if v <= reader.fence || !reader.seen.insert(&native) {
                    continue;
                } else if kind == "session.synthetic" {
                    reader.dirty = true;
                    reader.quiet = Instant::now() + Duration::from_millis(100);
                    if !reader.historical
                        && let Some(Event::Message(row)) = crate::wire::decode_native(&native)
                        && reader.resident.len() < history::MAX_ROWS
                        && reader.known.insert(row.id.clone())
                    {
                        let prior_matches = reader
                            .resident
                            .iter()
                            .filter(|existing| super::reader::same_synthetic_report(existing, &row))
                            .count();
                        if !reader.push_resident_checked(row.clone().into()) {
                            reader.known.remove(&row.id);
                        } else {
                            if !crate::http::filter_hides_task(backend.window_filter().as_deref())
                                && reader.owed_synthetics.len() < 16
                            {
                                reader
                                    .owed_synthetics
                                    .entry(row.id.clone())
                                    .or_insert((0, prior_matches));
                            }
                            reader_event(
                                reading,
                                reader.generation,
                                &out,
                                &wake,
                                Event::Message(row),
                            )
                            .await;
                        }
                    }
                    continue;
                } else if reader.historical {
                    continue;
                } else {
                    let id = native["data"]["assistantMessageID"]
                        .as_str()
                        .unwrap_or_default();
                    let in_overlap = match reader.overlap_fence {
                        Some(cap) if v <= cap => true,
                        Some(_) => {
                            reader.overlap_fence = None;
                            reader.overlap_snapshot_ids.clear();
                            false
                        }
                        None => false,
                    };
                    if in_overlap
                        && matches!(kind, "session.text.delta" | "session.reasoning.delta")
                        && reader.overlap_snapshot_ids.contains(id)
                    {
                        continue;
                    }
                    if reader.streaming_reconcile
                        && reader.dirty
                        && reader.owed_tools.is_empty()
                        && reader.owed_synthetics.is_empty()
                        && reader.owed.is_empty()
                        && reader.execution_settlement == 0
                        && (kind.starts_with("session.text.")
                            || kind.starts_with("session.reasoning.")
                            || kind.starts_with("session.tool.")
                            || kind.starts_with("session.step."))
                    {
                        reader.quiet = Instant::now() + Duration::from_millis(1500);
                    }
                    match kind {
                        "session.step.started" => {
                            reader.execution_settlement = 0;
                            if !reader.inbox.is_empty() || reader.has_inbox_flight() {
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                            }
                            let mut reconciled = false;
                            let turn_start = reader
                                .resident
                                .iter()
                                .rposition(|r| r.role == "user")
                                .map_or(0, |idx| idx + 1);
                            for row in &reader.resident[turn_start..] {
                                if row.id == id {
                                    continue;
                                }
                                for part in &row.parts {
                                    if let content::Part::Tool(tool) = part
                                        && matches!(
                                            tool.status.as_str(),
                                            "pending" | "streaming" | "running"
                                        )
                                        && reader.owed_tools.len() < 64
                                    {
                                        reader
                                            .owed_tools
                                            .entry((row.id.clone(), tool.id.clone()))
                                            .or_insert(0);
                                        reconciled = true;
                                    }
                                }
                            }
                            if reconciled && !reader.dirty {
                                reader.dirty = true;
                                reader.quiet = Instant::now() + Duration::from_millis(100);
                            }
                            if let Some(prior) = reader.resident.iter().find(|row| row.id == id) {
                                if !can_restart(prior) {
                                    if !in_overlap {
                                        reader.schedule_repair();
                                    }
                                    continue;
                                }
                            }
                            if !reader.busy {
                                reader.last_repair_at = None;
                                reader.settlement_reads = 0;
                            }
                            reader.busy = true;
                            if reading.is_some() {
                                publish(
                                    &out,
                                    &wake,
                                    Event::ObservedRunning {
                                        running: true,
                                        version: v,
                                    },
                                )
                                .await;
                            }
                            if let Some(Event::Message(row)) = crate::wire::decode_native(&native) {
                                if let Some(created) = native["time"]["created"]
                                    .as_u64()
                                    .or_else(|| native["created"].as_u64())
                                    .filter(|ms| *ms > 0)
                                {
                                    backend.record_message_created_if_absent(&row.id, created);
                                }
                                if row.role != "user"
                                    && let Some(meta) =
                                        Backend::extract_message_meta(&native["data"])
                                            .or_else(|| Backend::extract_message_meta(&native))
                                {
                                    backend.record_message_meta_if_absent(&row.id, meta);
                                }
                                if reader.known.insert(row.id.clone()) {
                                    if reader.resident.len() >= history::MAX_ROWS {
                                        return Err("resident row budget reached".into());
                                    }
                                    let row_arc: history::Row = row.clone().into();
                                    reader
                                        .totals
                                        .add_assign(history::RowTotals::of_row(&row_arc));
                                    reader.resident.push(row_arc);
                                    debug_assert_eq!(
                                        reader.totals,
                                        history::RowTotals::of_rows(&reader.resident)
                                    );
                                    reader_event(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        Event::Message(row),
                                    )
                                    .await;
                                }
                            }
                        }
                        "session.step.ended" => {
                            if !reader.inbox.is_empty() || reader.has_inbox_flight() {
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                            }
                            if let Some(usage) = content::Usage::decode(&native["data"])
                                && let Some(row) = reader
                                    .resident
                                    .iter_mut()
                                    .find(|row| row.id == id && !row.completed)
                            {
                                Arc::make_mut(row).usage = Some(usage);
                                reader_event(
                                    reading,
                                    reader.generation,
                                    &out,
                                    &wake,
                                    Event::StepUsage(id.into(), usage),
                                )
                                .await;
                            }
                        }
                        "session.text.started" | "session.text.delta" | "session.text.ended" => {
                            let Some(Event::Text(_, event)) = crate::wire::decode_native(&native)
                            else {
                                continue;
                            };
                            let row_idx = reader.resident.iter().rposition(|r| r.id == id);
                            let ordinal = event.ordinal().or_else(|| {
                                row_idx.and_then(|idx| {
                                    reader.resident[idx]
                                        .parts
                                        .iter()
                                        .filter(|p| matches!(p, Part::Text(_)))
                                        .count()
                                        .checked_sub(1)
                                })
                            });
                            let (fit, ok) = match row_idx {
                                Some(idx) => content::apply_text_checked_with_totals(
                                    &mut reader.resident,
                                    &mut reader.totals,
                                    idx,
                                    &event,
                                )?,
                                None => (TextFit::Repair, true),
                            };
                            if ok && event.is_end() {
                                debug_assert_eq!(
                                    reader.totals,
                                    history::RowTotals::of_rows(&reader.resident)
                                );
                            }
                            if !ok {
                                if let Some(ordinal) = ordinal
                                    && (reader.owed.len() < 4096
                                        || reader.owed.contains(&(id.into(), ordinal)))
                                {
                                    reader.owed.insert((id.into(), ordinal));
                                }
                                reader.request_latest_resync();
                            } else {
                                if event.is_end() && fit == TextFit::Applied {
                                    if let Some(ordinal) = ordinal {
                                        reader.owed.remove(&(id.into(), ordinal));
                                    }
                                }
                                if matches!(fit, TextFit::Repair | TextFit::Settlement) {
                                    if let Some(ordinal) = ordinal {
                                        if reader.owed.len() >= 4096
                                            && !reader.owed.contains(&(id.into(), ordinal))
                                        {
                                            return Err("text repair target limit reached".into());
                                        }
                                        reader.owed.insert((id.into(), ordinal));
                                    }
                                }
                                if fit == TextFit::Repair {
                                    reader.schedule_repair();
                                }
                                if matches!(fit, TextFit::Applied | TextFit::Settlement) {
                                    let coalesce_delta =
                                        matches!(&event, content::TextEvent::Delta { .. });
                                    emit_reader_event(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        &mut wake_coalescer,
                                        coalesce_delta,
                                        Event::Text(id.into(), event),
                                    )
                                    .await;
                                }
                            }
                        }
                        "session.reasoning.started"
                        | "session.reasoning.delta"
                        | "session.reasoning.ended" => {
                            let Some(Event::Reasoning(id, event)) =
                                crate::wire::decode_native(&native)
                            else {
                                continue;
                            };
                            let row_idx = reader.resident.iter().rposition(|row| row.id == id);
                            let outcome = row_idx.map_or((TextFit::Repair, true), |idx| {
                                content::apply_reasoning_checked_with_totals(
                                    &mut reader.resident,
                                    &mut reader.totals,
                                    idx,
                                    &event,
                                )
                            });
                            if outcome.1 && matches!(event, content::ReasoningEvent::End { .. }) {
                                debug_assert_eq!(
                                    reader.totals,
                                    history::RowTotals::of_rows(&reader.resident)
                                );
                            }
                            match outcome {
                                (TextFit::Applied, false) => {
                                    reader.request_latest_resync();
                                }
                                (TextFit::Applied, true) => {
                                    let coalesce_delta =
                                        matches!(&event, content::ReasoningEvent::Delta { .. });
                                    emit_reader_event(
                                        reading,
                                        reader.generation,
                                        &out,
                                        &wake,
                                        &mut wake_coalescer,
                                        coalesce_delta,
                                        Event::Reasoning(id, event),
                                    )
                                    .await;
                                }
                                (TextFit::Repair, _) => {
                                    reader.schedule_repair();
                                }
                                _ => {}
                            }
                        }
                        "session.tool.durable" => {}
                        kind if kind.starts_with("session.tool.") => {
                            let row_idx = reader.resident.iter().rposition(|row| row.id == id);
                            let (fit, ok) = row_idx.map_or((content::ToolFit::Repair, true), |i| {
                                content::apply_tool_checked_with_totals(
                                    &mut reader.resident,
                                    &mut reader.totals,
                                    i,
                                    kind,
                                    &native["data"],
                                    native["created"].as_u64(),
                                )
                            });
                            if ok
                                && matches!(
                                    kind,
                                    "session.tool.called"
                                        | "session.tool.success"
                                        | "session.tool.failed"
                                )
                            {
                                debug_assert_eq!(
                                    reader.totals,
                                    history::RowTotals::of_rows(&reader.resident)
                                );
                            }
                            match fit {
                                content::ToolFit::Applied(tool) => {
                                    if kind == "session.tool.called" {
                                        reader.execution_settlement = 0;
                                    }
                                    if !ok {
                                        if matches!(
                                            kind,
                                            "session.tool.success" | "session.tool.failed"
                                        ) && !crate::http::filter_hides_tool(
                                            backend.window_filter().as_deref(),
                                            &tool.name,
                                        ) && history::valid_id(id)
                                            && reader.owed_tools.len() < 64
                                        {
                                            reader
                                                .owed_tools
                                                .entry((id.into(), tool.id.clone()))
                                                .or_insert(0);
                                        }
                                        if !reader.dirty {
                                            reader.dirty = true;
                                            reader.quiet =
                                                Instant::now() + Duration::from_millis(100);
                                        }
                                    } else {
                                        let coalesce_delta = matches!(
                                            kind,
                                            "session.tool.input.delta" | "session.tool.progress"
                                        );
                                        emit_reader_event(
                                            reading,
                                            reader.generation,
                                            &out,
                                            &wake,
                                            &mut wake_coalescer,
                                            coalesce_delta,
                                            Event::Tool(id.into(), tool),
                                        )
                                        .await;
                                    }
                                }
                                content::ToolFit::Settled(tool) => {
                                    let hidden = crate::http::filter_hides_tool(
                                        backend.window_filter().as_deref(),
                                        &tool.name,
                                    );
                                    if !hidden
                                        && history::valid_id(id)
                                        && reader.owed_tools.len() < 64
                                    {
                                        reader
                                            .owed_tools
                                            .entry((id.into(), tool.id.clone()))
                                            .or_insert(0);
                                    }
                                    if ok {
                                        reader_event(
                                            reading,
                                            reader.generation,
                                            &out,
                                            &wake,
                                            Event::Tool(id.into(), tool),
                                        )
                                        .await;
                                    }
                                    if !hidden && !reader.dirty {
                                        reader.dirty = true;
                                        reader.quiet = Instant::now() + Duration::from_millis(100);
                                    }
                                }
                                content::ToolFit::Drop => {}
                                content::ToolFit::Repair => {
                                    if matches!(
                                        kind,
                                        "session.tool.success" | "session.tool.failed"
                                    ) {
                                        let known_call = native["data"]["id"]
                                            .as_str()
                                            .filter(|c| !c.is_empty() && c.len() <= 256)
                                            .filter(|call| {
                                                reader.resident.iter().any(|row| {
                                                    row.id == id
                                                        && row.parts.iter().any(|part| {
                                                            matches!(
                                                                part,
                                                                crate::content::Part::Tool(t)
                                                                    if t.id == *call
                                                            )
                                                        })
                                                })
                                            });
                                        if let Some(call) = known_call
                                            && reader.owed_tools.len() < 64
                                        {
                                            reader
                                                .owed_tools
                                                .entry((id.into(), call.into()))
                                                .or_insert(0);
                                            if !reader.dirty {
                                                reader.dirty = true;
                                                reader.quiet =
                                                    Instant::now() + Duration::from_millis(100);
                                            }
                                        } else {
                                            reader.schedule_repair();
                                        }
                                    } else {
                                        reader.schedule_repair();
                                    }
                                }
                            }
                        }
                        "session.execution.succeeded"
                        | "session.execution.failed"
                        | "session.execution.interrupted" => {
                            reader.terminal = reader.busy;
                            reader.execution_settlement =
                                super::reader::EXECUTION_SETTLEMENT_ATTEMPTS;
                            reader.execution_ended_at =
                                native["created"].as_u64().filter(|&at| at > 0);
                            reader.last_repair_at = None;
                            if !reader.inbox.is_empty() || reader.has_inbox_flight() {
                                reader.schedule_inbox_sync(Duration::from_millis(100));
                            }
                            if reading.is_some() {
                                publish(
                                    &out,
                                    &wake,
                                    Event::ObservedRunning {
                                        running: false,
                                        version: v,
                                    },
                                )
                                .await;
                            }
                            reader.unpark();
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        "session.shell.started" | "session.shell.ended" => {
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        "session.compaction.started" => {
                            reader.streaming_reconcile = false;
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        "session.compaction.ended"
                        | "session.compaction.failed"
                        | "session.step.failed" => {
                            reader.streaming_reconcile = false;
                            reader.unpark();
                            reader.dirty = true;
                            reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if reader
            .next_sync_at(opened, &wire, reading)
            .is_some_and(|at| Instant::now() >= at)
        {
            wake_coalescer.flush_now(&wake);
        }
        let lane = Lane {
            backend: &backend,
            reading,
            rx: &rx,
            wire: &wire,
            out: &out,
            wake: &wake,
        };
        let turn = match reader.sync(&lane, opened, &mut connection_lost).await {
            Err(error) if error.is::<crate::backend::ColdPlacementChanged>() => {
                wire.close_placement();
                wire.cancel();
                close_and_reject_queued(
                    &pending_commands,
                    &rx,
                    &forward_done,
                    &out,
                    &wake,
                    (&backend.session, epoch),
                )
                .await;
                publish(
                    &out,
                    &wake,
                    Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                        workspace_id: backend.workspace.clone(),
                        session_id: backend.session.clone(),
                    }),
                )
                .await;
                return Err(error);
            }
            result => result?,
        };
        match turn {
            Turn::Stop => {
                wire.cancel();
                close_and_reject_queued(
                    &pending_commands,
                    &rx,
                    &forward_done,
                    &out,
                    &wake,
                    (&backend.session, epoch),
                )
                .await;
                return Ok(());
            }
            Turn::AuthenticationExpired => {
                finish_authentication_required(
                    &pending_commands,
                    &rx,
                    &forward_done,
                    &out,
                    &wake,
                    (&backend, epoch),
                    true,
                    pending_shells,
                )
                .await;
                return Ok(());
            }
            Turn::Process | Turn::Next => {}
        }
        if reader.parked {
            stream_gap = false;
        }
        if opened
            && wire.upstream.load(SeqCst)
            && (!reader.active_reader || reader.historical || (!reader.dirty && !reader.parked))
        {
            attempts = 0;
            stream_gap = false;
        }
        reader.maybe_start_inbox(epoch, &backend, reading, &wire, opened, &inbox_tx);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn reader_stop_refuses_commands_on_both_admission_queues() {
    let (commands_tx, commands) = crate::bounded(2);
    let (forward_tx, forward_rx) = crate::bounded(2);
    let (finished, forward_done) = crate::bounded(1);
    let (out, events) = crate::bounded(4);
    let wake: crate::Wake = Arc::new(|| {});
    let prompt = |id: &str| {
        Command::Prompt(crate::prompt::Prompt {
            id: Some(id.to_owned()),
            text: "not yet sent".into(),
            ..Default::default()
        })
    };
    forward_tx
        .try_send(Input::Command(prompt("forwarded")))
        .unwrap();
    commands_tx.try_send(prompt("queued")).unwrap();
    drop(finished);
    futures_lite::future::block_on(close_and_reject_queued(
        &commands,
        &forward_rx,
        &forward_done,
        &out,
        &wake,
        ("ses_active", 1),
    ));
    for id in ["forwarded", "queued"] {
        assert!(matches!(events.try_recv().unwrap(),
            Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Rejected } if attempted == id
        ));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn close_drains_inbox_and_waits_for_an_admitted_shell_receipt() {
    futures_lite::future::block_on(async {
        let (tx, rx) = crate::bounded(2);
        let (out, events) = crate::bounded(4);
        let wake: crate::Wake = Arc::new(|| {});
        tx.try_send(Input::Native(
            1,
            0,
            0,
            serde_json::json!({
                "type":"session.inbox.cancelled",
                "data":{"sessionID":"ses_active","inboxID":"msg_prompt"},
            }),
        ))
        .unwrap();
        futures_lite::future::zip(
            settle_departing_transport(
                &rx,
                std::future::ready(()),
                ["msg_shell".into()].into(),
                &out,
                &wake,
                ("ses_active", 1),
            ),
            async {
                assert!(matches!(events.recv().await.unwrap(),
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)) if id == "msg_prompt"
                ));
                tx.send(Input::ShellSettled(
                    1,
                    "msg_shell".into(),
                    receipts::ShellSettlement::Outcome(PromptOutcome::Confirmed(
                        "msg_shell".into(),
                    )),
                ))
                .await
                .unwrap();
            },
        )
        .await;
        assert!(matches!(events.try_recv().unwrap(),
            Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Confirmed(_) }
            if attempted == "msg_shell"
        ));
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn auth_close_preserves_inbox_evidence_for_the_current_session_and_epoch() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "ses_active".into();
    let (_command, commands) = crate::bounded(1);
    let (tx, rx) = crate::bounded(4);
    let (finished, forward_done) = crate::bounded(1);
    let (out, events) = crate::bounded(4);
    let wake: crate::Wake = Arc::new(|| {});
    for (epoch, session, id) in [
        (1, "ses_active", "msg_stale"),
        (2, "ses_other", "msg_foreign"),
        (2, "ses_active", "msg_accepted"),
    ] {
        tx.try_send(Input::Native(
            epoch,
            1,
            0,
            serde_json::json!({
                "type": "session.inbox.cancelled",
                "data": {"sessionID":session, "inboxID":id},
            }),
        ))
        .unwrap();
    }
    drop(finished);
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            futures_lite::future::zip(
            finish_authentication_required(
                &commands,
                &rx,
                &forward_done,
                &out,
                &wake,
                (&backend, 2),
                true,
                ["msg_shell".into()].into(),
            ),
            async {
                assert!(matches!(events.recv().await.unwrap(),
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)) if id == "msg_accepted"
                ));
                tx.send(Input::ShellSettled(
                    2,
                    "msg_shell".into(),
                    receipts::ShellSettlement::AuthExpired {
                        outcome: PromptOutcome::Rejected,
                    },
                ))
                .await
                .unwrap();
            },
        )
        .await;
        });
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::PromptAcknowledged { attempted, outcome: PromptOutcome::Rejected } if attempted == "msg_shell"
    ));
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::AuthenticationRequired(_)
    ));
    assert!(events.is_empty());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn wake_coalescer_preserves_first_token_coalesces_burst_at_60hz_and_flushes_terminals() {
    use std::sync::atomic::AtomicUsize;

    let wakes = Arc::new(AtomicUsize::new(0));
    let wake_count = wakes.clone();
    let wake: crate::Wake = Arc::new(move || {
        wake_count.fetch_add(1, SeqCst);
    });
    let mut coalescer = WakeCoalescer::default();
    let t0 = Instant::now();

    // First token wakes immediately (0 ms latency).
    assert!(coalescer.should_wake_now(t0));
    assert!(coalescer.deadline().is_none());

    // Subsequent rapid deltas inside the 16 ms window are coalesced.
    for ms in 1..16 {
        assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(ms)));
        assert_eq!(coalescer.deadline(), Some(t0 + DELTA_WAKE_INTERVAL));
    }
    assert!(!coalescer.flush_if_due(t0 + Duration::from_millis(15), &wake));
    assert_eq!(wakes.load(SeqCst), 0);

    // At 16 ms, one coalesced wake fires.
    assert!(coalescer.flush_if_due(t0 + DELTA_WAKE_INTERVAL, &wake));
    assert_eq!(wakes.load(SeqCst), 1);
    assert!(coalescer.deadline().is_none());

    // Another burst followed by a terminal event flushes immediately and resets first-token window.
    assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(18)));
    assert!(!coalescer.should_wake_now(t0 + Duration::from_millis(20)));
    assert!(coalescer.flush_now(&wake));
    assert_eq!(wakes.load(SeqCst), 2);
    assert!(coalescer.deadline().is_none());

    // After terminal flush, the next stream's very first delta wakes immediately again.
    assert!(coalescer.should_wake_now(t0 + Duration::from_millis(21)));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn reader_event_deferred_coalesces_when_space_available_and_wakes_on_backpressure() {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

    futures_lite::future::block_on(async {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let wake: crate::Wake = Arc::new(move || {
            wake_count.fetch_add(1, SeqCst);
        });
        let (out_tx, _out_rx) = crate::bounded(4);
        let (events_tx, events_rx) = crate::bounded(3);
        let (_demand, observer) = super::demand::open();
        let reading = ReadingLane {
            demand: observer,
            events: events_tx,
            connection: Arc::new(AtomicU64::new(1)),
            revoked: Arc::new(AtomicBool::new(false)),
            on_session_deleted: None,
        };
        for i in 0..3 {
            let (ok, woke_now) = reader_event_deferred(
                Some(&reading),
                0,
                &out_tx,
                &wake,
                Event::Text(
                    "m1".into(),
                    content::TextEvent::Delta {
                        ordinal: Some(0),
                        text: format!("tok{i}"),
                    },
                ),
            )
            .await;
            assert!(ok);
            assert!(
                !woke_now,
                "buffered deltas must not wake while channel has room"
            );
        }
        assert_eq!(wakes.load(SeqCst), 0);

        // 4th send hits channel capacity -> must wake consumer immediately and deliver once drained.
        let send_4 = reader_event_deferred(
            Some(&reading),
            0,
            &out_tx,
            &wake,
            Event::Text(
                "m1".into(),
                content::TextEvent::Delta {
                    ordinal: Some(0),
                    text: "tok3".into(),
                },
            ),
        );
        let drain_one = async {
            let _ = events_rx.recv().await.unwrap();
        };
        let ((ok, woke_now), ()) = futures_lite::future::zip(send_4, drain_one).await;
        assert!(ok);
        assert!(
            woke_now,
            "full bounded channel must wake immediately to prevent stalls"
        );
        assert!(wakes.load(SeqCst) >= 1);
    });
}
