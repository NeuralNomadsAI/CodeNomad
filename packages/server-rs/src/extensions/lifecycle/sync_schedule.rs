//! Adaptive scheduling for the plugin lease sync task: sleeps without polling when no
//! installations are registered, polls at 100 ms only while awaiting `.ready` markers within
//! `READY_WAIT`, and backs off to `PRESENCE_INTERVAL` (2 s) once settled.
use std::{future::Future, time::Duration};

use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{PRESENCE_INTERVAL, READY_WAIT};

pub(super) const READY_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Computes how long the lease sync loop should sleep before its next periodic tick.
pub(super) fn next_sync_wait(
    now: Instant,
    last_renewed: Instant,
    has_installations: bool,
    checking_ready: bool,
) -> Option<Duration> {
    if !has_installations {
        return None;
    }
    let until_renew = (last_renewed + PRESENCE_INTERVAL).saturating_duration_since(now);
    if checking_ready { Some(until_renew.min(READY_POLL_INTERVAL)) } else { Some(until_renew) }
}

pub(super) fn checking_ready<'a>(
    installations: impl IntoIterator<Item = (Instant, &'a [bool])>,
    now: Instant,
) -> bool {
    installations
        .into_iter()
        .any(|(since, ready)| now.saturating_duration_since(since) <= READY_WAIT && ready.iter().any(|r| !*r))
}

pub(super) async fn run_sync_loop<F, Fut>(
    stop: CancellationToken,
    wake: &Notify,
    schedule_state: impl Fn() -> (bool, bool),
    mut run_sync: F,
) where
    F: FnMut(bool) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut renewed = Instant::now();
    while !stop.is_cancelled() {
        let sync_now = wake.notified();
        tokio::pin!(sync_now);
        sync_now.as_mut().enable();
        let (has_installations, checking_ready) = schedule_state();
        let wait = next_sync_wait(Instant::now(), renewed, has_installations, checking_ready);
        let woke = match wait {
            Some(delay) => {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = sync_now => true,
                    _ = tokio::time::sleep(delay) => false,
                }
            }
            None => {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = sync_now => true,
                }
            }
        };
        let (has_now, checking_now) = schedule_state();
        if !has_now {
            continue;
        }
        let renew = renewed.elapsed() >= PRESENCE_INTERVAL;
        if renew {
            renewed = Instant::now();
        }
        if woke || renew || checking_now {
            run_sync(renew).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn sync_schedule_parks_when_empty_and_backs_off_to_presence_interval_when_settled() {
        let start = Instant::now();
        assert_eq!(
            next_sync_wait(start, start, false, false),
            None,
            "idle lifecycle with zero installations must not arm a periodic timer"
        );
        assert_eq!(
            next_sync_wait(start, start, true, true),
            Some(READY_POLL_INTERVAL),
            "pending .ready markers within READY_WAIT poll every 100 ms"
        );
        assert_eq!(
            next_sync_wait(start, start, true, false),
            Some(PRESENCE_INTERVAL),
            "settled installations must sleep the full PRESENCE_INTERVAL instead of spinning at 10 Hz"
        );
        assert_eq!(
            next_sync_wait(start + Duration::from_millis(1950), start, true, true),
            Some(Duration::from_millis(50)),
            "ready polling never overshoots the renewal deadline"
        );
        assert_eq!(
            next_sync_wait(start + PRESENCE_INTERVAL + Duration::from_millis(50), start, true, false),
            Some(Duration::ZERO),
            "overdue renewal fires immediately without underflow"
        );
        assert!(checking_ready([(start, &[false][..])], start + Duration::from_secs(1)));
        assert!(!checking_ready([(start, &[true][..])], start + Duration::from_secs(1)));
        assert!(!checking_ready([(start, &[false][..])], start + READY_WAIT + Duration::from_millis(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn run_sync_loop_sleeps_without_10hz_spin_when_settled_and_wakes_immediately_on_notify() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        };

        let stop = CancellationToken::new();
        let wake = Arc::new(Notify::new());
        let has_install = Arc::new(AtomicBool::new(false));
        let checking = Arc::new(AtomicBool::new(false));
        let sync_calls = Arc::new(AtomicUsize::new(0));
        let renew_calls = Arc::new(AtomicUsize::new(0));

        let task = tokio::spawn({
            let stop = stop.clone();
            let wake = Arc::clone(&wake);
            let has_install = Arc::clone(&has_install);
            let checking = Arc::clone(&checking);
            let sync_calls = Arc::clone(&sync_calls);
            let renew_calls = Arc::clone(&renew_calls);
            async move {
                run_sync_loop(
                    stop,
                    &wake,
                    || (has_install.load(SeqCst), checking.load(SeqCst)),
                    |renew| {
                        let sync_calls = Arc::clone(&sync_calls);
                        let renew_calls = Arc::clone(&renew_calls);
                        async move {
                            sync_calls.fetch_add(1, SeqCst);
                            if renew {
                                renew_calls.fetch_add(1, SeqCst);
                            }
                        }
                    },
                )
                .await;
            }
        });

        let yield_few = || async {
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        };

        // 1. With no installations, advancing 10 s triggers zero syncs.
        yield_few().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        yield_few().await;
        assert_eq!(sync_calls.load(SeqCst), 0, "empty lifecycle must perform zero idle ticks");

        // 2. Registering a settled installation and notifying wakes immediately once, then sleeps 2 s.
        has_install.store(true, SeqCst);
        wake.notify_one();
        yield_few().await;
        assert_eq!(sync_calls.load(SeqCst), 1);

        // Advancing 1.9 s must trigger zero extra ticks (previously 19 ticks at 100 ms!).
        tokio::time::advance(Duration::from_millis(1900)).await;
        yield_few().await;
        assert_eq!(sync_calls.load(SeqCst), 1, "settled lifecycle must not wake at 100 ms");

        // Crossing the 2 s presence renewal interval triggers exactly one renewal tick.
        tokio::time::advance(Duration::from_millis(150)).await;
        yield_few().await;
        assert_eq!(sync_calls.load(SeqCst), 2);
        assert_eq!(renew_calls.load(SeqCst), 2);

        // Explicit notify (memory toggle / panel scripts change) wakes immediately before the next 2 s tick.
        wake.notify_one();
        yield_few().await;
        assert_eq!(sync_calls.load(SeqCst), 3);
        assert_eq!(renew_calls.load(SeqCst), 2, "notify wake before 2 s must not force premature renewal");

        stop.cancel();
        task.await.unwrap();
    }
}
