use super::{Completion, Lane, Panel, Read};
use crate::{
    missions::{
        detail::{CancelToken, read_window},
        task_seen::Acknowledgement,
    },
    platform,
};
use codenomad_client::missions::{DirectoryPage, Status, Summary, Window};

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

    pub(in crate::missions) fn loaded(&self) -> bool {
        self.lane.window.is_some()
    }

    pub(in crate::missions) fn has_more(&self) -> bool {
        self.lane.window.as_ref().is_some_and(|w| w.end < w.total)
    }

    pub(in crate::missions) fn covered(&self) -> bool {
        self.loaded() && !self.has_more() && !self.failed() && !self.busy()
    }

    /// Reads the directory again, after the read in flight if there is one.
    pub(super) fn reread(&mut self) {
        if self.busy() {
            self.lane.owed = true;
        } else {
            self.start(Read::Refresh);
        }
    }

    pub(super) fn start(&mut self, read: Read) {
        if !self.visible || self.busy() {
            return;
        }
        let lane = &mut self.lane;
        let (offset, order) = match (read, &lane.window) {
            (Read::Refresh, _) => (0, None),
            (Read::More, Some(window)) if window.end < window.total => {
                (window.end, Some(window.order.as_str()))
            }
            _ => return,
        };
        let project = self.project.as_deref();
        let Ok(opened) =
            self.backend
                .mission_summaries(project, offset, order, lane.window.is_none())
        else {
            lane.failed = true;
            return;
        };
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let (cancel, signal) = CancelToken::new();
        lane.active = Some((serial, cancel));
        let reads = self.reads.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        #[cfg(not(test))]
        let solid_scope = self.solid_task_seen_scope.clone();
        platform::spawn(async move {
            let Some(page) = read_window(opened, &reads, &signal).await else {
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
                        read,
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

    pub(super) fn accept(
        &mut self,
        read: Read,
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
        let lane = &mut self.lane;
        if read == Read::More
            && lane.window.as_ref().is_none_or(|w| {
                page.window.order != w.order
                    || page.window.offset != w.end
                    || page.window.total != w.total
            })
        {
            return false;
        }
        if read == Read::Refresh
            && lane.window.as_ref().is_some_and(|w| {
                w.order == page.window.order
                    && w.total == page.window.total
                    && w.end > page.window.end
            })
        {
            return true;
        }
        let Some(received) = merge(&mut self.summaries, lane, read, &page.window, page.rows) else {
            return false;
        };
        for row in received {
            let initial = self
                .initial_rows
                .as_mut()
                .is_some_and(|ids| ids.insert(row.id.clone()));
            if row.status != Status::Completed {
                self.seen_completed.remove(&row.id);
            } else if initial {
                self.seen_completed
                    .insert(row.id.clone(), row.finish_sequence);
            }
        }
        if page.window.end == page.window.total {
            self.initial_rows = None;
        }
        if let Some(id) = keep_visible {
            self.ensure_ancestors_expanded(&id);
        }
        if self.task_seen.through.is_none() && read == Read::Refresh {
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
        // A page that does not cover the directory cannot prove a selection is gone.
        if page.window.end == page.window.total {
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
        self.lane.window = Some(page.window);
        true
    }
}

fn merge<'a>(
    display: &'a mut Vec<Summary>,
    lane: &mut Lane,
    read: Read,
    window: &Window,
    rows: Vec<Summary>,
) -> Option<&'a [Summary]> {
    if read == Read::Refresh {
        lane.seen.clear();
    } else if display.len() < lane.seen.len() || rows.iter().any(|row| lane.seen.contains(&row.id))
    {
        return None;
    }
    // Current-order rows are a prefix; keep the previous snapshot's unvisited rows after it.
    let previous = std::mem::take(display);
    let prefix = lane.seen.len();
    lane.seen.extend(rows.iter().map(|row| row.id.clone()));
    let mut previous = previous.into_iter();
    display.extend(previous.by_ref().take(prefix));
    display.extend(rows);
    let end = display.len();
    if window.end != window.total {
        display.extend(previous.filter(|row| !lane.seen.contains(&row.id)));
    }
    display.get(prefix..end)
}
