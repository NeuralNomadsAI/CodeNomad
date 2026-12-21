use super::{
    Kind, Panel,
    row_activity::{
        MAX_CONCURRENT_ROW_ACTIVITY_PROBES, ROW_ACTIVITY_INTERVAL, RowObservation,
        flag_probe_wanted,
    },
};
use crate::{
    missions::{
        TaskSeen, child_activity,
        detail::{CancelSignal, CancelToken, read_window},
        observation::RowActivity,
    },
    platform::{self, reads::Reads},
};
use codenomad_client::{
    Sender, Wake,
    backend::Backend,
    history::Result,
    missions::{Activity, Coverage},
    runtime::timeout,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

fn activity_live_supported(page: &Activity) -> bool {
    page.coverage != Coverage::Unknown || page.requests != Coverage::Unknown
}

impl Panel {
    pub(super) fn poll_row_activities(&mut self) -> bool {
        let mut changed = false;
        let mut row_activity_settled = false;
        while let Ok((id, revision, epoch, result)) = self.row_activity_in.try_recv() {
            if self
                .row_activity_flights
                .get(&id)
                .or_else(|| self.row_chevron_flights.get(&id))
                .is_none_or(|(flight_epoch, _)| *flight_epoch != epoch)
            {
                continue;
            }
            if let Ok(flag) = &result
                && flag.flag_only
            {
                if let Some(flight) = self.row_activity_flights.remove(&id) {
                    self.row_chevron_flights.insert(id.clone(), flight);
                    self.row_activity_settled = Some(self.now);
                    row_activity_settled = true;
                    if !flag.flag_attempted {
                        self.row_flag_deferred.insert(id.clone(), revision);
                    }
                }
                if flag.flag_attempted
                    && epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == id && row.revision == revision)
                {
                    let current = self
                        .row_activity_dirty
                        .get(&id)
                        .is_none_or(|change| !change.affects(flag));
                    let (old_revision, freshness, entry) =
                        self.row_activities.entry(id).or_default();
                    if *old_revision != revision {
                        *old_revision = revision;
                        *freshness = 0;
                        *entry = RowObservation::default();
                    }
                    changed = true;
                    entry.display = flag.display;
                    entry.flag_questions.clone_from(&flag.flag_questions);
                    entry.family_sessions.clone_from(&flag.family_sessions);
                    entry.live_flag_supported = flag.live_flag_supported;
                    entry.flag_observed = true;
                    entry
                        .known_sessions
                        .extend(flag.known_sessions.iter().cloned());
                    if current {
                        *freshness = epoch;
                    }
                }
                continue;
            }
            if let Ok(stage) = &result
                && stage.marks_only
            {
                if epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == id && row.revision == revision)
                {
                    let (old_revision, freshness, entry) =
                        self.row_activities.entry(id).or_default();
                    if *old_revision != revision {
                        *old_revision = revision;
                        *freshness = 0;
                        let display = entry.display;
                        *entry = RowObservation {
                            display,
                            ..RowObservation::default()
                        };
                    }
                    entry.marks.clone_from(&stage.marks);
                    entry
                        .known_sessions
                        .extend(stage.known_sessions.iter().cloned());
                    changed = true;
                }
                continue;
            }
            if self.row_activity_flights.remove(&id).is_some() {
                self.row_activity_settled = Some(self.now);
                if result.is_err() {
                    self.row_flag_deferred.insert(id.clone(), revision);
                }
            }
            self.row_chevron_flights.remove(&id);
            self.row_activity_deferred.insert(id.clone(), revision);
            row_activity_settled = true;
            if let Ok(mut activity) = result
                && epoch == self.row_activity_epoch
                && self
                    .summaries
                    .iter()
                    .any(|row| row.id == id && row.revision == revision)
            {
                let answered_marks = activity.marks.is_some();
                if let Some((old_revision, _, old)) = self.row_activities.get_mut(&id) {
                    if activity.actors.is_none() && *old_revision == revision {
                        activity.actors = old.actors.take();
                        activity.native = std::mem::take(&mut old.native);
                        activity.task_questions = std::mem::take(&mut old.task_questions);
                    }
                    if *old_revision == revision {
                        if !answered_marks {
                            activity.marks = old.marks.take();
                        }
                        activity.detail_marks = old.detail_marks.take();
                        activity
                            .known_sessions
                            .extend(old.known_sessions.iter().cloned());
                        if activity.live_flag_supported.is_none() {
                            activity.live_flag_supported = old.live_flag_supported;
                        }
                    }
                    if !activity.flag_observed {
                        activity.display = old.display;
                        if *old_revision == revision {
                            activity.flag_questions = std::mem::take(&mut old.flag_questions);
                            activity.flag_observed = old.flag_observed;
                        }
                    }
                }
                let can_change = self
                    .summaries
                    .iter()
                    .find(|row| row.id == id && row.revision == revision)
                    .is_some_and(|row| self.wants_child_observation(row))
                    && activity
                        .marks
                        .as_deref()
                        .is_none_or(|marks| marks.needs_actors());
                let superseded = (can_change || activity.live_flag_supported != Some(false))
                    && self
                        .row_activity_dirty
                        .get(&id)
                        .is_some_and(|change| change.affects(&activity));
                if !superseded {
                    self.row_activity_dirty.remove(&id);
                    if answered_marks {
                        self.row_activity_deferred.remove(&id);
                    }
                    if activity.flag_observed {
                        self.row_flag_deferred.remove(&id);
                    }
                }
                // Keep the last good display. An overlapping event fences this result's
                // family scope and owes one trailing read.
                activity.remove_settled_child_marks(|request| {
                    self.observation.request_pending(request)
                });
                self.row_activities
                    .insert(id, (revision, if superseded { 0 } else { epoch }, activity));
                changed = true;
            }
        }
        if row_activity_settled && self.visible {
            // A shortened marks page may have used acknowledgements that changed in flight.
            self.reopen_unseen_tail(None);
            self.sync_row_activities();
        }
        changed
    }

    fn prune_row_probe_state(&mut self, probe_ids: &HashSet<&str>) {
        self.row_activity_dirty
            .retain(|id, _| probe_ids.contains(id.as_str()));
        self.row_activity_deferred
            .retain(|id, _| probe_ids.contains(id.as_str()));
        self.row_flag_deferred
            .retain(|id, _| probe_ids.contains(id.as_str()));
        for (id, (_, epoch, observation)) in &mut self.row_activities {
            if !probe_ids.contains(id.as_str()) {
                *epoch = 0;
                observation.family_sessions = None;
            }
        }
        for lane in [
            &mut self.row_activity_flights,
            &mut self.row_chevron_flights,
        ] {
            lane.retain(|id, _| probe_ids.contains(id.as_str()));
        }
    }

    fn should_skip_row_probe(
        &self,
        id: &str,
        revision: u64,
        epoch: u64,
        dirty: bool,
        wants_flag: bool,
        wants_marks: bool,
    ) -> bool {
        !(wants_flag || wants_marks)
            || !dirty
                && self
                    .row_activities
                    .get(id)
                    .is_some_and(|(rev, cached_epoch, observation)| {
                        *rev == revision
                            && *cached_epoch == epoch
                            && (!wants_flag || observation.flag_attempted)
                            && (!wants_flag
                                && observation
                                    .marks
                                    .as_ref()
                                    .is_some_and(|marks| !marks.needs_actors())
                                || observation.activity_attempted)
                    })
            || self
                .row_activity_flights
                .get(id)
                .or_else(|| self.row_chevron_flights.get(id))
                .is_some_and(|(flight_epoch, _)| *flight_epoch == epoch)
    }

    pub(super) fn sync_row_activities(&mut self) {
        if !self.visible {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let current_ids: HashSet<&str> = self
            .summaries
            .iter()
            .filter(|row| flag_probe_wanted(row) || self.wants_child_observation(row))
            .map(|row| row.id.as_str())
            .collect();
        self.row_activities
            .retain(|id, _| current_ids.contains(id.as_str()));
        for row in &self.summaries {
            if !flag_probe_wanted(row)
                && let Some((_, _, entry)) = self.row_activities.get_mut(&row.id)
            {
                entry.display = RowActivity::default();
            }
        }
        if self.busy(Kind::Summaries) {
            self.row_activity_due.get_or_insert(self.now + 0.25);
            return;
        }
        let mut active: Vec<_> = self
            .row_probe_targets()
            .map(|(row, flag, marks)| {
                (
                    row.id.clone(),
                    row.revision,
                    row.coordinator_session_id.clone(),
                    marks,
                    flag,
                )
            })
            .collect();
        active.sort_by_key(|(_, _, _, _, flag)| !flag);
        let probe_ids: HashSet<&str> = active.iter().map(|(id, ..)| id.as_str()).collect();
        self.prune_row_probe_state(&probe_ids);
        let epoch = self.row_activity_epoch;
        let invalidate_due = self
            .row_activity_settled
            .is_none_or(|last| self.now >= last + ROW_ACTIVITY_INTERVAL);
        if !invalidate_due && !self.row_activity_dirty.is_empty() {
            self.row_activity_due =
                Some(self.row_activity_settled.map_or(self.now + 0.25, |last| {
                    (self.now + 0.25).max(last + ROW_ACTIVITY_INTERVAL)
                }));
            (self.wake)();
        }
        for (id, revision, coordinator, wants_marks, wants_flag) in active {
            let dirty = self.row_activity_dirty.contains_key(&id);
            if dirty && !invalidate_due {
                continue;
            }
            if dirty && wants_flag && self.row_activity_flights.is_empty() {
                // A fresh flag observation takes precedence over a slow follow-up
                // chevron read for this row. Its old result cannot settle the new flight.
                if self.row_chevron_flights.remove(&id).is_some() {
                    self.row_activity_epoch = self.row_activity_epoch.wrapping_add(1).max(1);
                    self.cancel_row_activities();
                    self.row_activity_due = Some(self.now);
                    (self.wake)();
                    return;
                }
            }
            if wants_flag && self.row_activity_flights.len() >= MAX_CONCURRENT_ROW_ACTIVITY_PROBES
                || !wants_flag && !self.row_chevron_flights.is_empty()
            {
                continue;
            }
            let wants_flag =
                wants_flag && (dirty || self.row_flag_deferred.get(&id) != Some(&revision));
            let wants_marks =
                wants_marks && (dirty || self.row_activity_deferred.get(&id) != Some(&revision));
            if self.should_skip_row_probe(&id, revision, epoch, dirty, wants_flag, wants_marks) {
                continue;
            }
            let cached_marks = self
                .row_activities
                .get(&id)
                .filter(|(rev, _, _)| *rev == revision)
                .and_then(|(_, _, old)| old.marks.as_ref())
                .filter(|marks| !marks.needs_more(&self.task_seen, &id))
                .cloned();
            let native_links = self
                .row_activities
                .get(&id)
                .map(|(_, _, old)| old.native.links.clone())
                .unwrap_or_default();
            // This read starts after the recorded activity. Only later events can supersede it.
            self.row_activity_dirty.remove(&id);
            if dirty {
                self.row_activity_deferred.remove(&id);
                self.row_flag_deferred.remove(&id);
            }
            let (cancel, signal) = CancelToken::new();
            let lane = if wants_flag {
                &mut self.row_activity_flights
            } else {
                &mut self.row_chevron_flights
            };
            if let Some((_, old)) = lane.insert(id.clone(), (epoch, cancel)) {
                old.cancel();
            }
            let job = RowProbeJob {
                id,
                revision,
                epoch,
                coordinator,
                wants_flag,
                wants_marks,
                cached_marks,
                native_links,
                signal,
                reads: self.reads.clone(),
                out: self.row_activity_out.clone(),
                wake: self.wake.clone(),
                backend: self.backend.clone(),
                project: project.clone(),
                seen: self.task_seen.clone(),
                chevron_slot: self.row_chevron_slot.clone(),
            };
            platform::spawn(job.run());
        }
    }
}

