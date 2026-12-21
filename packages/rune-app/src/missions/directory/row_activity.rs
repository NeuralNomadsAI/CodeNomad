use super::Panel;
use crate::missions::{
    TaskSeen,
    child_activity::{self, TaskFact},
    observation::RowActivity,
    task_seen::Acknowledgement,
};
use codenomad_client::missions::{
    ActorState, MissionQuestion, RequestIdentity, RunState, Status, Summary, TaskStatus,
};
use rune_theme_codenomad::shell::notices::sidebar::SessionBadgeKind;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub(super) const MAX_ROW_ACTIVITY_PROBES: usize = 8;
pub(super) const MAX_CONCURRENT_ROW_ACTIVITY_PROBES: usize = 1;
pub(super) const ROW_ACTIVITY_INTERVAL: f64 = 5.0;

#[derive(Default)]
pub(super) struct RowObservation {
    pub(super) display: RowActivity,
    pub(super) flag_questions: Vec<MissionQuestion>,
    pub(super) task_questions: Vec<MissionQuestion>,
    pub(super) family_sessions: Option<HashSet<String>>,
    pub(super) known_sessions: HashSet<String>,
    pub(super) live_flag_supported: Option<bool>,
    // Marks are captured at the summary revision; native activity changes independently.
    pub(super) marks: Option<Arc<child_activity::Marks>>,
    pub(super) detail_marks: Option<child_activity::Marks>,
    pub(super) actors: Option<HashMap<String, ActorState>>,
    pub(super) native: child_activity::native::Evidence,
    pub(super) activity_attempted: bool,
    pub(super) flag_attempted: bool,
    pub(super) flag_observed: bool,
    pub(super) flag_only: bool,
    pub(super) marks_only: bool,
}

impl RowObservation {
    pub(super) fn record_known_session(known: &mut HashSet<String>, session: &str) {
        if valid_coordinator_session_id(session) {
            known.insert(session.to_owned());
        }
    }

    pub(super) fn record_session(&mut self, session: &str) {
        Self::record_known_session(&mut self.known_sessions, session);
    }

    pub(super) fn has_known_session(&self, session: &str) -> bool {
        self.known_sessions.contains(session)
            || self
                .actors
                .as_ref()
                .is_some_and(|actors| actors.contains_key(session))
            || self.marks.as_ref().is_some_and(|marks| {
                marks
                    .tasks
                    .iter()
                    .any(|task| task.actor_session_id.as_deref() == Some(session))
            })
            || self.detail_marks.as_ref().is_some_and(|marks| {
                marks
                    .tasks
                    .iter()
                    .any(|task| task.actor_session_id.as_deref() == Some(session))
            })
            || self.native.links.values().any(|id| id == session)
    }

    fn includes_session(&self, session: &str) -> bool {
        match &self.family_sessions {
            Some(family) => family.contains(session) || self.has_known_session(session),
            None if self.live_flag_supported == Some(false) => self.has_known_session(session),
            None => true,
        }
    }

    pub(super) fn remove_settled_child_marks(
        &mut self,
        pending: impl Fn(&RequestIdentity) -> bool,
    ) {
        let questions = self.task_questions.iter().chain(&self.native.questions);
        let waiting: HashSet<_> = questions
            .clone()
            .filter(|q| pending(&q.request))
            .filter_map(|q| q.coordinator_child.as_deref())
            .collect();
        let settled: HashSet<_> = questions
            .filter(|q| !pending(&q.request))
            .filter_map(|q| q.coordinator_child.as_deref())
            .collect();
        self.native.states.retain(|key, state| {
            !matches!(state, ActorState::Form | ActorState::Permission)
                || self.native.links.get(key).is_none_or(|id| {
                    !settled.contains(id.as_str()) || waiting.contains(id.as_str())
                })
        });
    }
}

fn valid_coordinator_session_id(id: &str) -> bool {
    !id.is_empty() && id != "global" && !id.starts_with("pending:")
}

pub(super) fn flag_probe_wanted(row: &Summary) -> bool {
    row.status == Status::Active
        && !matches!(
            row.run_state,
            Some(RunState::Prepared | RunState::Paused | RunState::Stopped)
        )
}

