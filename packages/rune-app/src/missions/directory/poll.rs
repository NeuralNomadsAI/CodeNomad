use super::{KINDS, Kind, Panel, Read, SelectedTask, delete_target, row_activity::RowObservation};
use crate::missions::{observation::Observation, one_time, reader::ReaderTarget};
use codenomad_client::missions::DirectoryChanged;

impl Panel {
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(supported) = self
            .capability
            .as_ref()
            .and_then(|(_, r)| r.try_recv().ok())
        {
            self.capability = None;
            self.supported = supported;
            changed = self.supported();
        }
        while let Ok(done) = self.incoming.try_recv() {
            let lane = &mut self.lanes[done.kind as usize];
            if lane
                .active
                .as_ref()
                .is_none_or(|(serial, _)| *serial != done.serial)
            {
                continue;
            }
            lane.active = None;
            changed = true;
            let owed = std::mem::take(&mut lane.owed);
            let keep_failed_more = done.read == Read::Refresh && lane.failed == Some(Read::More);
            let order = keep_failed_more
                .then(|| lane.window.as_ref().map(|w| w.order.clone()))
                .flatten();
            let outcome = done.page.map(|page| {
                self.accept(
                    done.kind,
                    done.read,
                    page,
                    #[cfg(not(test))]
                    done.solid_seen,
                )
            });
            match outcome {
                Ok(true) => {
                    let lane = &mut self.lanes[done.kind as usize];
                    lane.failed = order.map(|order| {
                        if lane
                            .window
                            .as_ref()
                            .is_some_and(|window| window.order == order)
                        {
                            Read::More
                        } else {
                            Read::Refresh
                        }
                    });
                    if owed {
                        self.start(done.kind, Read::Refresh);
                    }
                }
                Err(error) if error.is::<DirectoryChanged>() => {
                    self.lanes[done.kind as usize].failed = Some(Read::Refresh);
                }
                _ => self.lanes[done.kind as usize].failed = Some(done.read),
            }
        }
        if self.reader_suspended && self.reader.is_open() {
            self.reader_suspended = false;
            self.detail.refresh();
            self.observation.refresh();
        }
        changed |= self.poll_detail_and_observation();
        changed |= self.poll_task_lookups();
        let reader_project = self.project.as_deref().or_else(|| {
            self.detail
                .snapshot
                .as_ref()
                .map(|s| s.header.root.project_id())
        });
        changed |= self.reader.poll(
            &self.backend,
            reader_project,
            self.detail.snapshot.as_ref(),
            &self.reads,
            &self.wake,
        );
        let prev_cal_missions: Vec<(String, Option<String>)> = if self.calendars.has_incoming() {
            self.calendars
                .entries
                .iter()
                .map(|cal| (cal.id.clone(), cal.current_mission_id().map(str::to_owned)))
                .collect()
        } else {
            Vec::new()
        };
        let (cal_changed, cal_mutated, cal_created) =
            self.calendars
                .poll(self.visible, &self.backend, &self.reads, &self.wake);
        changed |= cal_changed;
        if self.calendars.take_creation_refusal()
            && let Some(calendar) = self
                .one_time
                .create_draft_mut()
                .and_then(|draft| draft.calendar.as_mut())
        {
            calendar.last_request = None;
        }
        if let Some((calendar_id, mission_id)) = cal_created {
            let parent_id = self
                .one_time
                .create_draft_mut()
                .and_then(|draft| draft.parent_id.clone());
            if self.one_time.settle_calendar_creation(&calendar_id)
                && let Some(id) = mission_id
            {
                let lane = &mut self.lanes[Kind::Summaries as usize];
                if let Some((_, cancel)) = lane.active.take() {
                    cancel.cancel();
                }
                lane.owed = false;
                if let Some(pid) = parent_id {
                    self.expanded_missions.insert(pid.clone());
                    self.ensure_ancestors_expanded(&pid);
                }
                self.select_mission(&id);
                self.expanded_missions.insert(id);
            }
        }
        if cal_mutated && self.visible {
            for kind in KINDS {
                if self.busy(kind) {
                    self.lanes[kind as usize].owed = true;
                } else {
                    self.start(kind, Read::Refresh);
                }
            }
        } else if cal_changed
            && self.visible
            && self.calendars.loaded
            && !self.calendars.failed
            && !self.calendars.unavailable
            && self.loaded(Kind::Summaries)
            && self.calendars.entries.iter().any(|cal| {
                cal.current_mission_id().is_some_and(|mid| {
                    !self.summaries.iter().any(|row| row.id == mid)
                        && !prev_cal_missions.iter().any(|(cid, prev_mid)| {
                            cid == &cal.id && prev_mid.as_deref() == Some(mid)
                        })
                })
            })
        {
            if self.busy(Kind::Summaries) {
                self.lanes[Kind::Summaries as usize].owed = true;
            } else {
                self.start(Kind::Summaries, Read::Refresh);
            }
        }
        let (one_time_changed, one_time_effect) = self.one_time.poll(&self.backend);
        changed |= one_time_changed;
        changed |= self.briefs.poll();
        match one_time_effect {
            one_time::PollEffect::None => {}
            one_time::PollEffect::Created { id, parent_id } => {
                if let Some(pid) = parent_id {
                    self.expanded_missions.insert(pid.clone());
                    self.ensure_ancestors_expanded(&pid);
                }
                self.selected = Some(id.clone());
                self.expanded_missions.insert(id);
                self.refresh();
            }
            one_time::PollEffect::Updated => {
                self.detail.refresh();
                self.refresh();
            }
            one_time::PollEffect::Deleted(id) => {
                self.summaries.retain(|row| row.id != id);
                self.expanded_missions.remove(&id);
                self.row_activities.remove(&id);
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = None;
                    self.selected_task = None;
                    self.detail.clear();
                    self.observation = Observation::default();
                    self.reader.follow_selection(None);
                }
                self.refresh();
            }
            one_time::PollEffect::RefreshDirectory => {
                self.refresh();
            }
        }
        // The detail of the Mission being deleted may hold a newer revision than its row; a
        // hidden panel does not poll it, so only a visible one waits for it.
        let settled = !self.busy(Kind::Summaries)
            && !self.lanes[Kind::Summaries as usize].owed
            && !(self.visible
                && self
                    .one_time
                    .deleting()
                    .is_some_and(|id| self.detail.loading(id)));
        let (summaries, detail) = (&self.summaries, &self.detail);
        self.one_time
            .advance_delete(&self.backend, &self.wake, settled, |id| {
                delete_target(summaries, detail, id)
            });
        changed |= self.poll_row_activities();
        changed | self.poll_control_fields()
    }

    fn poll_detail_and_observation(&mut self) -> bool {
        let mut changed = false;
        if self.visible
            && let (Some(project), Some(id)) = (&self.project, &self.selected)
        {
            let revision = self
                .summaries
                .iter()
                .find(|row| row.id == *id)
                .map(|row| row.revision);
            let floor = self.detail.revision_floor(id, revision);
            changed |= self.observation.settle(floor, self.now, &self.wake);
            changed |= self.detail.poll(
                &self.backend,
                project,
                id,
                revision.max(self.observation.revision()),
                &self.reads,
                &self.wake,
            );
            if let Some(snapshot) = &self.detail.snapshot {
                changed |= self.observation.poll(
                    &self.backend,
                    project,
                    id,
                    snapshot.header.root.revision,
                    &self.reads,
                    &self.wake,
                );
                let coord = snapshot.header.root.coordinator_session_id();
                if let Some(live) = self.observation.row_activity(coord) {
                    let (revision, freshness, entry) =
                        self.row_activities.entry(id.clone()).or_insert_with(|| {
                            (snapshot.header.root.revision, 0, RowObservation::default())
                        });
                    if *revision <= snapshot.header.root.revision {
                        if *revision != snapshot.header.root.revision {
                            *revision = snapshot.header.root.revision;
                            *freshness = 0;
                            *entry = RowObservation::default();
                        }
                        changed |= entry.display != live;
                        entry.display = live;
                    }
                }
            }
        } else if self.reader.is_open()
            && let Some(project) = self
                .project
                .as_deref()
                .or_else(|| {
                    self.detail
                        .snapshot
                        .as_ref()
                        .map(|s| s.header.root.project_id())
                })
                .map(str::to_owned)
            && let Some(target_id) = self
                .reader
                .target()
                .and_then(|t| t.mission_id())
                .map(str::to_owned)
        {
            let revision = self
                .summaries
                .iter()
                .find(|row| row.id == target_id)
                .map(|row| row.revision);
            let floor = self.detail.revision_floor(&target_id, revision);
            changed |= self.observation.settle(floor, self.now, &self.wake);
            changed |= self.detail.poll(
                &self.backend,
                &project,
                &target_id,
                floor.max(self.observation.revision()),
                &self.reads,
                &self.wake,
            );
            if let Some(snapshot) = &self.detail.snapshot
                && snapshot.header.root.id == target_id
            {
                changed |= self.observation.poll(
                    &self.backend,
                    &project,
                    &target_id,
                    snapshot.header.root.revision,
                    &self.reads,
                    &self.wake,
                );
            }
        } else if self.selected.is_none() {
            self.detail.clear();
            self.observation = Observation::default();
            self.reader.follow_selection(None);
        }
        changed
    }

    fn poll_task_lookups(&mut self) -> bool {
        // Resolve or dispatch pending off-page task lookups AFTER detail.poll() so a lookup queued
        // behind Refresh/More/Attention starts in the same cycle once detail settles.
        let mut changed = false;
        let mut started_lookup = false;
        if let Some((mid, tkey)) = self
            .reader
            .pending_lookup()
            .map(|(m, k)| (m.to_owned(), k.to_owned()))
            && let Some((found, exhausted)) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mid)
                .map(|s| {
                    (
                        s.tasks
                            .find_by_key(&tkey)
                            .map(|t| (t.id.clone(), t.key.clone())),
                        s.tasks.len() >= s.header.tasks.page.total,
                    )
                })
        {
            if let Some((tid, key)) = found {
                self.selected_task = Some(SelectedTask {
                    mission_id: mid.clone(),
                    task_id: tid.clone(),
                    task_key: key.clone(),
                });
                self.acknowledge_task(&mid, &tid, &key);
                self.reader.resolve_lookup(mid, tid, key);
                changed = true;
            } else if self.detail.take_lookup_failed("", &tkey) {
                self.reader.fail_lookup_error(tkey);
                changed = true;
            } else if exhausted || self.detail.lookup_settled("", &tkey) {
                self.reader.fail_lookup(tkey);
                changed = true;
            } else if !self.detail.busy() {
                self.detail.lookup_task(None, Some(&tkey));
                started_lookup = true;
            }
        }
        let mut lookup_failed_for: Option<(String, String)> = None;
        if let Some(ReaderTarget::Task {
            mission_id,
            task_id,
            task_key,
        }) = self.reader.target().cloned()
            && let Some((found, has_more)) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
                .map(|s| {
                    (
                        s.tasks
                            .find_by_id_or_key(&task_id, &task_key)
                            .map(|t| (t.id.clone(), t.key.clone())),
                        s.tasks.len() < s.header.tasks.page.total,
                    )
                })
        {
            if let Some((id, key)) = found {
                self.reader.bind_task_identity(&mission_id, &id, &key);
                if self.reader.lookup_failed() == Some(key.as_str()) {
                    self.reader.clear_lookup_error();
                }
            } else if self.detail.take_lookup_failed(&task_id, &task_key) {
                lookup_failed_for = Some((task_id.clone(), task_key.clone()));
                self.reader.fail_lookup_error(task_key);
                changed = true;
            } else if !self.detail.busy()
                && self.reader.lookup_failed().is_none()
                && !self.detail.lookup_settled(&task_id, &task_key)
                && has_more
            {
                self.detail.lookup_task(
                    (!task_id.is_empty()).then_some(task_id.as_str()),
                    (!task_key.is_empty()).then_some(task_key.as_str()),
                );
                started_lookup = true;
            }
        }
        if let Some(st) = self.selected_task.clone() {
            if self.selected.as_deref() != Some(st.mission_id.as_str()) {
                self.selected_task = None;
                self.selected_task_lookup_failed = None;
                changed = true;
            } else if let Some(snap) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == st.mission_id)
            {
                if let Some(task) = snap.tasks.find_by_id_or_key(&st.task_id, &st.task_key) {
                    self.selected_task_lookup_failed = None;
                    if st.task_id != task.id || st.task_key != task.key {
                        self.selected_task = Some(SelectedTask {
                            mission_id: st.mission_id,
                            task_id: task.id.clone(),
                            task_key: task.key.clone(),
                        });
                        changed = true;
                    }
                } else {
                    let has_more = snap.tasks.len() < snap.header.tasks.page.total;
                    let reader_consumed_failure =
                        lookup_failed_for.as_ref().is_some_and(|(fid, fkey)| {
                            (!fid.is_empty() && fid == &st.task_id)
                                || (!fkey.is_empty() && fkey == &st.task_key)
                        }) || self
                            .reader
                            .lookup_failed()
                            .is_some_and(|fkey| fkey == st.task_key);
                    let lookup_failed = reader_consumed_failure
                        || self.detail.take_lookup_failed(&st.task_id, &st.task_key);
                    let failed_key = (st.task_id.clone(), st.task_key.clone());
                    if lookup_failed {
                        if self.selected_task_lookup_failed.as_ref() != Some(&failed_key) {
                            self.selected_task_lookup_failed = Some(failed_key);
                            changed = true;
                        }
                    } else if !has_more || self.detail.lookup_settled(&st.task_id, &st.task_key) {
                        self.pending_conversation = None;
                        self.selected_task = None;
                        self.selected_task_lookup_failed = None;
                        changed = true;
                    } else if (self.visible || self.reader.is_open())
                        && !self.detail.busy()
                        && self.selected_task_lookup_failed.as_ref() != Some(&failed_key)
                    {
                        self.detail.lookup_task(
                            (!st.task_id.is_empty()).then_some(st.task_id.as_str()),
                            (!st.task_key.is_empty()).then_some(st.task_key.as_str()),
                        );
                        started_lookup = true;
                    }
                }
            }
        }
        if started_lookup
            && let Some(snapshot) = &self.detail.snapshot
            && let Some(project) = self
                .project
                .as_deref()
                .or(Some(snapshot.header.root.project_id()))
                .map(str::to_owned)
        {
            let target_id = snapshot.header.root.id.clone();
            changed |= self.detail.poll(
                &self.backend,
                &project,
                &target_id,
                None,
                &self.reads,
                &self.wake,
            );
        }
        changed
    }
}
