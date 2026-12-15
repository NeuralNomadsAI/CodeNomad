//! Reading lane identity and generation-fenced event publication helpers.
use super::super::demand;
use crate::{
    Sender,
    transport::{Event, publish},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
};

pub struct ReadingLane {
    pub demand: demand::Observer,
    pub events: Sender<(u64, u64, Event)>,
    pub connection: Arc<AtomicU64>,
    pub on_session_deleted: Option<Arc<dyn Fn() + Send + Sync>>,
    pub revoked: Arc<AtomicBool>,
}

impl ReadingLane {
    pub(in crate::recovery) fn invalidate_connection(reading: Option<&Self>) {
        if let Some(reading) = reading {
            reading.connection.fetch_add(1, SeqCst);
        }
    }
}

pub(in crate::recovery) async fn reader_inbox_delta(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    delta: crate::inbox::InboxDelta,
) -> bool {
    let Some(reading) = reading else {
        return publish(out, wake, Event::InboxDelta(delta)).await;
    };
    let connection = reading.connection.load(SeqCst);
    let delivered = futures_lite::future::race(
        async {
            reading.demand.changed_after(generation).await;
            None
        },
        async {
            Some(
                reading
                    .events
                    .send((generation, connection, Event::InboxDelta(delta.clone())))
                    .await
                    .is_ok(),
            )
        },
    )
    .await;
    match delivered {
        Some(true) => {
            wake();
            true
        }
        Some(false) => false,
        None => publish(out, wake, Event::InboxDelta(delta)).await,
    }
}

pub(in crate::recovery) async fn reader_event(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    event: Event,
) -> bool {
    let Some(reading) = reading else {
        return publish(out, wake, event).await;
    };
    let connection = reading.connection.load(SeqCst);
    futures_lite::future::race(
        async {
            reading.demand.changed_after(generation).await;
            true
        },
        async {
            if reading
                .events
                .send((generation, connection, event))
                .await
                .is_err()
            {
                return false;
            }
            wake();
            true
        },
    )
    .await
}

/// Enqueues a streaming delta without immediately calling `wake()` when channel capacity allows.
/// Returns `(ok, woke_now)`; if the bounded channel is full, wakes immediately to prevent backpressure stalls.
pub(in crate::recovery) async fn reader_event_deferred(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    event: Event,
) -> (bool, bool) {
    let Some(reading) = reading else {
        return match out.try_send(event) {
            Ok(()) => (true, false),
            Err(async_channel::TrySendError::Full(event)) => {
                wake();
                (publish(out, wake, event).await, true)
            }
            Err(async_channel::TrySendError::Closed(_)) => (false, false),
        };
    };
    let connection = reading.connection.load(SeqCst);
    match reading.events.try_send((generation, connection, event)) {
        Ok(()) => (true, false),
        Err(async_channel::TrySendError::Full((generation, connection, event))) => {
            wake();
            let ok = futures_lite::future::race(
                async {
                    reading.demand.changed_after(generation).await;
                    true
                },
                async {
                    if reading
                        .events
                        .send((generation, connection, event))
                        .await
                        .is_err()
                    {
                        return false;
                    }
                    wake();
                    true
                },
            )
            .await;
            (ok, true)
        }
        Err(async_channel::TrySendError::Closed(_)) => (false, false),
    }
}
