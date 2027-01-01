use super::{Panel, SelectedTask, delete_target, row_activity::RowObservation};
use crate::missions::{one_time, reader::ReaderTarget};
use codenomad_client::missions::{DirectoryChanged, Held, ServerOutdated};

impl Panel {
    pub(in crate::missions) fn sync_workflow_now(&mut self) {
        if !self.reader.is_graph_open() {
            return;
        }
        let Some(snapshot) = self.detail.snapshot.as_ref() else {
            return;
        };
        if self.reader.target().and_then(ReaderTarget::mission_id)
            != Some(snapshot.header.root.id.as_str())
        {
            return;
        }
        let root = &snapshot.header.root;
        let status = crate::missions::view::mission_status_and_tone(
            self,
            &root.id,
            root.status,
            root.run_state,
        );
        let asked: std::collections::HashSet<String> =
            self.questions().by_task.into_keys().collect();
        self.reader.workflow.sync_scene(
            snapshot,
            &self.summaries,
            &asked,
            crate::strings::locale(),
            (status.0.to_owned(), status.1),
        );
    }

    fn select_created_mission(&mut self, id: String, parent_id: Option<String>) {
        // A pre-creation directory cannot prove the new selection is absent.
        self.cancel_summary_read();
        if let Some(pid) = parent_id {
            self.expanded_missions.insert(pid.clone());
            self.ensure_ancestors_expanded(&pid);
        }
        self.select_mission(&id);
        self.expanded_missions.insert(id);
    }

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
            let lane = &mut self.lane;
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
            lane.outdated = matches!(&done.page, Err(error) if error.is::<ServerOutdated>());
            lane.held = done
                .page
                .as_ref()
                .err()
                .and_then(|error| error.downcast_ref::<Held>())
                .cloned();
            let outcome = done.page.map(|page| {
                self.accept(
                    page,
                    #[cfg(not(test))]
                    done.solid_seen,
                )
            });
            match outcome {
                Ok(true) => {
                    self.lane.failed = false;
                    if owed {
                        self.start();
                    }
                }
                Err(error) if self.visible && error.is::<DirectoryChanged>() => {
                    // The Missions kept changing. Keep the last rows until the next pass.
                    self.lane.failed = false;
                    self.passive_refresh = super::PassiveRefresh::Full;
                    self.refresh_due.get_or_insert(self.now + 1.5);
                    (self.wake)();
                }
                _ if owed => self.start(),
                _ => {
                    self.lane.failed = true;
                    if self.visible && self.lane.held.is_some() {
                        // The server tries again by itself and nothing tells when it succeeds.
                        self.passive_refresh = super::PassiveRefresh::Full;
                        self.refresh_due.get_or_insert(self.now + 5.0);
                        (self.wake)();
                    }
                }
            }
        }
        if self.reader_suspended && self.reader.is_open() {
            self.reader_suspended = false;
            self.detail.refresh();
        }
        changed |= self.poll_detail();
        changed |= self.resolve_tasks();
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
        changed |= self.reader.poll_workflow(
            &self.backend,
            reader_project,
            &self.summaries,
            &self.reads,
            &self.wake,
        );
        let (actions_changed, step_effect, ask_refresh) = self.reader.poll_workflow_actions();
        changed |= actions_changed;
        match step_effect {
            crate::missions::reader::workflow::step_edit::StepEditEffect::None => {}
            crate::missions::reader::workflow::step_edit::StepEditEffect::Saved { mission_id } => {
                self.reader.evict_mission_bodies(&mission_id);
                self.reader.invalidate();
                self.reader.workflow.invalidate_sub_mission(&mission_id);
                self.detail.refresh();
                self.refresh();
                changed = true;
            }
            crate::missions::reader::workflow::step_edit::StepEditEffect::Refresh {
                mission_id,
            } => {
                self.reader.workflow.invalidate_sub_mission(&mission_id);
                self.detail.refresh();
                self.refresh();
                changed = true;
            }
        }
        if let Some(mission_id) = ask_refresh {
            self.reader.workflow.invalidate_sub_mission(&mission_id);
            self.detail.refresh();
            self.refresh();
            changed = true;
        }
        self.sync_workflow_now();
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
                self.select_created_mission(id, parent_id);
            }
        }
        if cal_mutated && self.visible {
            self.reread();
        } else if cal_changed
            && self.visible
            && self.calendars.loaded
            && !self.calendars.failed
            && !self.calendars.unavailable
            && self.loaded()
            && self.calendars.entries.iter().any(|cal| {
                cal.current_mission_id().is_some_and(|mid| {
                    !self.summaries.iter().any(|row| row.id == mid)
                        && !prev_cal_missions.iter().any(|(cid, prev_mid)| {
                            cid == &cal.id && prev_mid.as_deref() == Some(mid)
                        })
                })
            })
        {
            self.reread();
        }
        let (one_time_changed, one_time_effect) = self.one_time.poll(&self.backend, &self.wake);
        changed |= one_time_changed;
        changed |= self.briefs.poll();
        match one_time_effect {
            one_time::PollEffect::None => {}
            one_time::PollEffect::Created { id, parent_id } => {
                self.select_created_mission(id, parent_id);
                self.refresh();
            }
            one_time::PollEffect::Updated => {
                self.detail.refresh();
                self.refresh();
            }
            one_time::PollEffect::Deleted(id) => {
                self.cancel_summary_read();
                self.summaries.retain(|row| row.id != id);
                self.expanded_missions.remove(&id);
                self.row_activities.remove(&id);
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = None;
                    self.selected_task = None;
                    self.detail.clear();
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
        let settled = !self.busy()
            && !self.lane.owed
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
        changed | self.poll_row_activities()
    }

    fn poll_detail(&mut self) -> bool {
        let mut changed = false;
        if self.visible
            && let (Some(project), Some(id)) = (&self.project, &self.selected)
        {
            let revision = self
                .summaries
                .iter()
                .find(|row| row.id == *id)
                .map(|row| row.revision);
            changed |= self.detail.poll(
                &self.backend,
                project,
                id,
                revision,
                &self.reads,
                &self.wake,
            );
            if self.detail.live_actors().is_some()
                && let Some(snapshot) = &self.detail.snapshot
            {
                let (revision, freshness, entry) =
                    self.row_activities.entry(id.clone()).or_insert_with(|| {
                        (snapshot.header.root.revision, 0, RowObservation::default())
                    });
                if *revision < snapshot.header.root.revision {
                    *revision = snapshot.header.root.revision;
                    *freshness = 0;
                    *entry = RowObservation::default();
                    changed = true;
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
            changed |= self.detail.poll(
                &self.backend,
                &project,
                &target_id,
                revision,
                &self.reads,
                &self.wake,
            );
        } else if self.selected.is_none() {
            self.detail.clear();
            self.reader.follow_selection(None);
        }
        changed
    }

    /// Follows the open and the selected step through the latest steps of their Mission.
    fn resolve_tasks(&mut self) -> bool {
        let mut changed = false;
        if let Some(ReaderTarget::Task {
            mission_id,
            task_id,
            task_key,
        }) = self.reader.target().cloned()
            && let Some(task) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
                .and_then(|s| s.tasks.find_by_id_or_key(&task_id, &task_key))
        {
            self.reader
                .bind_task_identity(&mission_id, &task.id, &task.key);
        }
        if let Some(st) = self.selected_task.clone() {
            if self.selected.as_deref() != Some(st.mission_id.as_str()) {
                self.selected_task = None;
                changed = true;
            } else if let Some(snap) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == st.mission_id)
            {
                if let Some(task) = snap.tasks.find_by_id_or_key(&st.task_id, &st.task_key) {
                    if st.task_id != task.id || st.task_key != task.key {
                        self.selected_task = Some(SelectedTask {
                            mission_id: st.mission_id,
                            task_id: task.id.clone(),
                            task_key: task.key.clone(),
                        });
                        changed = true;
                    }
                } else {
                    self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
                    self.pending_conversation = None;
                    self.selected_task = None;
                    changed = true;
                }
            }
        }
        changed
    }
}
