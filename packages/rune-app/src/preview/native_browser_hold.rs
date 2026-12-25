//! Browser leases for connected project tabs, including their background conversations.
mod lease;
mod reconcile;
#[cfg(test)]
mod tests;

pub(super) use reconcile::docked_target;
pub(crate) use reconcile::{sync, target};

use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    native_browser::{Elsewhere, HoldState},
};

use crate::{backend::Backend, platform};

const RECENT_ACTIVITY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct ViewHold(Option<Active>);

/// The server's word on the state it was last sent.
#[derive(Clone, Debug, Default, PartialEq)]
struct Answer {
    /// The preview that state reported.
    opened: Option<SystemTime>,
    elsewhere: Option<Elsewhere>,
}

struct Active {
    backend: Backend,
    status: watch::Sender<HoldState>,
    answer: watch::Receiver<Answer>,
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

#[derive(Default)]
pub(crate) struct SessionHolds(Vec<(String, ViewHold)>);

impl SessionHolds {
    fn answers(&self) -> impl Iterator<Item = (&str, watch::Ref<'_, Answer>)> {
        self.0
            .iter()
            .filter_map(|(_, hold)| hold.0.as_ref())
            .map(|active| (active.backend.session.as_str(), active.answer.borrow()))
    }

    /// The conversation's preview open in the application of another computer.
    pub(super) fn elsewhere(&self, session: &str) -> Option<Elsewhere> {
        self.answers()
            .filter(|(held, _)| *held == session)
            .find_map(|(_, answer)| answer.elsewhere.clone())
    }

    /// The previews another computer has taken over since they opened.
    fn taken_over(&self) -> Vec<(String, SystemTime)> {
        self.answers()
            .filter(|(_, answer)| answer.elsewhere.is_some())
            .filter_map(|(session, answer)| Some((session.to_owned(), answer.opened?)))
            .collect()
    }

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
        self.0.retain(|(_, hold)| {
            hold.0.as_ref().is_some_and(|active| {
                active.backend.session != session || !matches(&active.backend)
            })
        });
    }

    pub(super) fn note_activity(&mut self, backend: &Backend, tx: &mut rune::Tx) {
        if let Some(active) = self
            .0
            .iter_mut()
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|hold| same_target(&hold.backend, backend))
        {
            active.recent_until = Some(Instant::now() + RECENT_ACTIVITY);
            tx.wake_after(RECENT_ACTIVITY);
        }
    }

    pub(super) fn has_recent_activity(&self, session: &str) -> bool {
        let now = Instant::now();
        self.0.iter().any(|(_, hold)| {
            hold.0.as_ref().is_some_and(|active| {
                active.backend.session == session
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
        self.0.push((
            "direct".to_owned(),
            ViewHold(Some(Active {
                backend,
                status: Default::default(),
                answer: watch::channel(Answer::default()).1,
                recent_until: Some(until),
                stop,
                done,
            })),
        ));
    }

    /// The server reports `session`'s preview open on another computer, after this one's `opened`.
    #[cfg(test)]
    pub(super) fn answer_for_test(
        &mut self,
        session: &str,
        opened: Option<SystemTime>,
        elsewhere: Option<Elsewhere>,
    ) {
        let active = self
            .0
            .iter_mut()
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|active| active.backend.session == session)
            .unwrap();
        active.answer = watch::channel(Answer { opened, elsewhere }).1;
    }

    #[cfg(test)]
    pub(super) fn seed_passive_hold_for_test(&mut self, tab: &str, backend: Backend) {
        let (stop, _) = bounded(1);
        let (_, done) = bounded(1);
        self.0.push((
            tab.to_owned(),
            ViewHold(Some(Active {
                backend,
                status: Default::default(),
                answer: watch::channel(Answer::default()).1,
                recent_until: None,
                stop,
                done,
            })),
        ));
    }
}