pub(super) fn task_marks_wanted(row: &Summary, seen: Option<u64>) -> bool {
    row.task_count != Some(0)
        && (matches!(row.status, Status::Active | Status::Failed)
            || seen.is_some_and(|seen| row.updated_at > seen as f64))
}

#[derive(Default)]
pub(super) struct RowInvalidation {
    sessions: HashSet<String>,
    all: bool,
}

impl RowInvalidation {
    pub(super) fn add(&mut self, session: Option<&str>) {
        if self.all {
            return;
        }
        if let Some(session) = session.filter(|_| self.sessions.len() < 32) {
            self.sessions.insert(session.into());
        } else {
            self.all = true;
            self.sessions.clear();
        }
    }

    pub(super) fn affects(&self, observation: &RowObservation) -> bool {
        self.all
            || self
                .sessions
                .iter()
                .any(|id| observation.includes_session(id))
    }
}

impl Panel {
    pub(super) fn wants_child_observation(&self, row: &Summary) -> bool {
        task_marks_wanted(row, self.task_seen.through(&row.id))
            || self.row_activities.contains_key(&row.id)
                && matches!(
                    self.child_activity(row),
                    Some(SessionBadgeKind::Permission | SessionBadgeKind::Working)
                )
    }

    pub(super) fn row_probe_targets(&self) -> impl Iterator<Item = (&Summary, bool, bool)> {
        let mut flags = 0;
        self.summaries.iter().filter_map(move |row| {
            let selected = self.selected.as_deref() == Some(row.id.as_str());
            let flag = !selected && flag_probe_wanted(row) && flags < MAX_ROW_ACTIVITY_PROBES;
            flags += usize::from(flag);
            let marks = self.wants_child_observation(row);
            (flag || marks).then_some((row, flag, marks))
        })
    }

    pub(in crate::missions) fn question_task_links(
        &self,
        mission: &str,
        revision: u64,
    ) -> Option<&HashMap<String, String>> {
        let (seen_revision, _, row) = self.row_activities.get(mission)?;
        (*seen_revision == revision).then_some(&row.native.links)
    }

    pub(in crate::missions) fn cached_task_questions(
        &self,
        mission: &str,
        revision: u64,
    ) -> impl Iterator<Item = &MissionQuestion> {
        self.row_activities
            .get(mission)
            .filter(move |(seen, epoch, _)| {
                *seen == revision
                    && *epoch == self.row_activity_epoch
                    && !self.row_activity_dirty.contains_key(mission)
            })
            .into_iter()
            .flat_map(|(_, _, row)| row.task_questions.iter().chain(&row.native.questions))
    }