struct RowProbeJob {
    id: String,
    revision: u64,
    epoch: u64,
    coordinator: String,
    wants_flag: bool,
    wants_marks: bool,
    cached_marks: Option<Arc<child_activity::Marks>>,
    native_links: HashMap<String, String>,
    signal: CancelSignal,
    reads: Reads,
    out: Sender<(String, u64, u64, Result<RowObservation>)>,
    wake: Wake,
    backend: Backend,
    project: String,
    seen: TaskSeen,
    chevron_slot: Arc<async_lock::Semaphore>,
}

impl RowProbeJob {
    async fn send_stage(&self, result: Result<RowObservation>) {
        if !self.signal.is_cancelled()
            && self
                .out
                .send((self.id.clone(), self.revision, self.epoch, result))
                .await
                .is_ok()
        {
            (self.wake)();
        }
    }

    async fn observe_activity(&self) -> Result<Activity> {
        let read = self
            .backend
            .mission_activity(&self.project, &self.id, 0, None)?;
        read_window(read, &self.reads, &self.signal)
            .await
            .ok_or("cancelled Mission row observation")?
    }

    fn record_activity_sessions(&self, page: &Activity, observation: &mut RowObservation) {
        observation.live_flag_supported = Some(activity_live_supported(page));
        observation.record_session(&self.coordinator);
        for actor in &page.actors {
            observation.record_session(&actor.session_id);
        }
        for child in &page.native_children {
            observation.record_session(&child.session_id);
        }
    }

