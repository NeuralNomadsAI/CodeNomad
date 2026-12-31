use super::{Panel, SelectedTask, row_activity::RowObservation};
use crate::missions::{
    child_activity, reader::ReaderTarget, task_rows, task_seen::Acknowledgement,
};
use codenomad_client::missions::{ActorState, RequestIdentity, Status, TaskStatus};
use std::collections::{HashMap, HashSet};

impl Panel {
    pub(in crate::missions) fn selected_conversation(&self) -> Option<String> {
        let id = self.selected.as_deref()?;
        let snapshot = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == id);
        if let Some(selected) = self.selected_task.as_ref().filter(|t| t.mission_id == id) {
            let snap = snapshot?;
            let task = snap
                .tasks
                .find_by_id_or_key(&selected.task_id, &selected.task_key)?;
            return task_rows::task_conversation_with_actors(
                snap.header.root.coordinator_session_id(),
                &self.detail.current_actors(),
                task,
            );
        }
        let summary = self.summaries.iter().find(|r| r.id == id);
        let root = snapshot.map(|s| &s.header.root);
        root.filter(|r| summary.is_none_or(|s| r.revision >= s.revision))
            .map(|r| r.coordinator_session_id())
            .or_else(|| summary.map(|s| s.coordinator_session_id.as_str()))
            .filter(|sid| !sid.is_empty() && *sid != "global" && !sid.starts_with("pending:"))
            .map(str::to_owned)
    }

    pub(in crate::missions) fn toggle_conversation(&mut self) {
        self.follow_conversation = !self.follow_conversation;
        self.overflow_menu_open = false;
        self.close_reader();
        self.queue_conversation();
    }

    fn queue_conversation(&mut self) {
        self.pending_conversation = self
            .follow_conversation
            .then(|| super::PendingConversation {
                epoch: self.navigation_epoch(),
                ticket: None,
                question: None,
            });
        if self.follow_conversation {
            (self.wake)();
        }
    }

    // Row activation also reveals its question. The toolbar always targets the owner.
    pub(in crate::missions) fn activate_selected_question(&mut self) -> Option<RequestIdentity> {
        let question = self.selected_question()?;
        if let Some(pending) = &mut self.pending_conversation {
            pending.question = Some(question);
            None
        } else {
            Some(question)
        }
    }

    pub(crate) fn has_pending_conversation(&self) -> bool {
        self.pending_conversation.is_some()
    }

    #[cfg(test)]
    pub(crate) fn take_pending_conversation(
        &mut self,
        only_session: Option<&str>,
    ) -> Option<(String, Option<RequestIdentity>)> {
        self.take_pending_conversation_at(only_session, None)
    }

    pub(crate) fn take_pending_conversation_at(
        &mut self,
        only_session: Option<&str>,
        current_ticket: Option<u64>,
    ) -> Option<(String, Option<RequestIdentity>)> {
        let pending = self.pending_conversation.as_ref()?;
        if pending.epoch != self.navigation_epoch()
            || !self.visible
            || pending
                .ticket
                .is_some_and(|ticket| current_ticket.is_some_and(|current| current != ticket))
        {
            self.pending_conversation = None;
            return None;
        }
        let question = pending
            .question
            .as_ref()
            .filter(|q| self.matches_active_question(q))
            .cloned();
        let id = question
            .as_ref()
            .map(|q| q.session_id.clone())
            .or_else(|| self.selected_conversation())?;
        if only_session.is_some_and(|active| active != id) {
            return None;
        }
        self.pending_conversation = None;
        Some((id, question))
    }

    /// Re-queues conversation follow when an in-flight switch became stale without the user
    /// changing selection or leaving follow mode (for example, task reassignment during open).
    /// Fenced by `ticket` so any newer navigation outside Missions disarms a deferred retry.
    pub(crate) fn retry_followed_conversation(&mut self, epoch: (u64, u64), ticket: u64) {
        if self.follow_conversation
            && !self.reader.is_open()
            && self.visible
            && self.navigation_epoch() == epoch
            && self.pending_conversation.is_none()
        {
            self.pending_conversation = Some(super::PendingConversation {
                epoch,
                ticket: Some(ticket),
                question: None,
            });
            (self.wake)();
        }
    }

    /// Re-verifies that `session_id` is still the exact destination of the active task or mission
    /// before completing an asynchronous Open conversation switch.
    pub(crate) fn matches_active_conversation_target(&self, session_id: &str) -> bool {
        if self.follow_conversation && !self.reader.is_open() {
            return self.selected_conversation().as_deref() == Some(session_id);
        }
        let active_task = match self.reader.target() {
            Some(ReaderTarget::Task {
                mission_id,
                task_id,
                task_key,
            }) => Some((mission_id.as_str(), task_id.as_str(), task_key.as_str())),
            _ => self.selected_task.as_ref().map(|st| {
                (
                    st.mission_id.as_str(),
                    st.task_id.as_str(),
                    st.task_key.as_str(),
                )
            }),
        };
        if let Some((mission_id, task_id, task_key)) = active_task {
            let Some(snap) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
            else {
                return false;
            };
            let Some(task) = snap.tasks.find_by_id_or_key(task_id, task_key) else {
                return false;
            };
            let actors = self.detail.current_actors();
            return task_rows::task_conversation_with_actors(
                snap.header.root.coordinator_session_id(),
                &actors,
                task,
            )
            .as_deref()
                == Some(session_id);
        }
        self.owns_conversation_target(session_id)
    }

    pub(crate) fn owns_conversation_target(&self, session_id: &str) -> bool {
        if self.selected_conversation().as_deref() == Some(session_id) {
            return true;
        }
        if self.calendars.owns_conversation(session_id) {
            return true;
        }
        let Some(snapshot) = &self.detail.snapshot else {
            return false;
        };
        if snapshot.header.root.coordinator_session_id() == session_id {
            return true;
        }
        session_id != "global" && self.detail.includes_actor(session_id)
    }

    pub(in crate::missions) fn toggle_overview(&mut self, id: &str) -> bool {
        self.follow_conversation = false;
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        if self.reader.is_overview_open(id) {
            self.reader.close();
            false
        } else {
            if self.selected.as_deref() != Some(id) {
                self.select(id);
            }
            self.reader.open_overview(id.to_owned());
            (self.wake)();
            true
        }
    }

    pub(in crate::missions) fn toggle_task(
        &mut self,
        mission_id: &str,
        task_id: &str,
        task_key: &str,
    ) -> bool {
        self.follow_conversation = false;
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        if self.reader.is_task_open(mission_id, task_id) {
            self.reader.close();
            false
        } else {
            if self.selected.as_deref() != Some(mission_id) {
                self.select(mission_id);
            }
            self.selected_task = Some(SelectedTask {
                mission_id: mission_id.to_owned(),
                task_id: task_id.to_owned(),
                task_key: task_key.to_owned(),
            });
            self.acknowledge_task(mission_id, task_id, task_key);
            self.reader.open_task(
                mission_id.to_owned(),
                task_id.to_owned(),
                task_key.to_owned(),
            );
            (self.wake)();
            true
        }
    }

    pub(in crate::missions) fn select(&mut self, id: &str) {
        if self.summaries.iter().any(|row| row.id == id) {
            self.select_mission(id);
        }
    }

    pub(in crate::missions) fn select_mission(&mut self, id: &str) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.selected_task = None;
        self.overflow_menu_open = false;
        if self.selected.as_deref() != Some(id) {
            self.briefs.close_selected();
            if let Some(previous) = &self.selected {
                if let Some(snap) = &self.detail.snapshot
                    && snap.header.root.id == *previous
                    && let Some(summary) = self.summaries.iter().find(|row| row.id == *previous)
                {
                    let (revision, _, entry) =
                        self.row_activities.entry(previous.clone()).or_default();
                    if *revision != summary.revision {
                        *revision = summary.revision;
                        *entry = RowObservation::default();
                    }
                    if entry
                        .marks
                        .as_ref()
                        .is_none_or(|marks| marks.revision < snap.header.root.revision)
                    {
                        entry.detail_marks =
                            Some(child_activity::Marks::from_detail(snap, summary.updated_at));
                    }
                }
                if let Some((revision, freshness, entry)) = self.row_activities.get_mut(previous) {
                    if let Some(actors) = self.detail.live_actors()
                        && self
                            .detail
                            .snapshot
                            .as_ref()
                            .is_some_and(|snap| snap.header.root.revision == *revision)
                    {
                        entry
                            .actors
                            .get_or_insert_with(HashMap::new)
                            .extend(actors.iter().map(|id| (id.clone(), ActorState::Unknown)));
                    }
                    *freshness = 0;
                }
                self.row_activity_deferred.remove(previous);
                self.row_flag_deferred.remove(previous);
            }
            self.calendars.editor = None;
            self.cancel_row_activities();
            self.detail.clear();
            self.selected = Some(id.into());
            self.ensure_ancestors_expanded(id);
            self.reader.follow_selection(Some(id));
            if self.visible {
                self.row_activity_due = Some(self.now + 0.5);
            }
        } else {
            self.reader.follow_mission_selection(id);
        }
        if let Some(row) = self
            .summaries
            .iter()
            .find(|row| row.id == id && row.status == Status::Completed)
        {
            self.seen_completed
                .insert(id.to_owned(), row.finish_sequence);
        }
        self.queue_conversation();
    }

    pub(in crate::missions) fn ensure_ancestors_expanded(&mut self, id: &str) {
        let mut visited = HashSet::new();
        let mut current = id.to_owned();
        while visited.insert(current.clone()) {
            let Some(parent_id) = self
                .summaries
                .iter()
                .find(|row| row.id == current)
                .and_then(|row| row.parent_id.clone())
            else {
                break;
            };
            if parent_id == current || !self.summaries.iter().any(|row| row.id == parent_id) {
                break;
            }
            self.expanded_missions.insert(parent_id.clone());
            current = parent_id;
        }
    }

    /// Single-selection task click (`MissionControl.tsx` `selectTask`): selects the task
    /// (replacing any mission highlight) and, only while a non-playbook reader is already open,
    /// follows the open reader to this task. Returns `true` when the open reader followed.
    /// When the clicked node represents a child sub-Mission (`childMissionID`), navigates to
    /// that sub-Mission while keeping the parent expanded instead of opening a leaf task reader.
    pub(in crate::missions) fn select_task(
        &mut self,
        mission_id: &str,
        task_id: &str,
        task_key: &str,
    ) -> bool {
        if let Some(child_id) = self
            .detail
            .snapshot
            .as_ref()
            .filter(|snap| snap.header.root.id == mission_id)
            .and_then(|snap| snap.tasks.find_by_id_or_key(task_id, task_key))
            .and_then(|task| task.child_mission_id())
            .map(str::to_owned)
        {
            self.expanded_missions.insert(mission_id.to_owned());
            self.expanded_missions.insert(child_id.clone());
            self.select_mission(&child_id);
            if !self.summaries.iter().any(|row| row.id == child_id) {
                self.refresh();
            }
            return false;
        }
        self.briefs.close_selected();
        let viewing = self.reader.is_viewing();
        if self.selected.as_deref() != Some(mission_id) {
            self.select(mission_id);
        } else {
            self.overflow_menu_open = false;
        }
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.selected_task = Some(SelectedTask {
            mission_id: mission_id.to_owned(),
            task_id: task_id.to_owned(),
            task_key: task_key.to_owned(),
        });
        self.acknowledge_task(mission_id, task_id, task_key);
        self.queue_conversation();
        if viewing {
            self.reader.open_task(
                mission_id.to_owned(),
                task_id.to_owned(),
                task_key.to_owned(),
            );
            (self.wake)();
            true
        } else {
            false
        }
    }

    pub(in crate::missions) fn acknowledge_task(
        &mut self,
        mission_id: &str,
        task_id: &str,
        task_key: &str,
    ) {
        let ack = self
            .detail
            .snapshot
            .as_ref()
            .filter(|snap| snap.header.root.id == mission_id)
            .or_else(|| self.reader.workflow.sub_snapshot(mission_id))
            .and_then(|snap| snap.tasks.find_by_id_or_key(task_id, task_key))
            .filter(|task| !task.retired() && task.status == TaskStatus::Completed)
            .map(|task| Acknowledgement::Task {
                mission: mission_id.into(),
                task: task.id.clone(),
                at: task.updated_at(),
            });
        if let Some(ack) = ack {
            self.record_task_seen(ack);
        }
    }

    pub(in crate::missions) fn acknowledge_workflow_selection(&mut self) {
        if let Some((mission_id, task_key)) = self
            .reader
            .workflow
            .selected_task()
            .map(|(mid, key)| (mid.to_owned(), key.to_owned()))
        {
            self.acknowledge_task(&mission_id, "", &task_key);
        }
    }

    pub(in crate::missions) fn is_mission_expanded(&self, id: &str) -> bool {
        self.expanded_missions.contains(id)
    }

    pub(in crate::missions) fn toggle_mission_expanded(&mut self, id: &str) {
        if self.expanded_missions.remove(id) {
            return;
        }
        self.expanded_missions.insert(id.to_owned());
        self.select(id);
    }

    pub(crate) fn has_eye_trigger(&self, key: &str) -> bool {
        if key == "mission-toolbar-overview" {
            self.selected.is_some()
        } else if key == "mission-editor-playbook" {
            self.one_time.is_open()
        } else if let Some(task_id) = key.strip_prefix("mission-task-select-") {
            self.detail
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.tasks.find_by_id_or_key(task_id, "").is_some())
        } else {
            false
        }
    }
}