    pub(in crate::missions) fn closed_row_questions(
        &self,
        mission: &str,
    ) -> impl Iterator<Item = &RequestIdentity> {
        self.row_activities
            .get(mission)
            .filter(move |(revision, epoch, _)| {
                *epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == mission && row.revision == *revision)
                    && !self.row_activity_dirty.contains_key(mission)
            })
            .into_iter()
            .flat_map(|(_, _, row)| &row.flag_questions)
            .map(|q| &q.request)
            .filter(|request| self.observation.request_pending(request))
    }

    pub(in crate::missions) fn closed_row_question(
        &self,
        mission: &str,
    ) -> Option<RequestIdentity> {
        self.closed_row_questions(mission).next().cloned()
    }

    pub(crate) fn settle_question(&mut self, request: &RequestIdentity) {
        self.observation.settle_request(request);
        for (_, _, row) in self.row_activities.values_mut() {
            row.remove_settled_child_marks(|request| self.observation.request_pending(request));
        }
    }

    pub(super) fn mission_known_session(&self, mission_id: &str, session: &str) -> bool {
        if !valid_coordinator_session_id(session) {
            return false;
        }
        if self
            .summaries
            .iter()
            .any(|row| row.id == mission_id && row.coordinator_session_id == session)
        {
            return true;
        }
        if let Some(snap) = self
            .detail
            .snapshot
            .as_ref()
            .filter(|snap| snap.header.root.id == mission_id)
        {
            let root = &snap.header.root;
            if root.coordinator_session_id() == session
                || root
                    .running_task_session_ids
                    .as_ref()
                    .is_some_and(|ids| ids.iter().any(|id| id == session))
                || snap.tasks.iter().any(|task| {
                    task.actor_session_id() == Some(session)
                        || task
                            .report()
                            .is_some_and(|report| report.session_id == session)
                })
            {
                return true;
            }
        }
        self.row_activities
            .get(mission_id)
            .is_some_and(|(_, _, row)| row.has_known_session(session))
    }

    fn tracks_session_activity(&self, session: &str) -> bool {
        if !valid_coordinator_session_id(session) {
            return false;
        }
        if self.visible {
            self.summaries
                .iter()
                .any(|row| row.coordinator_session_id == session)
                || self.observation.includes_actor(session)
                || self
                    .detail
                    .snapshot
                    .as_ref()
                    .is_some_and(|snap| self.mission_known_session(&snap.header.root.id, session))
                || self
                    .row_activities
                    .values()
                    .any(|(_, _, row)| row.has_known_session(session))
        } else if self.reader.is_open() {
            self.observation.includes_actor(session)
                || self
                    .reader
                    .target()
                    .and_then(|target| target.mission_id())
                    .is_some_and(|id| self.mission_known_session(id, session))
        } else {
            false
        }
    }

    pub(crate) fn activity_changed(&mut self, now: f64, session: Option<&str>) {
        if self.visible {
            let mut woke = false;
            let revalidate_observation = self.selected.as_deref().is_some_and(|selected_id| {
                self.observation
                    .should_revalidate(session, |sid| self.mission_known_session(selected_id, sid))
            });
            if revalidate_observation {
                self.observation.invalidate(now);
                woke = true;
            }
            let mut dirty = Vec::new();
            for (row, flag, marks) in self.row_probe_targets() {
                let can_change = marks
                    && self
                        .row_activities
                        .get(&row.id)
                        .filter(|(rev, _, _)| *rev == row.revision)
                        .and_then(|(_, _, entry)| entry.marks.as_deref())
                        .is_none_or(|marks| marks.needs_actors());
                if !(flag || can_change) {
                    continue;
                }
                let current = self
                    .row_activities
                    .get(&row.id)
                    .filter(|(revision, epoch, _)| {
                        *revision == row.revision
                            && *epoch == self.row_activity_epoch
                            && !self.row_activity_flights.contains_key(&row.id)
                            && !self.row_chevron_flights.contains_key(&row.id)
                            && !self.row_activity_dirty.contains_key(&row.id)
                    });
                if !can_change
                    && current.is_some_and(|(_, _, entry)| entry.live_flag_supported == Some(false))
                {
                    continue;
                }
                if session
                    .zip(current)
                    .is_none_or(|(session, (_, _, row))| row.includes_session(session))
                {
                    dirty.push(row.id.clone());
                }
            }
            if !dirty.is_empty() {
                for id in dirty {
                    self.row_activity_dirty.entry(id).or_default().add(session);
                }
                let due = self.row_activity_settled.map_or(now + 1.5, |last| {
                    (now + 1.5).max(last + ROW_ACTIVITY_INTERVAL)
                });
                self.row_activity_due = Some(
                    self.row_activity_due
                        .map_or(due, |previous| previous.min(due)),
                );
                woke = true;
            }
            if woke {
                (self.wake)();
            }
        } else if self.reader.is_open() {
            let revalidate_observation = self
                .reader
                .target()
                .and_then(|t| t.mission_id())
                .is_some_and(|target_id| {
                    self.observation.should_revalidate(session, |sid| {
                        self.mission_known_session(target_id, sid)
                    })
                });
            if revalidate_observation {
                self.observation.invalidate(now);
                (self.wake)();
            }
        }
    }

    pub(in crate::missions) fn cached_coordinator_state(
        &self,
        item: &Summary,
    ) -> Option<ActorState> {
        let id = item.coordinator_session_id.as_str();
        valid_coordinator_session_id(id)
            .then(|| self.cached_session_activity.get(id).copied())
            .flatten()
    }

    pub(in crate::missions) fn row_activity(&self, item: &Summary) -> Option<RowActivity> {
        let base = if self.selected.as_deref() == Some(item.id.as_str())
            && let Some(live) = self.observation.row_activity(&item.coordinator_session_id)
        {
            Some(live)
        } else {
            self.row_activities
                .get(&item.id)
                .map(|(_, _, activity)| RowActivity {
                    has_permission: self.closed_row_question(&item.id).is_some(),
                    ..activity.display
                })
        };
        match self.cached_coordinator_state(item) {
            Some(state @ (ActorState::Permission | ActorState::Form)) => {
                let mut activity = base.unwrap_or_default();
                activity.has_permission = true;
                activity.coordinator_state = Some(state);
                Some(activity)
            }
            Some(state @ (ActorState::Running | ActorState::Queued | ActorState::Background)) => {
                let mut activity = base.unwrap_or_default();
                activity.has_working = true;
                activity.coordinator_state = Some(state);
                Some(activity)
            }
            _ => base,
        }
    }

    pub(in crate::missions) fn child_activity(&self, item: &Summary) -> Option<SessionBadgeKind> {
        let row = self
            .row_activities
            .get(&item.id)
            .filter(|(rev, _, _)| *rev == item.revision)
            .map(|(_, _, row)| row);
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let actors = row.and_then(|row| row.actors.as_ref());
        let live = (selected && self.observation.has_current_page())
            .then(|| self.observation.actor_states());
        let native = row.map(|row| &row.native.states);
        let seen = |task: TaskFact<'_>| self.task_seen.seen(&item.id, task.id, task.updated_at);
        let detail = selected
            .then_some(self.detail.snapshot.as_ref())
            .flatten()
            .filter(|snap| {
                snap.header.root.id == item.id && snap.header.root.revision >= item.revision
            });
        let marks = row
            .into_iter()
            .flat_map(|row| [row.marks.as_deref(), row.detail_marks.as_ref()])
            .flatten();
        if let Some(revision) = marks.clone().map(|marks| marks.revision).max()
            && detail.is_none_or(|snap| snap.header.root.revision <= revision)
        {
            let current = marks.filter(|marks| marks.revision == revision);
            let detail = detail.filter(|snap| snap.header.root.revision == revision);
            let partial = current.clone().all(|marks| marks.partial)
                && detail.is_none_or(|snap| snap.tasks.len() < snap.header.tasks.page.total);
            return child_activity::activity(
                current
                    .clone()
                    .flat_map(|marks| marks.tasks.iter().map(TaskFact::from))
                    .chain(
                        detail
                            .into_iter()
                            .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
                    ),
                partial,
                &item.coordinator_session_id,
                actors,
                live.as_deref(),
                native,
                &self.cached_session_activity,
                seen,
            );
        }
        let partial = task_marks_wanted(item, self.task_seen.through(&item.id))
            && detail.is_none_or(|snap| snap.tasks.len() < snap.header.tasks.page.total);
        child_activity::activity(
            detail
                .into_iter()
                .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
            partial,
            &item.coordinator_session_id,
            actors,
            live.as_deref(),
            native,
            &self.cached_session_activity,
            seen,
        )
    }

    pub(in crate::missions) fn unseen_children_through(&self, item: &Summary) -> Option<u64> {
        let marks = self
            .row_activities
            .get(&item.id)
            .filter(|(revision, _, _)| *revision == item.revision)
            .and_then(|(_, _, row)| row.marks.as_deref());
        let detail = self.detail.snapshot.as_ref().filter(|snap| {
            snap.header.root.id == item.id && snap.header.root.revision == item.revision
        });
        let mut tasks = marks
            .into_iter()
            .flat_map(|marks| marks.tasks.iter().map(TaskFact::from))
            .chain(
                detail
                    .into_iter()
                    .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
            );
        tasks
            .any(|task| {
                task.status == TaskStatus::Completed
                    && !self.task_seen.seen(&item.id, task.id, task.updated_at)
            })
            .then_some(
                marks.map_or(item.updated_at, |marks| marks.through.max(item.updated_at)) as u64,
            )
    }

    pub(in crate::missions) fn mark_children_read(&mut self, mission: &str, through: u64) {
        if self.summaries.iter().any(|row| row.id == mission) {
            self.record_task_seen(Acknowledgement::Through {
                mission: mission.into(),
                at: through,
            });
        }
    }

    pub(super) fn record_task_seen(&mut self, acknowledgement: Acknowledgement) {
        let before = self.task_seen.clone();
        if self.task_seen.apply(&acknowledgement) {
            self.task_seen_changes.push(acknowledgement);
            self.reopen_unseen_tail(Some(&before));
        }
    }

    pub(crate) fn sync_task_seen(
        &mut self,
        shared: &mut TaskSeen,
        writes: &mut Vec<Acknowledgement>,
    ) -> bool {
        shared.restore_baseline(&self.task_seen);
        for acknowledgement in self.task_seen_changes.drain(..) {
            shared.apply(&acknowledgement);
            writes.push(acknowledgement);
        }
        if self.task_seen == *shared {
            return false;
        }
        let before = std::mem::replace(&mut self.task_seen, shared.clone());
        self.reopen_unseen_tail(Some(&before));
        true
    }

    #[cfg(not(test))]
    pub(crate) fn seed_solid_task_seen_scope(&mut self, scope: String) {
        self.solid_task_seen_scope = Some(scope);
    }

    pub(crate) fn session_activity(&mut self, states: HashMap<String, ActorState>) -> bool {
        if self.cached_session_activity == states {
            return false;
        }
        let relevant = (self.visible || self.reader.is_open())
            && (states.iter().any(|(id, state)| {
                self.cached_session_activity.get(id) != Some(state)
                    && self.tracks_session_activity(id)
            }) || self
                .cached_session_activity
                .keys()
                .any(|id| !states.contains_key(id) && self.tracks_session_activity(id)));
        self.cached_session_activity = states;
        relevant
    }

    pub(in crate::missions) fn paused_mission_working(&self) -> bool {
        let Some(snapshot) = &self.detail.snapshot else {
            return false;
        };
        let root = &snapshot.header.root;
        if root.run_state != Some(RunState::Paused)
            || self.selected.as_deref() != Some(root.id.as_str())
            || !self.detail.header_authoritative()
        {
            return false;
        }
        // The compatibility page can identify actors without observing their activity.
        let actors = self.observation.actor_states();
        let active = |state: &ActorState| {
            matches!(
                state,
                ActorState::Running
                    | ActorState::Queued
                    | ActorState::Background
                    | ActorState::Form
                    | ActorState::Permission
            )
        };
        let working = |id: &str| {
            actors
                .get(id)
                .filter(|state| **state != ActorState::Unknown)
                .or_else(|| self.cached_session_activity.get(id))
                .is_some_and(active)
        };
        if working(root.coordinator_session_id()) {
            return true;
        }
        if let Some(workers) = &root.running_task_session_ids {
            return workers.iter().any(|id| working(id));
        }
        actors.values().any(active)
            || snapshot.tasks.iter().any(|task| {
                task.status == TaskStatus::Dispatching
                    && !task.is_sub_mission()
                    && task.replaced_by_task_key().is_none()
                    && task.actor_session_id().is_some_and(working)
            })
    }

    pub(super) fn reopen_unseen_tail(&mut self, before: Option<&TaskSeen>) {
        let mut reread = before.is_some_and(|before| self.task_seen.lost_watermark(before));
        for (mission, (_, epoch, row)) in &mut self.row_activities {
            if row.marks.as_ref().is_some_and(|marks| {
                marks.needs_more(&self.task_seen, mission)
                    && (!self.row_activity_deferred.contains_key(mission)
                        || before.is_some_and(|before| !marks.needs_more(before, mission)))
            }) {
                *epoch = 0;
                self.row_activity_deferred.remove(mission);
                reread = true;
            }
        }
        if reread && self.visible {
            self.row_activity_due = Some(self.now);
            (self.wake)();
        }
    }

    #[cfg(test)]
    pub(in crate::missions) fn fixture_row_activity(
        &mut self,
        id: &str,
        revision: u64,
        activity: RowActivity,
    ) {
        self.row_activities.insert(
            id.to_owned(),
            (
                revision,
                self.row_activity_epoch,
                RowObservation {
                    display: activity,
                    ..RowObservation::default()
                },
            ),
        );
    }

    pub(super) fn cancel_row_activities(&mut self) {
        self.row_activity_due = None;
        for (_, (_, cancel)) in self
            .row_activity_flights
            .drain()
            .chain(self.row_chevron_flights.drain())
        {
            cancel.cancel();
        }
    }
}
