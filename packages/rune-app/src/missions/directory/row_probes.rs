use super::{
    Panel,
    row_activity::{
        MAX_CONCURRENT_ROW_ACTIVITY_PROBES, ROW_ACTIVITY_INTERVAL, RowObservation,
        flag_probe_wanted,
    },
};
use crate::{
    missions::{
        child_activity,
        detail::{CancelSignal, CancelToken},
    },
    platform::{self, reads::Reads},
};
use codenomad_client::{
    Sender, Wake,
    backend::Backend,
    history::{Result, valid_id},
    missions::{ActorState, MissionMap},
    runtime::timeout,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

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
            if let Ok(stage) = &result
                && stage.staged
            {
                // The native reads that follow leave the flag lane to the next row.
                if let Some(flight) = self.row_activity_flights.remove(&id) {
                    self.row_chevron_flights.insert(id.clone(), flight);
                    self.row_activity_settled = Some(self.now);
                    row_activity_settled = true;
                }
                if epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == id && row.revision == revision)
                {
                    let current = self
                        .row_activity_dirty
                        .get(&id)
                        .is_none_or(|change| !change.affects(stage));
                    let (old_revision, freshness, entry) =
                        self.row_activities.entry(id).or_default();
                    if *old_revision != revision {
                        *old_revision = revision;
                        *freshness = 0;
                        *entry = RowObservation::default();
                    }
                    entry.marks.clone_from(&stage.marks);
                    entry
                        .known_sessions
                        .extend(stage.known_sessions.iter().cloned());
                    if stage.flag_observed {
                        entry.activity_read = true;
                        entry.flag_observed = true;
                        if current {
                            *freshness = epoch;
                        }
                    }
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
                if let Some((old_revision, _, old)) = self.row_activities.get_mut(&id) {
                    if activity.actors.is_none() && *old_revision == revision {
                        activity.actors = old.actors.take();
                        activity.native = std::mem::take(&mut old.native);
                    }
                    if *old_revision == revision {
                        activity.detail_marks = old.detail_marks.take();
                        activity
                            .known_sessions
                            .extend(old.known_sessions.iter().cloned());
                        activity.activity_read |= old.activity_read;
                        activity.flag_observed |= old.flag_observed;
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
                let superseded = can_change
                    && self
                        .row_activity_dirty
                        .get(&id)
                        .is_some_and(|change| change.affects(&activity));
                if !superseded {
                    self.row_activity_dirty.remove(&id);
                    self.row_activity_deferred.remove(&id);
                    if activity.flag_observed {
                        self.row_flag_deferred.remove(&id);
                    }
                }
                // Keep the last good display. An overlapping event fences this result's
                // family scope and owes one trailing read.
                activity
                    .remove_settled_child_marks(|request| !self.settled_requests.contains(request));
                self.row_activities
                    .insert(id, (revision, if superseded { 0 } else { epoch }, activity));
                changed = true;
            }
        }
        if row_activity_settled && self.visible {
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
        for (id, (_, epoch, _)) in &mut self.row_activities {
            if !probe_ids.contains(id.as_str()) {
                *epoch = 0;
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
        if self.busy() {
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
                native_links,
                signal,
                reads: self.reads.clone(),
                out: self.row_activity_out.clone(),
                wake: self.wake.clone(),
                backend: self.backend.clone(),
                project: project.clone(),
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
    native_links: HashMap<String, String>,
    signal: CancelSignal,
    reads: Reads,
    out: Sender<(String, u64, u64, Result<RowObservation>)>,
    wake: Wake,
    backend: Backend,
    project: String,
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

    async fn read_map(&self) -> Result<MissionMap> {
        let read = self.signal.with_background(
            &self.reads,
            self.backend.mission_map(&self.project, &self.id),
        );
        let map = timeout(Duration::from_secs(30), read)
            .await
            .ok_or("Mission row observation timed out")?
            .ok_or("cancelled Mission row observation")??;
        if map.header.root.revision < self.revision {
            return Err("Mission row observation unavailable".into());
        }
        Ok(map)
    }

    async fn collect_actors(
        &self,
        marks: &child_activity::Marks,
        mut actors: HashMap<String, ActorState>,
        observation: &mut RowObservation,
    ) {
        child_activity::native::fill_unknown_actors(
            &self.backend,
            &self.coordinator,
            &marks.tasks,
            &mut actors,
            &self.reads,
            &self.signal,
        )
        .await;
        let mut children = Vec::new();
        if marks
            .tasks
            .iter()
            .any(|task| child_activity::needs_native(task, &self.coordinator))
        {
            children = child_activity::native::children(
                &self.backend,
                &self.project,
                &self.coordinator,
                &self.reads,
                &self.signal,
            )
            .await;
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
        for child in &children {
            observation.record_session(child);
        }
        for id in observation.native.links.values() {
            RowObservation::record_known_session(&mut observation.known_sessions, id);
        }
        observation.actors = Some(actors);
    }

    async fn execute(&self) -> Result<RowObservation> {
        let map = self.read_map().await?;
        let marks = Arc::new(child_activity::Marks::from_map(&map));
        let actors: HashMap<String, ActorState> =
            std::iter::once(map.header.root.coordinator_session_id())
                .chain(
                    marks
                        .tasks
                        .iter()
                        .filter_map(|task| task.actor_session_id.as_deref()),
                )
                .filter(|id| valid_id(id))
                .map(|id| (id.to_owned(), ActorState::Unknown))
                .collect();
        let mut observation = RowObservation {
            marks: Some(marks.clone()),
            activity_read: true,
            flag_attempted: self.wants_flag,
            flag_observed: self.wants_flag,
            ..RowObservation::default()
        };
        observation.record_session(&self.coordinator);
        for id in actors.keys() {
            observation.record_session(id);
        }
        if !self.wants_marks {
            observation.activity_attempted = true;
            observation.actors = Some(HashMap::new());
            return Ok(observation);
        }
        // The flag and the steps show before a stalled native lookup can answer.
        self.send_stage(Ok(RowObservation {
            staged: true,
            marks: observation.marks.clone(),
            known_sessions: observation.known_sessions.clone(),
            activity_read: true,
            flag_observed: self.wants_flag,
            ..RowObservation::default()
        }))
        .await;
        let _permit = self.chevron_slot.acquire().await;
        observation.activity_attempted = self.wants_flag || marks.needs_actors();
        if observation.activity_attempted {
            timeout(
                Duration::from_secs(30),
                self.collect_actors(&marks, actors, &mut observation),
            )
            .await
            .ok_or("Mission chevron observation timed out")?;
        }
        Ok(observation)
    }

    async fn run(self) {
        if let Some(result) = self.signal.run(self.execute()).await {
            self.send_stage(result).await;
        }
    }
}