    fn record_marks_sessions(&self, observation: &mut RowObservation) {
        observation.record_session(&self.coordinator);
        if let Some(marks) = &observation.marks {
            for task in &marks.tasks {
                if let Some(sid) = task.actor_session_id.as_deref() {
                    RowObservation::record_known_session(&mut observation.known_sessions, sid);
                }
            }
        }
    }

    async fn read_flag_stage(&self, observation: &mut RowObservation) -> Result<Option<Activity>> {
        if !self.wants_flag {
            return Ok(None);
        }
        match timeout(Duration::from_secs(30), self.observe_activity()).await {
            Some(Ok(page)) if page.revision >= self.revision => {
                observation.display = RowActivity::from_activity(&page, &self.coordinator);
                observation.flag_observed = true;
                self.record_activity_sessions(&page, observation);
                if page.revision == self.revision {
                    observation.flag_questions.extend(
                        page.questions
                            .iter()
                            .filter(|question| question.actor_session_id == self.coordinator)
                            .cloned(),
                    );
                }
                if self.wants_marks {
                    // The existing flag has its own read deadline. A stalled
                    // task scan or native lookup cannot hide its observation.
                    let flag = RowObservation {
                        display: observation.display,
                        flag_questions: observation.flag_questions.clone(),
                        family_sessions: page
                            .family_sessions
                            .clone()
                            .filter(|_| page.revision == self.revision),
                        known_sessions: observation.known_sessions.clone(),
                        live_flag_supported: observation.live_flag_supported,
                        flag_only: true,
                        flag_attempted: true,
                        flag_observed: true,
                        ..RowObservation::default()
                    };
                    self.send_stage(Ok(flag)).await;
                }
                Ok(Some(page))
            }
            _ if self.wants_marks => {
                let flag = RowObservation {
                    flag_only: true,
                    ..RowObservation::default()
                };
                self.send_stage(Ok(flag)).await;
                Ok(None)
            }
            _ => Err("Mission row observation unavailable".into()),
        }
    }

