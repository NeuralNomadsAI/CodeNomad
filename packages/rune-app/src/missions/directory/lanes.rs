use super::{Completion, Panel};
use crate::{
    missions::{detail::CancelToken, task_seen::Acknowledgement},
    platform,
};
use codenomad_client::missions::{DirectoryPage, Status};

impl Panel {
    pub(super) fn cancel_summary_read(&mut self) {
        if let Some((_, cancel)) = self.lane.active.take() {
            cancel.cancel();
        }
        self.lane.owed = false;
    }

    pub(in crate::missions) fn busy(&self) -> bool {
        self.lane.active.is_some()
    }

    pub(in crate::missions) fn failed(&self) -> bool {
        self.lane.failed
    }

    pub(in crate::missions) fn outdated(&self) -> bool {
        self.lane.outdated
    }

    pub(in crate::missions) fn held(&self) -> Option<&codenomad_client::missions::Held> {
        self.lane.held.as_ref()
    }

    pub(in crate::missions) fn loaded(&self) -> bool {
        self.lane.loaded
    }

    pub(in crate::missions) fn covered(&self) -> bool {
        self.loaded() && !self.failed() && !self.busy()
    }

    /// Reads the directory again, after the read in flight if there is one.
    pub(super) fn reread(&mut self) {
        if self.busy() {
            self.lane.owed = true;
        } else {
            self.start();
        }
    }

    pub(super) fn start(&mut self) {
        if !self.visible || self.busy() {
            return;
        }
        let read = self.backend.mission_summaries();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let (cancel, signal) = CancelToken::new();
        self.lane.active = Some((serial, cancel));
        let reads = self.reads.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        #[cfg(not(test))]
        let solid_scope = self.solid_task_seen_scope.clone();
        platform::spawn(async move {
            let Some(page) = signal.with_background(&reads, read).await else {
                return;
            };
            #[cfg(not(test))]
            let solid_seen = match (solid_scope, &page) {
                (Some(scope), Ok(page)) if !signal.is_cancelled() => {
                    Some(crate::missions::task_seen::load_solid_seen(&scope, page).await)
                }
                _ => None,
            };
            if !signal.is_cancelled()
                && out
                    .send(Completion {
                        serial,
                        page,
                        #[cfg(not(test))]
                        solid_seen,
                    })
                    .await
                    .is_ok()
            {
                wake();
            }
        });
    }

    /// Replaces the whole list: a Mission absent from it no longer exists.
    pub(super) fn accept(
        &mut self,
        page: DirectoryPage,
        #[cfg(not(test))] solid_seen: Option<crate::missions::task_seen::SolidSeen>,
    ) -> bool {
        if self
            .project
            .as_ref()
            .is_some_and(|project| project != &page.project_id)
        {
            return false;
        }
        let keep_visible = self
            .selected
            .as_ref()
            .filter(|id| {
                self.filter.text.trim().is_empty()
                    && self
                        .visible_mission_tree()
                        .iter()
                        .any(|row| row.summary.id == **id)
            })
            .cloned();
        self.summaries = page.rows;
        // What the first list shows completed is old news; a later completion is announced.
        let initial = !self.lane.loaded;
        for row in &self.summaries {
            if row.status != Status::Completed {
                self.seen_completed.remove(&row.id);
            } else if initial {
                self.seen_completed
                    .insert(row.id.clone(), row.finish_sequence);
            }
        }
        if let Some(id) = keep_visible {
            self.ensure_ancestors_expanded(&id);
        }
        if self.task_seen.through.is_none() {
            let baseline = self
                .summaries
                .iter()
                .map(|row| row.updated_at)
                .fold(0.0, f64::max);
            #[cfg(not(test))]
            let baseline = solid_seen
                .as_ref()
                .and_then(|solid| solid.baseline)
                .map_or(baseline, |solid| solid as f64);
            self.record_task_seen(Acknowledgement::Seed(baseline));
        }
        #[cfg(not(test))]
        if let Some(imported) = solid_seen {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.solid_task_seen_scope = None;
            }
            self.record_task_seen(Acknowledgement::ImportSolid(std::sync::Arc::new(imported)));
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !self.summaries.iter().any(|row| &row.id == id))
        {
            self.briefs.close_selected();
            self.selected = None;
            self.selected_task = None;
            self.reader.follow_selection(None);
        }
        self.expanded_missions
            .retain(|id| self.summaries.iter().any(|row| &row.id == id));
        if let Some(draft) = self.one_time.create_draft_mut()
            && draft.uncertain_request.is_none()
            && draft
                .parent_id
                .as_deref()
                .is_some_and(|id| !self.summaries.iter().any(|row| row.id == id))
        {
            draft.parent_id = None;
        }
        if self.visible && self.row_activity_due.is_none() {
            self.row_activity_due = Some(self.now + 0.25);
            (self.wake)();
        }
        let project_changed = self.project.as_deref() != Some(page.project_id.as_str());
        if self
            .project
            .as_ref()
            .is_some_and(|id| id != &page.project_id)
        {
            self.briefs.close();
        }
        if project_changed
            && let Some(draft) = self.one_time.create_draft_mut()
            && draft.uncertain_request.is_none()
        {
            draft.parent_id = None;
        }
        self.project = Some(page.project_id);
        self.lane.loaded = true;
        true
    }
}
