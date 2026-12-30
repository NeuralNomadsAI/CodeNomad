//! Pure scheduling, settlement backoff, and inbox-repair decisions for `Reader`.
use crate::runtime::Instant;
use std::{collections::HashMap, time::Duration};

pub(in crate::recovery) const SETTLEMENT_BACKOFF_MS: [u64; 6] = [100, 200, 400, 800, 1600, 2500];
pub(in crate::recovery) const EXECUTION_SETTLEMENT_ATTEMPTS: u8 =
    SETTLEMENT_BACKOFF_MS.len() as u8 + 1;
pub(super) const READ_RETRY_BACKOFF_MS: [u64; 4] = [150, 300, 600, 1200];
pub(in crate::recovery) const REPAIR_COOLDOWN: Duration = Duration::from_millis(750);

pub(in crate::recovery) fn settlement_delay(attempt: u8) -> Option<Duration> {
    attempt
        .checked_sub(1)
        .and_then(|idx| SETTLEMENT_BACKOFF_MS.get(usize::from(idx)))
        .map(|&ms| Duration::from_millis(ms))
}

/// Computes the next quiet deadline for a scheduled repair respecting `REPAIR_COOLDOWN`.
/// Returns `None` when the reader is already dirty and not overriding a streaming reconcile.
pub(super) fn compute_repair_target(
    now: Instant,
    last_repair_at: Option<Instant>,
    dirty: bool,
    was_reconcile: bool,
) -> Option<Instant> {
    if dirty && !was_reconcile {
        return None;
    }
    let soon = now + Duration::from_millis(100);
    Some(match last_repair_at {
        Some(last) => (last + REPAIR_COOLDOWN).max(soon),
        None => soon,
    })
}

/// Advances settlement retry counters for running execution, unsettled tools, and owed synthetics,
/// returning the earliest backoff delay required for the next reconciliation pass.
pub(super) fn advance_settlement_retries(
    execution_settlement: &mut u8,
    page_running: bool,
    owed_tools: &mut HashMap<(String, String), u8>,
    owed_synthetics: &mut HashMap<String, (u8, usize)>,
) -> Option<Duration> {
    let mut retry_delay: Option<Duration> = None;
    let mut schedule = |delay: Duration| {
        retry_delay = Some(retry_delay.map_or(delay, |best| best.min(delay)));
    };
    if *execution_settlement > 0 && page_running {
        *execution_settlement -= 1;
        if *execution_settlement > 0 {
            let attempt = EXECUTION_SETTLEMENT_ATTEMPTS.saturating_sub(*execution_settlement);
            if let Some(delay) = settlement_delay(attempt) {
                schedule(delay);
            }
        }
    }
    if !owed_tools.is_empty() {
        let mut max_attempt = 0u8;
        owed_tools.retain(|_, attempts| {
            *attempts = attempts.saturating_add(1);
            if settlement_delay(*attempts).is_some() {
                max_attempt = max_attempt.max(*attempts);
                true
            } else {
                false
            }
        });
        if !owed_tools.is_empty()
            && let Some(delay) = settlement_delay(max_attempt)
        {
            schedule(delay);
        }
    }
    if !owed_synthetics.is_empty() {
        let mut max_attempt = 0u8;
        owed_synthetics.retain(|_, (attempts, _)| {
            *attempts = attempts.saturating_add(1);
            if settlement_delay(*attempts).is_some() {
                max_attempt = max_attempt.max(*attempts);
                true
            } else {
                false
            }
        });
        if !owed_synthetics.is_empty()
            && let Some(delay) = settlement_delay(max_attempt)
        {
            schedule(delay);
        }
    }
    retry_delay
}

/// Updates the bounded inbox overlap-repair counter and returns whether history must refresh.
pub(super) fn decide_inbox_overlap_repair(
    disappeared: bool,
    overlaps_resident: bool,
    overlap_repairs: &mut u8,
) -> bool {
    let mut need_history = disappeared;
    if overlaps_resident {
        if *overlap_repairs < 2 {
            *overlap_repairs += 1;
            need_history = true;
        }
    } else {
        *overlap_repairs = 0;
    }
    need_history
}

/// Advances inbox read retry count and returns the retry delay while within the 3-retry budget.
pub(super) fn next_inbox_retry_delay(retries: &mut u8) -> Option<Duration> {
    *retries = retries.saturating_add(1);
    (*retries <= 3).then(|| Duration::from_millis(200 * u64::from(*retries)))
}

#[derive(Clone, Copy)]
pub(super) struct SyncScheduleInput {
    pub(super) active_reader: bool,
    pub(super) demand_closed: bool,
    pub(super) dirty: bool,
    pub(super) parked: bool,
    pub(super) awaiting_anchor: bool,
    pub(super) opened: bool,
    pub(super) upstream: bool,
    pub(super) stream_closed: bool,
    pub(super) placement_changed: bool,
    pub(super) historical: bool,
    pub(super) has_flight: bool,
}

pub(super) fn can_start_sync(input: SyncScheduleInput) -> bool {
    input.active_reader
        && !input.demand_closed
        && input.dirty
        && !input.parked
        && !input.awaiting_anchor
        && input.opened
        && input.upstream
        && !input.stream_closed
        && !input.placement_changed
        && !input.historical
        && !input.has_flight
}

#[derive(Clone, Copy)]
pub(super) struct InboxScheduleInput {
    pub(super) active_reader: bool,
    pub(super) demand_closed: bool,
    pub(super) inbox_dirty: bool,
    pub(super) inbox_supported: bool,
    pub(super) opened: bool,
    pub(super) upstream: bool,
    pub(super) stream_closed: bool,
    pub(super) placement_changed: bool,
    pub(super) applied_caught_up: bool,
    pub(super) has_flight: bool,
}

pub(super) fn can_start_inbox_sync(input: InboxScheduleInput) -> bool {
    input.active_reader
        && !input.demand_closed
        && input.inbox_dirty
        && input.inbox_supported
        && input.opened
        && input.upstream
        && !input.stream_closed
        && !input.placement_changed
        && input.applied_caught_up
        && !input.has_flight
}
