//! Input multiplexing and terminal settlement/rejection of in-flight commands and shells.
use super::super::{
    Input, ReadingLane,
    reader::{InboxReply, SyncReply},
    receipts,
};
use super::wake::{inbox_delta, reject_attempt, reject_command};
use crate::{
    Receiver, Sender,
    backend::Backend,
    runtime::{self, Instant},
    transport::{Command, Event, publish},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

// The worker and terminal shutdown compete for the same right to leave preparation.
pub(super) type PendingShells = HashMap<String, Arc<AtomicBool>>;

pub(super) async fn settle_on_close(
    input: Input,
    out: &Sender<Event>,
    wake: &crate::Wake,
    scope: (&str, u64),
    pending_shells: &mut PendingShells,
) {
    match input {
        Input::Command(command) => reject_command(command, out, wake).await,
        Input::ShellSettled(_, attempted, settlement) => {
            pending_shells.remove(&attempted);
            let outcome = match settlement {
                receipts::ShellSettlement::Outcome(outcome)
                | receipts::ShellSettlement::AuthExpired { outcome, .. } => outcome,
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

pub(super) async fn close_and_reject_queued(
    commands: &Receiver<Command>,
    rx: &Receiver<Input>,
    forward_done: &Receiver<()>,
    out: &Sender<Event>,
    wake: &crate::Wake,
    scope: (&str, u64),
    mut pending_shells: PendingShells,
) {
    // Close admission before draining so no caller can enqueue after revocation starts.
    commands.close();
    loop {
        while let Ok(queued) = rx.try_recv() {
            settle_on_close(queued, out, wake, scope, &mut pending_shells).await;
        }
        if forward_done.is_closed() {
            break;
        }
        if let Some(queued) = runtime::recv_timeout(rx, Duration::from_millis(5)).await {
            settle_on_close(queued, out, wake, scope, &mut pending_shells).await;
        }
    }
    while let Ok(queued) = rx.try_recv() {
        settle_on_close(queued, out, wake, scope, &mut pending_shells).await;
    }
    while let Ok(command) = commands.try_recv() {
        reject_command(command, out, wake).await;
    }
    for (attempted, preparing) in pending_shells {
        if preparing.swap(false, SeqCst) {
            reject_attempt(attempted, out, wake).await;
        }
    }
}

pub(super) async fn settle_departing_transport(
    rx: &Receiver<Input>,
    producers_done: impl std::future::Future<Output = ()>,
    mut pending_shells: PendingShells,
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
        settle_on_close(input, out, wake, scope, &mut pending_shells).await;
    }
}

pub(super) async fn finish_authentication_required(
    commands: &Receiver<Command>,
    rx: &Receiver<Input>,
    forward_done: &Receiver<()>,
    out: &Sender<Event>,
    wake: &crate::Wake,
    (backend, epoch): (&Backend, u64),
    confirmed: bool,
    pending_shells: PendingShells,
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

pub(in super::super) async fn next_input(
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

pub(in super::super) const MAX_RX_BURST_BEFORE_INBOX: u8 = 8;

pub(in super::super) enum Selected {
    Input(Option<Input>),
    Inbox(InboxReply),
    Sync(SyncReply),
}

pub(in super::super) async fn select_input(
    rx: &Receiver<Input>,
    inbox_rx: &Receiver<InboxReply>,
    sync_rx: &Receiver<SyncReply>,
    rx_burst: &mut u8,
    reading: Option<&ReadingLane>,
    generation: u64,
    active_reader: bool,
    deadline: Option<Instant>,
) -> Selected {
    if *rx_burst >= MAX_RX_BURST_BEFORE_INBOX {
        if let Ok(reply) = inbox_rx.try_recv() {
            *rx_burst = 0;
            return Selected::Inbox(reply);
        }
        if let Ok(reply) = sync_rx.try_recv() {
            *rx_burst = 0;
            return Selected::Sync(reply);
        }
    }
    if let Ok(input) = rx.try_recv() {
        if !inbox_rx.is_empty() || !sync_rx.is_empty() {
            *rx_burst = rx_burst.saturating_add(1);
        } else {
            *rx_burst = 0;
        }
        return Selected::Input(Some(input));
    }
    if let Ok(reply) = inbox_rx.try_recv() {
        *rx_burst = 0;
        return Selected::Inbox(reply);
    }
    if let Ok(reply) = sync_rx.try_recv() {
        *rx_burst = 0;
        return Selected::Sync(reply);
    }
    *rx_burst = 0;
    let selected = futures_lite::future::or(
        async {
            Selected::Input(next_input(rx, reading, generation, active_reader, deadline).await)
        },
        futures_lite::future::or(
            async {
                match inbox_rx.recv().await {
                    Ok(reply) => Selected::Inbox(reply),
                    Err(_) => std::future::pending().await,
                }
            },
            async {
                match sync_rx.recv().await {
                    Ok(reply) => Selected::Sync(reply),
                    Err(_) => std::future::pending().await,
                }
            },
        ),
    )
    .await;
    if matches!(selected, Selected::Input(Some(_))) && (!inbox_rx.is_empty() || !sync_rx.is_empty())
    {
        *rx_burst = 1;
    }
    selected
}
