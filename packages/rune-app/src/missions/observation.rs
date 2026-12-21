use super::detail::{CancelToken, read_window};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{
        Activity, ActorState, Coverage, DirectoryChanged, MissionQuestion, RequestIdentity,
    },
    runtime::timeout,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

/// Compact row-level activity digest mirroring `missionMark` inputs in `mission-picker-model.ts`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct RowActivity {
    pub has_permission: bool,
    pub has_working: bool,
    pub coordinator_state: Option<ActorState>,
}

impl RowActivity {
    pub(super) fn from_activity(activity: &Activity, coordinator_session_id: &str) -> Self {
        let mut out = Self::default();
        for actor in &activity.actors {
            if actor.session_id == coordinator_session_id {
                out.coordinator_state = Some(actor.state);
                if matches!(
                    actor.request,
                    Some(ActorState::Permission | ActorState::Form)
                ) {
                    out.has_permission = true;
                }
            }
            if matches!(
                actor.state,
                ActorState::Running | ActorState::Queued | ActorState::Background
            ) {
                out.has_working = true;
            }
        }
        out
    }
}

fn actor_state_rank(state: ActorState) -> u8 {
    match state {
        ActorState::Permission | ActorState::Form => 4,
        ActorState::Running | ActorState::Background => 3,
        ActorState::Queued => 2,
        ActorState::Unknown => 0,
        _ => 1,
    }
}

#[derive(Default)]
pub(super) struct Observation {
    pages: Vec<Activity>,
    settled_requests: VecDeque<RequestIdentity>,
    current_actors: Rc<HashSet<String>>,
    current_actor_states: Rc<HashMap<String, ActorState>>,
    family_sessions: Option<HashSet<String>>,
    live_observation: Option<bool>,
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
        use codenomad_client::missions::{Activity, Actor, Window};
        let actor = Actor {
            session_id: session_id.into(),
            title: session_id.into(),
            state: ActorState::Running,
            request: None,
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
                coverage: Coverage::Observed,
                requests: Coverage::Observed,
                questions: Vec::new(),
                actors: vec![actor],
                family_sessions: None,
                native_children: Vec::new(),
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

    pub fn actor_states(&self) -> Rc<HashMap<String, ActorState>> {
        self.current_actor_states.clone()
    }

    pub fn questions(&self) -> impl Iterator<Item = &MissionQuestion> {
        self.pages
            .iter()
            .filter(|page| self.current(page))
            .flat_map(|page| &page.questions)
            .filter(|question| self.request_pending(&question.request))
    }

    pub fn request_pending(&self, request: &RequestIdentity) -> bool {
        !self.settled_requests.contains(request)
    }

    pub fn questions_complete(&self) -> bool {
        self.pages
            .iter()
            .any(|page| self.current(page) && page.requests == Coverage::Observed)
    }

    pub fn should_revalidate(
        &self,
        session: Option<&str>,
        known_sessions: impl Fn(&str) -> bool,
    ) -> bool {
        if self.live_observation == Some(false)
            || !self.has_current_page() && self.active.is_none() && self.failed.is_none()
        {
            return false;
        }
        match (session, &self.family_sessions) {
            (Some(sid), Some(family)) => {
                family.contains(sid) || self.includes_actor(sid) || known_sessions(sid)
            }
            _ => true,
        }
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
            self.rebuild_current_actors();
        }
    }

    pub(super) fn has_current_page(&self) -> bool {
        self.pages.iter().any(|page| self.current(page))
    }

    fn rebuild_current_actors(&mut self) {
        let mut actors = HashSet::new();
        let mut states: HashMap<String, ActorState> = HashMap::new();
        let mut current_pages = 0usize;
        let mut has_live = false;
        let mut family_complete = true;
        let mut family_sessions = HashSet::new();
        for page in self.pages.iter().filter(|page| self.current(page)) {
            current_pages += 1;
            has_live |= page.coverage != Coverage::Unknown || page.requests != Coverage::Unknown;
            match &page.family_sessions {
                Some(family) if family_complete => {
                    family_sessions.extend(family.iter().cloned());
                }
                _ => {
                    family_complete = false;
                    family_sessions.clear();
                }
            }
            let pending: HashSet<_> = page
                .questions
                .iter()
                .filter(|q| self.request_pending(&q.request))
                .map(|q| q.actor_session_id.as_str())
                .collect();
            let settled: HashSet<_> = page
                .questions
                .iter()
                .filter(|q| !self.request_pending(&q.request))
                .map(|q| q.actor_session_id.as_str())
                .collect();
            for actor in &page.actors {
                actors.insert(actor.session_id.clone());
                let mut next = actor.request.unwrap_or(actor.state);
                if matches!(next, ActorState::Form | ActorState::Permission)
                    && settled.contains(actor.session_id.as_str())
                    && !pending.contains(actor.session_id.as_str())
                {
                    next = match actor.state {
                        ActorState::Form | ActorState::Permission => ActorState::Unknown,
                        state => state,
                    };
                }
                states
                    .entry(actor.session_id.clone())
                    .and_modify(|prev| {
                        if actor_state_rank(next) > actor_state_rank(*prev) {
                            *prev = next;
                        }
                    })
                    .or_insert(next);
            }
        }
        self.current_actors = Rc::new(actors);
        self.current_actor_states = Rc::new(states);
        if current_pages > 0 {
            self.live_observation = Some(has_live);
        }
        self.family_sessions = (current_pages > 0 && family_complete).then_some(family_sessions);
    }

