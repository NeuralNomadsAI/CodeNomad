use super::detail::{CancelToken, read_window};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{Activity, DirectoryChanged, RequestIdentity},
    runtime::timeout,
};
use std::{
    collections::{HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

/// The actors of the selected Mission, and the requests settled since they were read.
#[derive(Default)]
pub(super) struct Observation {
    pages: Vec<Activity>,
    settled_requests: VecDeque<RequestIdentity>,
    current_actors: Rc<HashSet<String>>,
    /// A current page was read; later activity events cannot change what it says.
    observed: bool,
    current_end: Option<u64>,
    revision: Option<u64>,
    seen_revision: Option<u64>,
    active: Option<(u64, CancelToken, Receiver<Result<Activity>>)>,
    pending: Option<u64>,
    failed: Option<u64>,
    due: Option<f64>,
    settled_at: Option<f64>,
}

impl Observation {
    #[cfg(test)]
    pub(super) fn fixture_actor(&mut self, session_id: &str) {
        use codenomad_client::missions::{Actor, Window};
        let actor = Actor {
            session_id: session_id.into(),
            title: session_id.into(),
        };
        if let Some(first) = self.pages.first_mut() {
            first.actors.push(actor);
        } else {
            self.pages.push(Activity {
                revision: 2,
                observed_at: 10.0,
                window: Window {
                    order: "same".into(),
                    offset: 0,
                    end: 1,
                    total: 1,
                },
                actors: vec![actor],
            });
            self.current_end = Some(1);
        }
        self.rebuild_current_actors();
    }

    #[cfg(test)]
    pub(super) fn fixture_page(&mut self, page: Activity) {
        self.current_end = Some(page.window.end);
        self.revision = Some(page.revision);
        self.pages.push(page);
        self.rebuild_current_actors();
    }

    pub fn includes_actor(&self, session_id: &str) -> bool {
        self.current_actors.contains(session_id)
    }

    pub fn current_actors(&self) -> Rc<HashSet<String>> {
        self.current_actors.clone()
    }

    pub fn request_pending(&self, request: &RequestIdentity) -> bool {
        !self.settled_requests.contains(request)
    }

    /// Activity only owes a read while the first one is in flight or failed.
    pub fn should_revalidate(&self) -> bool {
        !self.observed && (self.active.is_some() || self.failed.is_some())
    }

    pub fn reset(&mut self) {
        *self = Self {
            settled_requests: std::mem::take(&mut self.settled_requests),
            ..Self::default()
        };
    }

    pub fn settle_request(&mut self, request: &RequestIdentity) {
        if !self.settled_requests.contains(request) {
            if self.settled_requests.len() == 512 {
                self.settled_requests.pop_front();
            }
            self.settled_requests.push_back(request.clone());
        }
    }

    pub(super) fn has_current_page(&self) -> bool {
        self.pages.iter().any(|page| self.current(page))
    }

    fn rebuild_current_actors(&mut self) {
        let mut actors = HashSet::new();
        let mut current = false;
        for page in self.pages.iter().filter(|page| self.current(page)) {
            current = true;
            actors.extend(page.actors.iter().map(|actor| actor.session_id.clone()));
        }
        self.current_actors = Rc::new(actors);
        self.observed |= current;
    }

    pub fn refresh(&mut self) {
        self.pending = Some(0);
    }

    pub fn observe(&mut self, revision: u64) {
        let next = self.revision.max(Some(revision));
        if next != self.revision {
            self.revision = next;
            self.rebuild_current_actors();
        }
    }

    pub fn mark_cancel(&self) {
        if let Some((_, cancel, _)) = &self.active {
            cancel.mark_aborted();
        }
    }

    pub fn cancel(&mut self) {
        self.active = None;
        self.pending = None;
        self.due = None;
        self.current_end = None;
        self.rebuild_current_actors();
    }

    pub fn invalidate(&mut self, now: f64) {
        self.due
            .get_or_insert_with(|| self.settled_at.map_or(now, |last| now.max(last + 5.0)));
    }

    pub fn schedule(&mut self, now: f64, tx: &mut rune::Tx) {
        if self.active.is_none()
            && let Some(due) = self.due
        {
            if due > now {
                tx.wake_at(due);
            } else {
                self.due = None;
                self.refresh();
            }
        }
    }

    pub fn settle(&mut self, floor: Option<u64>, now: f64, wake: &Wake) -> bool {
        let advanced = floor > self.revision;
        if advanced {
            self.revision = floor;
            self.refresh();
            self.rebuild_current_actors();
        }
        if let Some((offset, result)) = self
            .active
            .as_ref()
            .and_then(|(offset, _, inbox)| inbox.try_recv().ok().map(|result| (*offset, result)))
        {
            self.active = None;
            self.settled_at = Some(now);
            let mut adopted = false;
            self.failed = match result {
                Ok(page) if Some(page.revision) >= self.revision.max(floor) => {
                    let revision = page.revision;
                    let previous_failure = self.failed.filter(|failed| offset == 0 && *failed != 0);
                    let same_order = self
                        .pages
                        .first()
                        .is_some_and(|old| old.window.order == page.window.order);
                    if self.adopt(offset, page) {
                        adopted = true;
                        self.observe(revision);
                        self.seen_revision = self.seen_revision.max(Some(revision));
                        previous_failure.map(|failed| {
                            if same_order {
                                failed.min(self.current_end.unwrap_or(0))
                            } else {
                                0
                            }
                        })
                    } else {
                        Some(offset)
                    }
                }
                Err(error) if error.is::<DirectoryChanged>() => Some(0),
                Ok(_) => Some(0),
                _ => Some(offset),
            };
            self.rebuild_current_actors();
            if adopted && self.observed {
                self.due = None;
            }
            if let Some(due) = &mut self.due {
                *due = (*due).max(now + 5.0);
                wake();
            }
            return true;
        }
        advanced
    }

    #[allow(clippy::misnamed_getters)]
    pub fn revision(&self) -> Option<u64> {
        self.seen_revision
    }

    pub fn poll(
        &mut self,
        backend: &Backend,
        project: &str,
        id: &str,
        revision: u64,
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        if self.revision.is_none_or(|known| revision > known) {
            self.revision = Some(revision);
            self.refresh();
            self.rebuild_current_actors();
        }
        if self.active.is_some() {
            return false;
        }
        let Some(offset) = self.pending.take() else {
            return false;
        };
        let order = self
            .pages
            .first()
            .filter(|_| offset != 0)
            .map(|page| page.window.order.as_str());
        let read = backend.mission_activity(project, id, offset, order);
        let (out, inbox) = bounded(1);
        let (cancel, signal) = CancelToken::new();
        self.active = Some((offset, cancel, inbox));
        let reads = reads.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let read = async {
                read_window(read?, &reads, &signal)
                    .await
                    .ok_or("cancelled Mission observation")?
            };
            let task = async {
                timeout(Duration::from_secs(30), read)
                    .await
                    .ok_or("Mission observation timed out")?
            };
            if let Some(result) = signal.run(task).await
                && !signal.is_cancelled()
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
        true
    }

    fn adopt(&mut self, offset: u64, page: Activity) -> bool {
        let end = page.window.end;
        let total = page.window.total;
        if offset == 0 {
            if self.pages.first().is_some_and(|prior| {
                prior.revision > page.revision
                    || prior.revision == page.revision && prior.observed_at > page.observed_at
                    || prior.window.order == page.window.order && prior.window.total != total
            }) {
                return false;
            }
            if self
                .pages
                .first()
                .is_some_and(|prior| prior.window.order != page.window.order)
            {
                self.pages.clear();
            }
            if let Some(prior) = self.pages.first_mut() {
                *prior = page;
            } else {
                self.pages.push(page);
            }
        } else {
            if self.current_end != Some(offset)
                || self.pages.first().is_none_or(|prior| {
                    offset != page.window.offset
                        || prior.window.order != page.window.order
                        || prior.window.total != page.window.total
                })
                || page.actors.iter().any(|actor| {
                    self.pages
                        .iter()
                        .take_while(|prior| prior.window.offset < offset)
                        .flat_map(|page| &page.actors)
                        .any(|old| old.session_id == actor.session_id)
                })
            {
                return false;
            }
            match self
                .pages
                .binary_search_by_key(&offset, |prior| prior.window.offset)
            {
                Ok(index) => self.pages[index] = page,
                Err(index) => self.pages.insert(index, page),
            }
        }
        self.current_end = Some(end);
        if end == total {
            self.pages
                .retain(|page| page.window.offset < end || end == 0 && page.window.offset == 0);
        }
        self.rebuild_current_actors();
        true
    }

    #[cfg(test)]
    fn more_offset(&self) -> Option<u64> {
        let end = self.current_end?;
        self.pages
            .first()
            .filter(|page| end < page.window.total)
            .map(|_| end)
    }

    #[cfg(test)]
    fn busy(&self) -> bool {
        self.active.is_some() || self.pending.is_some()
    }

    fn current(&self, page: &Activity) -> bool {
        self.current_end.is_some_and(|end| page.window.end <= end)
            && Some(page.revision) >= self.revision
            && self
                .failed
                .is_none_or(|offset| offset != 0 && offset != page.window.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenomad_client::missions::Window;

    fn page(revision: u64, observed_at: f64, offset: u64, total: u64) -> Activity {
        Activity {
            revision,
            observed_at,
            window: Window {
                order: "same".into(),
                offset,
                end: offset + 1,
                total,
            },
            actors: vec![],
        }
    }

    #[test]
    fn activity_windows_keep_independent_provenance_and_cannot_retry_an_older_observation() {
        let mut state = Observation::default();
        assert!(state.adopt(0, page(7, 100.0, 0, 2)));
        assert!(state.adopt(1, page(7, 107.0, 1, 2)));
        assert!(!state.adopt(0, page(7, 99.0, 0, 2)));
        assert!(state.adopt(0, page(7, 200.0, 0, 2)));
        assert!(state.current(&state.pages[0]));
        assert!(
            !state.current(&state.pages[1]),
            "same revision is not the same observation cycle"
        );
        assert_eq!(state.more_offset(), Some(1));
        assert!(state.adopt(1, page(7, 201.0, 1, 2)));
        assert!(state.current(&state.pages[1]));
        assert_eq!(state.more_offset(), None);
    }

    #[test]
    fn lifecycle_burst_owes_one_observation_after_settlement_and_hiding_revokes_it() {
        let mut state = Observation::default();
        let (send, inbox) = bounded(1);
        state.active = Some((0, CancelToken::new().0, inbox));
        state.invalidate(1.0);
        state.invalidate(2.0);
        send.try_send(Ok(page(7, 100.0, 0, 2))).ok().unwrap();
        let wake: Wake = std::sync::Arc::new(|| {});
        assert!(state.settle(Some(8), 3.0, &wake));
        assert!(state.pages.is_empty());
        assert_eq!(state.due, Some(8.0));
        state.cancel();
        assert!(state.due.is_none() && !state.busy());
    }

    #[test]
    fn actor_index_stays_in_sync_with_revision_advance_and_offset_zero_failure() {
        let mut state = Observation::default();
        state.fixture_actor("ses_worker");
        assert!(state.includes_actor("ses_worker"));

        // Advancing revision retires older pages from the actor index immediately.
        state.observe(3);
        assert!(!state.includes_actor("ses_worker"));

        // Re-adopting at revision 3 restores the actor; an offset-0 failure clears it again.
        let (send, inbox) = bounded(1);
        state.active = Some((0, CancelToken::new().0, inbox));
        let mut p = page(3, 100.0, 0, 1);
        p.actors.push(codenomad_client::missions::Actor {
            session_id: "ses_worker".into(),
            title: "worker".into(),
        });
        send.try_send(Ok(p)).ok().unwrap();
        let wake: Wake = std::sync::Arc::new(|| {});
        assert!(state.settle(Some(3), 1.0, &wake));
        assert!(state.includes_actor("ses_worker"));

        let (send2, inbox2) = bounded(1);
        state.active = Some((0, CancelToken::new().0, inbox2));
        send2.try_send(Err("network".into())).ok().unwrap();
        assert!(state.settle(Some(3), 2.0, &wake));
        assert!(!state.includes_actor("ses_worker"));
    }

    #[test]
    fn activity_events_only_revalidate_until_a_page_is_read() {
        let wake: Wake = std::sync::Arc::new(|| {});
        let mut state = Observation::default();
        assert!(!state.should_revalidate());

        // An event during the first flight is dropped once that flight is adopted.
        let (send, inbox) = bounded(1);
        state.active = Some((0, CancelToken::new().0, inbox));
        assert!(state.should_revalidate());
        state.invalidate(1.0);
        send.try_send(Ok(page(2, 10.0, 0, 1))).ok().unwrap();
        assert!(state.settle(Some(2), 2.0, &wake));
        assert_eq!(state.due, None);

        state.observe(3);
        let (_send, inbox) = bounded(1);
        state.active = Some((0, CancelToken::new().0, inbox));
        assert!(!state.should_revalidate());
    }
}
