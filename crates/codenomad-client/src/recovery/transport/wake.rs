//! Wake coalescing, deferred reader event emission, and command rejection helpers.
use super::super::{
    ReadingLane,
    reader::{reader_event, reader_event_deferred},
};
use crate::{
    Sender,
    runtime::Instant,
    transport::{Command, Event, PromptOutcome, publish},
};
use std::time::Duration;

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

pub(super) async fn emit_reader_event(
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

pub(super) async fn reject_command(command: Command, out: &Sender<Event>, wake: &crate::Wake) {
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
        reject_attempt(attempted, out, wake).await;
    }
}

pub(super) async fn reject_attempt(attempted: String, out: &Sender<Event>, wake: &crate::Wake) {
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

pub(super) fn inbox_delta(
    kind: &str,
    native: &serde_json::Value,
) -> Option<crate::inbox::InboxDelta> {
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