    pub fn row_activity(&self, coordinator_session_id: &str) -> Option<RowActivity> {
        let mut saw_current = false;
        let mut out = RowActivity::default();
        for page in self.pages.iter().filter(|page| self.current(page)) {
            saw_current = true;
            let part = RowActivity::from_activity(page, coordinator_session_id);
            out.has_permission |= part.has_permission;
            out.has_working |= part.has_working;
            if out.coordinator_state.is_none() {
                out.coordinator_state = part.coordinator_state;
            }
        }
        out.has_permission = self
            .questions()
            .any(|q| q.actor_session_id == coordinator_session_id);
        if matches!(
            out.coordinator_state,
            Some(ActorState::Form | ActorState::Permission)
        ) {
            out.coordinator_state = self
                .current_actor_states
                .get(coordinator_session_id)
                .copied();
        }
        saw_current.then_some(out)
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
            if adopted && self.live_observation == Some(false) {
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
            coverage: Coverage::Partial,
            requests: Coverage::Unknown,
            questions: Vec::new(),
            actors: vec![],
            family_sessions: None,
            native_children: Vec::new(),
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
            state: ActorState::Running,
            request: None,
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
    fn should_revalidate_filters_unknown_backends_and_foreign_family_sessions() {
        let mut state = Observation::default();
        assert!(!state.should_revalidate(None, |_| true));
        assert!(!state.should_revalidate(Some("ses_coord"), |_| true));

        // Unknown coverage/requests (server-rs contract): session activity never changes it.
        let mut unknown = page(1, 10.0, 0, 1);
        unknown.coverage = Coverage::Unknown;
        unknown.requests = Coverage::Unknown;
        state.fixture_page(unknown);
        assert!(!state.should_revalidate(None, |_| true));
        assert!(!state.should_revalidate(Some("ses_coord"), |_| true));

        // Live observation with a complete family narrows to family, actors, or known sessions.
        let mut observed = page(2, 20.0, 0, 1);
        observed.coverage = Coverage::Observed;
        observed.requests = Coverage::Observed;
        observed.family_sessions = Some(HashSet::from(["ses_coord".into()]));
        state.reset();
        state.fixture_page(observed);
        assert!(!state.should_revalidate(Some("ses_foreign"), |_| false));
        assert!(state.should_revalidate(Some("ses_coord"), |_| false));
        assert!(state.should_revalidate(Some("ses_worker"), |id| id == "ses_worker"));
        assert!(state.should_revalidate(None, |_| false));
    }

    #[test]
    fn should_revalidate_preserves_trailing_reads_in_flight_and_clears_due_for_unknown() {
        let wake: Wake = std::sync::Arc::new(|| {});

        // 1. Live backend: event during first flight arms trailing read; settle preserves due.
        let mut live = Observation::default();
        let (send, inbox) = bounded(1);
        live.active = Some((0, CancelToken::new().0, inbox));
        assert!(live.should_revalidate(Some("ses_coord"), |_| false));
        live.invalidate(1.0);
        let mut observed = page(2, 10.0, 0, 1);
        observed.coverage = Coverage::Observed;
        observed.requests = Coverage::Observed;
        observed.family_sessions = Some(HashSet::from(["ses_coord".into()]));
        send.try_send(Ok(observed)).ok().unwrap();
        assert!(live.settle(Some(2), 2.0, &wake));
        assert_eq!(live.due, Some(7.0));

        // 2. Live backend after observe(revision) / in-flight reload / offset-0 failure keeps live
        // capability and accepts revalidation while no current page is loaded yet.
        live.due = None;
        live.observe(3);
        let (_send_reload, inbox_reload) = bounded(1);
        live.active = Some((0, CancelToken::new().0, inbox_reload));
        assert!(live.should_revalidate(Some("ses_any"), |_| false));
        let (send_err, inbox_err) = bounded(1);
        live.active = Some((0, CancelToken::new().0, inbox_err));
        send_err.try_send(Err("transient".into())).ok().unwrap();
        assert!(live.settle(Some(3), 3.0, &wake));
        assert_eq!(live.failed, Some(0));
        assert!(live.should_revalidate(Some("ses_any"), |_| false));

        // 3. Unknown (server-rs) backend: event during first flight clears due upon adoption,
        // and subsequent flights after observe(revision) stay suppressed.
        let mut unknown = Observation::default();
        let (send_u, inbox_u) = bounded(1);
        unknown.active = Some((0, CancelToken::new().0, inbox_u));
        assert!(unknown.should_revalidate(Some("ses_foreign"), |_| false));
        unknown.invalidate(1.0);
        let mut page_u = page(2, 10.0, 0, 1);
        page_u.coverage = Coverage::Unknown;
        page_u.requests = Coverage::Unknown;
        send_u.try_send(Ok(page_u)).ok().unwrap();
        assert!(unknown.settle(Some(2), 2.0, &wake));
        assert_eq!(unknown.due, None);
        unknown.observe(3);
        let (_send_u2, inbox_u2) = bounded(1);
        unknown.active = Some((0, CancelToken::new().0, inbox_u2));
        assert!(!unknown.should_revalidate(Some("ses_coord"), |_| true));
        assert!(!unknown.should_revalidate(None, |_| true));
    }
}
