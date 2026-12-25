//! Per-view lease renewal and relay command-polling tasks.
use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::{Notify, watch};

use codenomad_client::{
    Receiver, Wake, bounded,
    http::random_uuid_v4,
    native_browser::{
        HoldState, answer_native_browser_request, hold_native_browser, next_native_browser_request,
        release_native_browser,
    },
};

use super::super::native_browser_bridge::Delivery;
use super::{Active, Answer, ViewHold, same_target};
use crate::{backend::Backend, platform};

pub(super) const RENEW: Duration = Duration::from_secs(15);
/// While the user keeps acting in a conversation, how often the server hears of it.
const WATCHED_STEP: Duration = Duration::from_secs(5);
const SERVE_RETRY_BASE: Duration = Duration::from_millis(500);
const SERVE_RETRY_MAX: Duration = Duration::from_secs(32);

pub(super) fn hold_retry_delay(renew: Duration, consecutive_errors: u32) -> Duration {
    let factor = 1u32 << consecutive_errors.saturating_sub(1).min(2);
    renew.saturating_mul(factor)
}

pub(super) fn serve_retry_delay(consecutive_errors: u32) -> Duration {
    SERVE_RETRY_BASE
        .saturating_mul(1u32 << consecutive_errors.min(6))
        .min(SERVE_RETRY_MAX)
}

fn worth_sending(sent: &HoldState, next: &HoldState) -> bool {
    let watched = match (sent.watched, next.watched) {
        (Some(sent), Some(next)) => next.saturating_duration_since(sent) >= WATCHED_STEP,
        (sent, next) => sent.is_some() != next.is_some(),
    };
    watched
        || (sent.idle, sent.has_preview, &sent.page) != (next.idle, next.has_preview, &next.page)
}

/// What the lease task shares with the window and with its command poll.
pub(super) struct Link {
    pub(super) status: watch::Receiver<HoldState>,
    pub(super) answer: watch::Sender<Answer>,
    /// The server asks for a renewal: something changed on another computer.
    pub(super) renew: Arc<Notify>,
    pub(super) wake: Wake,
}

impl ViewHold {
    pub(super) fn sync(
        &mut self,
        desired: Option<Backend>,
        delivery: Option<Delivery>,
        status: HoldState,
        wake: &Wake,
    ) {
        if let Some((active, _)) = self
            .0
            .as_ref()
            .zip(desired.as_ref())
            .filter(|(active, desired)| same_target(&active.backend, desired))
        {
            active.status.send_if_modified(|previous| {
                let send = worth_sending(previous, &status);
                if send {
                    *previous = status;
                }
                send
            });
            return;
        }
        self.0.take();
        if let Some(backend) = desired
            && let Ok(id) = random_uuid_v4()
        {
            let (stop, stopped) = bounded(1);
            let (completed, done) = bounded(1);
            let (status, current) = watch::channel(status);
            let (answered, answer) = watch::channel(Answer::default());
            let link = Link {
                status: current,
                answer: answered,
                renew: Arc::default(),
                wake: wake.clone(),
            };
            let connection = backend.clone();
            platform::spawn(async move {
                let channel = delivery.map(|delivery| {
                    let (connection, id, stopped) =
                        (connection.clone(), id.clone(), stopped.clone());
                    let renew = link.renew.clone();
                    tokio::spawn(async move {
                        serve(&connection, &id, stopped, Some(delivery), &renew).await
                    })
                });
                maintain(&connection, &id, stopped, RENEW, link).await;
                if let Some(channel) = channel {
                    channel.abort();
                }
                let _ = completed.try_send(());
            });
            self.0 = Some(Active {
                backend,
                status,
                answer,
                recent_until: None,
                stop,
                done,
            });
        }
    }
}

pub(super) async fn serve(
    backend: &Backend,
    id: &str,
    stopped: Receiver<()>,
    delivery: Option<Delivery>,
    renew: &Notify,
) {
    let mut consecutive_errors: u32 = 0;
    while !stopped.is_closed() {
        match next_native_browser_request(backend, id).await {
            Ok(Some(command)) if !stopped.is_closed() => {
                consecutive_errors = 0;
                if command["renew"] == true {
                    renew.notify_one();
                } else if let (Some(request), Some(delivery)) = (command["id"].as_str(), &delivery)
                {
                    let result = delivery
                        .from_relay(backend, &command, stopped.clone())
                        .await;
                    if !stopped.is_closed() {
                        let _ = answer_native_browser_request(backend, id, request, result).await;
                    }
                }
            }
            Ok(_) => {
                consecutive_errors = 0;
            }
            Err(_) => {
                let delay = serve_retry_delay(consecutive_errors);
                consecutive_errors = consecutive_errors.saturating_add(1);
                if tokio::time::timeout(delay, stopped.recv()).await.is_ok() {
                    break;
                }
            }
        }
    }
}

pub(super) async fn maintain(
    backend: &Backend,
    id: &str,
    stopped: Receiver<()>,
    renew: Duration,
    mut link: Link,
) {
    if stopped.is_closed() {
        return;
    }
    let mut consecutive_errors: u32 = 0;
    loop {
        let state = link.status.borrow_and_update().clone();
        if let Ok(elsewhere) = hold_native_browser(backend, id, &state).await {
            consecutive_errors = 0;
            let answer = Answer {
                opened: state.page.map(|page| page.opened),
                elsewhere,
            };
            let changed = link.answer.send_if_modified(|previous| {
                let changed = *previous != answer;
                *previous = answer;
                changed
            });
            if changed {
                (link.wake)();
            }
        } else {
            consecutive_errors = consecutive_errors.saturating_add(1);
        }
        let next = tokio::time::Instant::now() + hold_retry_delay(renew, consecutive_errors);
        // Finish a sent PUT before DELETE so a slow renewal cannot resurrect a retired view.
        // Polled in this order (stop, status, asked renewal, timer); rune-app's tokio has no `macros` feature.
        let mut stop = std::pin::pin!(stopped.recv());
        let mut changed = std::pin::pin!(link.status.changed());
        let mut asked = std::pin::pin!(link.renew.notified());
        let mut sleep = std::pin::pin!(tokio::time::sleep_until(next));
        let release = std::future::poll_fn(|cx| {
            if stop.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            if let Poll::Ready(changed) = changed.as_mut().poll(cx) {
                return Poll::Ready(changed.is_err());
            }
            if asked.as_mut().poll(cx).is_ready() {
                return Poll::Ready(false);
            }
            sleep.as_mut().poll(cx).map(|()| false)
        })
        .await;
        if release {
            let _ = release_native_browser(backend, id).await;
            return;
        }
    }
}
