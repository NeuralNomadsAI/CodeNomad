//! Browser leases for connected project tabs, including their background conversations.
// `developer.targets` and `open` are desktop automation.
#[cfg(not(mobile))]
mod discover;
mod lease;
mod reconcile;
#[cfg(test)]
mod tests;

#[cfg(not(mobile))]
pub(crate) use discover::automation_hooks;
pub(super) use reconcile::docked_target;
pub(crate) use reconcile::sync;
// The floating preview's binding.
#[cfg(not(mobile))]
pub(crate) use reconcile::target;

use std::time::{Duration, Instant};
use tokio::sync::watch;

#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{Receiver, Sender};

use super::PreviewKey;
use crate::{backend::Backend, platform};

const RECENT_ACTIVITY: Duration = Duration::from_secs(60);

/// Whether a project tab that is not selected keeps its preview's authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabHoldState {
    Live,
    Suspended,
    Closed,
}

#[derive(Default)]
pub(crate) struct ViewHold(Option<Active>);

struct Active {
    backend: Backend,
    // The window instance the lease last named.
    window: Option<String>,
    // (idle, owns preview)
    status: watch::Sender<(bool, bool)>,
    recent_until: Option<Instant>,
    stop: Sender<()>,
    done: Receiver<()>,
}

pub(super) fn same_target(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && a.workspace == b.workspace
        && a.session == b.session
        && a.client.same_connection(&b.client)
}

/// The holds of the tabs, then what an agent asked for: a tab, its conversation's binding and an expiry.
#[derive(Default)]
pub(crate) struct SessionHolds(Vec<(String, ViewHold)>, Vec<(String, Backend, Instant)>);

impl SessionHolds {
    pub(crate) fn close(&mut self) {
        let holds = std::mem::take(&mut self.0);
        for (_, hold) in &holds {
            if let Some(active) = &hold.0 {
                active.stop.close();
            }
        }
        // Give every release a turn before the owning process shuts down its backend.
        platform::block_on(async {
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                for (_, mut hold) in holds {
                    if let Some(active) = hold.0.take() {
                        let _ = active.done.recv().await;
                    }
                }
            })
            .await;
        });
    }

    pub(super) fn forget_session(&mut self, session: &str, matches: impl Fn(&Backend) -> bool) {
        self.1
            .retain(|(_, asked, _)| asked.session != session || !matches(asked));
        self.0.retain(|(_, hold)| {
            hold.0.as_ref().is_some_and(|active| {
                active.backend.session != session || !matches(&active.backend)
            })
        });
    }

    pub(super) fn note_activity(
        &mut self,
        backend: &Backend,
        page: &PreviewKey,
        tx: &mut rune::Tx,
    ) {
        if let Some(active) = self
            .0
            .iter_mut()
            .filter(|(tab, _)| *tab == page.tab)
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|hold| same_target(&hold.backend, backend))
        {
            active.recent_until = Some(Instant::now() + RECENT_ACTIVITY);
            tx.wake_after(RECENT_ACTIVITY);
        }
    }

    pub(super) fn has_recent_activity(&self, page: &PreviewKey) -> bool {
        let now = Instant::now();
        self.0.iter().any(|(tab, hold)| {
            *tab == page.tab
                && hold.0.as_ref().is_some_and(|active| {
                    active.backend.session == page.session
                        && active.recent_until.is_some_and(|until| until > now)
                })
        })
    }

    #[cfg(test)]
    pub(super) fn set_recent_activity_for_test(&mut self, session: &str, until: Option<Instant>) {
        if let Some(active) = self
            .0
            .iter_mut()
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|active| active.backend.session == session)
        {
            active.recent_until = until;
            return;
        }
        let Some(until) = until else {
            return;
        };
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = session.to_owned();
        let (stop, _) = bounded(1);
        let (_, done) = bounded(1);
        let (status, _) = watch::channel((false, true));
        self.0.push((
            "direct".to_owned(),
            ViewHold(Some(Active {
                backend,
                window: None,
                status,
                recent_until: Some(until),
                stop,
                done,
            })),
        ));
    }

    #[cfg(test)]
    pub(super) fn seed_passive_hold_for_test(&mut self, tab: &str, backend: Backend) {
        let (stop, _) = bounded(1);
        let (_, done) = bounded(1);
        let (status, _) = watch::channel((false, false));
        self.0.push((
            tab.to_owned(),
            ViewHold(Some(Active {
                backend,
                window: None,
                status,
                recent_until: None,
                stop,
                done,
            })),
        ));
    }
}
