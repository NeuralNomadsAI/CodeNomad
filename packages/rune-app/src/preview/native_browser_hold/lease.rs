//! Per-view lease renewal and relay command-polling tasks.
use std::future::Future;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::watch;

use codenomad_client::{
    Receiver, bounded,
    http::random_uuid_v4,
    native_browser::{
        answer_native_browser_request, hold_native_browser, next_native_browser_request,
        release_native_browser,
    },
};

use super::super::native_browser_bridge::Delivery;
use super::{Active, ViewHold, same_target};
use crate::{backend::Backend, platform};

pub(super) const RENEW: Duration = Duration::from_secs(15);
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

/// The window and computer a lease names, as `developer.targets` does.
#[cfg(not(mobile))]
fn holder() -> (Option<String>, Option<&'static str>) {
    (
        platform::automation::window_instance(),
        Some(platform::automation::http_channel::this_computer()),
    )
}

/// A phone has one window, without a name.
#[cfg(mobile)]
fn holder() -> (Option<String>, Option<&'static str>) {
    // Android asks a child process for the device's name.
    static NAME: std::sync::LazyLock<Option<String>> =
        std::sync::LazyLock::new(codenomad_client::pairing::native_device_name);
    (None, NAME.as_deref())
}

impl ViewHold {
    pub(super) fn sync(
        &mut self,
        desired: Option<Backend>,
        delivery: Option<(String, Delivery)>,
        status: (bool, bool),
    ) {
        let (window, _) = holder();
        if let Some((active, _)) = self
            .0
            .as_mut()
            .zip(desired.as_ref())
            .filter(|(active, desired)| same_target(&active.backend, desired))
        {
            // The first lease can leave before the window has its name: renew as soon as it does.
            let renamed = active.window != window;
            active.window = window;
            active.status.send_if_modified(|previous| {
                let changed = renamed || *previous != status;
                *previous = status;
                changed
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
            let connection = backend.clone();
            let tab = delivery.as_ref().map(|(tab, _)| tab.clone());
            platform::spawn(async move {
                let channel = delivery.map(|delivery| {
                    let (connection, id, stopped) =
                        (connection.clone(), id.clone(), stopped.clone());
                    tokio::spawn(
                        async move { serve(&connection, &id, stopped, Some(delivery)).await },
                    )
                });
                maintain(&connection, &id, tab.as_deref(), stopped, RENEW, current).await;
                if let Some(channel) = channel {
                    channel.abort();
                }
                let _ = completed.try_send(());
            });
            self.0 = Some(Active {
                backend,
                window,
                status,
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
    delivery: Option<(String, Delivery)>,
) {
    let mut consecutive_errors: u32 = 0;
    while !stopped.is_closed() {
        match next_native_browser_request(backend, id).await {
            Ok(Some(command)) if !stopped.is_closed() => {
                consecutive_errors = 0;
                if let (Some(request), Some((tab, delivery))) = (command["id"].as_str(), &delivery)
                {
                    let result = delivery
                        .from_relay(tab, backend, &command, stopped.clone())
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
    tab: Option<&str>,
    stopped: Receiver<()>,
    renew: Duration,
    mut status: watch::Receiver<(bool, bool)>,
) {
    if stopped.is_closed() {
        return;
    }
    let mut consecutive_errors: u32 = 0;
    loop {
        let (idle, has_preview) = *status.borrow_and_update();
        // The same window as `developer.targets` names, so that a target matches its holds.
        let (window, computer) = holder();
        let window = window.as_deref();
        let renewal = hold_native_browser(backend, id, idle, has_preview, window, computer, tab);
        if renewal.await.is_ok() {
            consecutive_errors = 0;
        } else {
            consecutive_errors = consecutive_errors.saturating_add(1);
        }
        let next = tokio::time::Instant::now() + hold_retry_delay(renew, consecutive_errors);
        // Finish a sent PUT before DELETE so a slow renewal cannot resurrect a retired view.
        // Polled in this order (stop, status, timer); rune-app's tokio has no `macros` feature.
        let mut stop = std::pin::pin!(stopped.recv());
        let mut changed = std::pin::pin!(status.changed());
        let mut sleep = std::pin::pin!(tokio::time::sleep_until(next));
        let release = std::future::poll_fn(|cx| {
            if stop.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            if let Poll::Ready(changed) = changed.as_mut().poll(cx) {
                return Poll::Ready(changed.is_err());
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