    async fn collect_actors(&self, activity: Activity, observation: &mut RowObservation) {
        let child_activity::ActorEvidence {
            states: mut actors,
            mut children,
            questions,
        } = child_activity::actor_evidence(
            &self.backend,
            &self.project,
            &self.id,
            activity,
            &self.reads,
            &self.signal,
        )
        .await;
        observation.task_questions = questions;
        if let Some(marks) = &observation.marks {
            child_activity::native::fill_unknown_actors(
                &self.backend,
                &self.coordinator,
                &marks.tasks,
                &mut actors,
                &self.reads,
                &self.signal,
            )
            .await;
            if observation.family_sessions.is_none()
                && marks
                    .tasks
                    .iter()
                    .any(|task| child_activity::needs_native(task, &self.coordinator))
            {
                let direct = child_activity::native::children(
                    &self.backend,
                    &self.project,
                    &self.coordinator,
                    &self.reads,
                    &self.signal,
                )
                .await;
                for child in direct {
                    if !children
                        .iter()
                        .any(|old| old.session_id == child.session_id)
                    {
                        children.push(child);
                    }
                }
            }
            observation.native = child_activity::native::observe(
                &self.backend,
                &self.id,
                &self.coordinator,
                &marks.tasks,
                &children,
                &self.native_links,
                &self.reads,
                &self.signal,
            )
            .await;
        }
        for id in actors.keys() {
            observation.record_session(id);
        }
        for child in &children {
            observation.record_session(&child.session_id);
        }
        for id in observation.native.links.values() {
            RowObservation::record_known_session(&mut observation.known_sessions, id);
        }
        observation.actors = Some(actors);
    }

