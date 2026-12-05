use super::{
    Kind, Panel,
    row_activity::{
        MAX_CONCURRENT_ROW_ACTIVITY_PROBES, ROW_ACTIVITY_INTERVAL, RowObservation,
        flag_probe_wanted, row_probe_targets, task_marks_wanted,
    },
};
use crate::{
    missions::{
        child_activity,
        detail::{CancelToken, read_window},
        observation::RowActivity,
    },
    platform,
};
use codenomad_client::{missions::TaskMark, runtime::timeout};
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
                    }
                    if !activity.flag_observed {
                        activity.display = old.display;
                        if *old_revision == revision {
                            activity.flag_questions = std::mem::take(&mut old.flag_questions);
                        }
                    }
                }
                let superseded = self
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
            .filter(|row| {
                flag_probe_wanted(row) || task_marks_wanted(row, self.task_seen.through(&row.id))
            })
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
        let mut active: Vec<_> =
            row_probe_targets(&self.summaries, self.selected.as_deref(), &self.task_seen)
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
            if !(wants_flag || wants_marks)
                || !dirty
                    && self.row_activities.get(&id).is_some_and(
                        |(rev, cached_epoch, observation)| {
                            *rev == revision
                                && *cached_epoch == epoch
                                && (!wants_flag || observation.flag_attempted)
                                && (!wants_flag
                                    && observation.marks.as_ref().is_some_and(|marks| {
                                        !marks.tasks.iter().any(TaskMark::live)
                                    })
                                    || observation.activity_attempted)
                        },
                    )
                || self
                    .row_activity_flights
                    .get(&id)
                    .or_else(|| self.row_chevron_flights.get(&id))
                    .is_some_and(|(flight_epoch, _)| *flight_epoch == epoch)
            {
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
            let reads = self.reads.clone();
            let out = self.row_activity_out.clone();
            let wake = self.wake.clone();
            let backend = self.backend.clone();
            let project = project.clone();
            let seen = self.task_seen.clone();
            let chevron_slot = self.row_chevron_slot.clone();
            platform::spawn(async move {
                let observe = async || {
                    let read = backend.mission_activity(&project, &id, 0, None)?;
                    read_window(read, &reads, &signal)
                        .await
                        .ok_or("cancelled Mission row observation")?
                };
                let work = async {
                    let mut observation = RowObservation {
                        marks: cached_marks,
                        flag_attempted: wants_flag,
                        ..RowObservation::default()
                    };
                    let first = if wants_flag {
                        match timeout(Duration::from_secs(30), observe()).await {
                            Some(Ok(page)) if page.revision >= revision => {
                                observation.display =
                                    RowActivity::from_activity(&page, &coordinator);
                                observation.flag_observed = true;
                                if page.revision == revision {
                                    observation.flag_questions.extend(
                                        page.questions
                                            .iter()
                                            .filter(|question| {
                                                question.actor_session_id == coordinator
                                            })
                                            .cloned(),
                                    );
                                }
                                if wants_marks && !signal.is_cancelled() {
                                    // The existing flag has its own read deadline. A stalled
                                    // task scan or native lookup cannot hide its observation.
                                    let flag = RowObservation {
                                        display: observation.display,
                                        flag_questions: observation.flag_questions.clone(),
                                        family_sessions: page
                                            .family_sessions
                                            .clone()
                                            .filter(|_| page.revision == revision),
                                        flag_only: true,
                                        flag_attempted: true,
                                        ..RowObservation::default()
                                    };
                                    if out
                                        .send((id.clone(), revision, epoch, Ok(flag)))
                                        .await
                                        .is_ok()
                                    {
                                        wake();
                                    }
                                }
                                Some(page)
                            }
                            _ if wants_marks => {
                                let flag = RowObservation {
                                    flag_only: true,
                                    ..RowObservation::default()
                                };
                                if !signal.is_cancelled()
                                    && out
                                        .send((id.clone(), revision, epoch, Ok(flag)))
                                        .await
                                        .is_ok()
                                {
                                    wake();
                                }
                                None
                            }
                            _ => return Err("Mission row observation unavailable".into()),
                        }
                    } else {
                        None
                    };
                    let _permit = if wants_marks {
                        Some(chevron_slot.acquire().await)
                    } else {
                        None
                    };
                    if wants_marks && observation.marks.is_none() {
                        observation.marks = child_activity::read_marks(
                            &backend, &project, &id, revision, &seen, &reads, &signal,
                        )
                        .await
                        .ok()
                        .map(Arc::new);
                        if observation.marks.is_some() && !signal.is_cancelled() {
                            let stage = RowObservation {
                                marks: observation.marks.clone(),
                                marks_only: true,
                                ..RowObservation::default()
                            };
                            if out
                                .send((id.clone(), revision, epoch, Ok(stage)))
                                .await
                                .is_ok()
                            {
                                wake();
                            }
                        }
                    }
                    let task = async {
                        let needs_actors = observation
                            .marks
                            .as_ref()
                            .is_none_or(|marks| marks.tasks.iter().any(TaskMark::live));
                        observation.activity_attempted =
                            first.is_some() || wants_marks && needs_actors;
                        if observation.activity_attempted {
                            let read = match first {
                                Some(activity)
                                    if observation.marks.as_ref().is_some_and(|marks| {
                                        marks.revision > activity.revision
                                    }) && needs_actors =>
                                {
                                    observe().await
                                }
                                Some(activity) => Ok(activity),
                                None => observe().await,
                            };
                            let mut activity = match read {
                                Ok(activity) => activity,
                                Err(_) if observation.marks.is_some() => return Ok(observation),
                                Err(error) => return Err(error),
                            };
                            if activity.revision < revision {
                                return Ok(observation);
                            }
                            if wants_flag {
                                observation.display =
                                    RowActivity::from_activity(&activity, &coordinator);
                                observation.flag_observed = true;
                            }
                            if activity.revision
                                == observation
                                    .marks
                                    .as_ref()
                                    .map_or(revision, |marks| marks.revision)
                            {
                                observation.family_sessions = activity
                                    .family_sessions
                                    .take()
                                    .filter(|_| activity.revision == revision);
                                if wants_marks {
                                    let child_activity::ActorEvidence {
                                        states: mut actors,
                                        mut children,
                                        questions,
                                    } = child_activity::actor_evidence(
                                        &backend, &project, &id, activity, &reads, &signal,
                                    )
                                    .await;
                                    observation.task_questions = questions;
                                    if let Some(marks) = &observation.marks {
                                        child_activity::native::fill_unknown_actors(
                                            &backend,
                                            &coordinator,
                                            &marks.tasks,
                                            &mut actors,
                                            &reads,
                                            &signal,
                                        )
                                        .await;
                                        if observation.family_sessions.is_none()
                                            && marks.tasks.iter().any(|task| {
                                                child_activity::needs_native(task, &coordinator)
                                            })
                                        {
                                            let direct = child_activity::native::children(
                                                &backend,
                                                &project,
                                                &coordinator,
                                                &reads,
                                                &signal,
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
                                            &backend,
                                            &id,
                                            &coordinator,
                                            &marks.tasks,
                                            &children,
                                            &native_links,
                                            &reads,
                                            &signal,
                                        )
                                        .await;
                                    }
                                    observation.actors = Some(actors);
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
                };
                if let Some(result) = signal.run(work).await
                    && !signal.is_cancelled()
                    && out.send((id, revision, epoch, result)).await.is_ok()
                {
                    wake();
                }
            });
        }
    }
}