    async fn execute(&self) -> Result<RowObservation> {
        let mut observation = RowObservation {
            marks: self.cached_marks.clone(),
            flag_attempted: self.wants_flag,
            ..RowObservation::default()
        };
        self.record_marks_sessions(&mut observation);
        let first = self.read_flag_stage(&mut observation).await?;
        let _permit = if self.wants_marks {
            Some(self.chevron_slot.acquire().await)
        } else {
            None
        };
        if self.wants_marks && observation.marks.is_none() {
            observation.marks = child_activity::read_marks(
                &self.backend,
                &self.project,
                &self.id,
                self.revision,
                &self.seen,
                &self.reads,
                &self.signal,
            )
            .await
            .ok()
            .map(Arc::new);
            if observation.marks.is_some() {
                self.record_marks_sessions(&mut observation);
                let stage = RowObservation {
                    marks: observation.marks.clone(),
                    known_sessions: observation.known_sessions.clone(),
                    marks_only: true,
                    ..RowObservation::default()
                };
                self.send_stage(Ok(stage)).await;
            }
        }
        let task = async {
            let needs_actors = observation
                .marks
                .as_ref()
                .is_none_or(|marks| marks.needs_actors());
            observation.activity_attempted = first.is_some() || self.wants_marks && needs_actors;
            if observation.activity_attempted {
                let read = match first {
                    Some(activity)
                        if observation
                            .marks
                            .as_ref()
                            .is_some_and(|marks| marks.revision > activity.revision)
                            && needs_actors =>
                    {
                        self.observe_activity().await
                    }
                    Some(activity) => Ok(activity),
                    None => self.observe_activity().await,
                };
                let mut activity = match read {
                    Ok(activity) => activity,
                    Err(_) if observation.marks.is_some() => return Ok(observation),
                    Err(error) => return Err(error),
                };
                if activity.revision < self.revision {
                    return Ok(observation);
                }
                self.record_activity_sessions(&activity, &mut observation);
                if self.wants_flag {
                    observation.display = RowActivity::from_activity(&activity, &self.coordinator);
                    observation.flag_observed = true;
                }
                if activity.revision
                    == observation
                        .marks
                        .as_ref()
                        .map_or(self.revision, |marks| marks.revision)
                {
                    observation.family_sessions = activity
                        .family_sessions
                        .take()
                        .filter(|_| activity.revision == self.revision);
                    if self.wants_marks {
                        self.collect_actors(activity, &mut observation).await;
                    } else {
                        observation.actors = Some(HashMap::new());
                    }
                } else {
                    observation.actors = Some(HashMap::new());
                }
            }
            Ok(observation)
        };
        timeout(Duration::from_secs(30), task)
            .await
            .ok_or("Mission chevron observation timed out")?
    }

    async fn run(self) {
        if let Some(result) = self.signal.run(self.execute()).await {
            self.send_stage(result).await;
        }
    }
}
