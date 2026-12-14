use super::{Completion, Kind, Lane, Panel, Read};
use crate::{
    missions::{
        detail::{CancelToken, read_window},
        task_seen::Acknowledgement,
    },
    platform,
};
use codenomad_client::missions::{DirectoryPage, DirectoryRows, Status, Window};

impl Panel {
    pub(super) fn cancel_summary_read(&mut self) {
        let lane = &mut self.lanes[Kind::Summaries as usize];
        if let Some((_, cancel)) = lane.active.take() {
            cancel.cancel();
        }
        lane.owed = false;
    }

    pub(in crate::missions) fn busy(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].active.is_some()
    }

    pub(in crate::missions) fn failed(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].failed
    }

    pub(in crate::missions) fn loaded(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].window.is_some()
    }

    pub(in crate::missions) fn has_more(&self, kind: Kind) -> bool {
        self.lanes[kind as usize]
            .window
            .as_ref()
            .is_some_and(|w| w.end < w.total)
    }

    pub(in crate::missions) fn covered(&self, kind: Kind) -> bool {
        self.loaded(kind) && !self.has_more(kind) && !self.failed(kind) && !self.busy(kind)
    }

    pub(super) fn start(&mut self, kind: Kind, read: Read) {
        if !self.visible || self.busy(kind) {
            return;
        }
        let lane = &mut self.lanes[kind as usize];
        let (offset, order) = match (read, &lane.window) {
            (Read::Refresh, _) => (0, None),
            (Read::More, Some(window)) if window.end < window.total => {
                (window.end, Some(window.order.as_str()))
            }
            _ => return,
        };
        let project = self.project.as_deref();
        let opened = match kind {
            Kind::Summaries => {
                self.backend
                    .mission_summaries(project, offset, order, lane.window.is_none())
            }
            Kind::Cleanups => self.backend.mission_cleanups(project, offset, order),
        };
        let Ok(opened) = opened else {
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
        let solid_scope = self
            .solid_task_seen_scope
            .clone()
            .filter(|_| kind == Kind::Summaries);
        platform::spawn(async move {
            let Some(page) = read_window(opened, &reads, &signal).await else {
                return;
            };
            #[cfg(not(test))]
            let solid_seen = match (solid_scope, &page) {
                (Some(scope), Ok(page)) if !signal.is_cancelled() => {
                    Some(crate::missions::task_seen::SolidSeen::load(&scope, page).await)
                }
                _ => None,
            };
            if !signal.is_cancelled()
                && out
                    .send(Completion {
                        kind,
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
        kind: Kind,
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
                kind == Kind::Summaries
                    && self.filter.text.trim().is_empty()
                    && self
                        .visible_mission_tree()
                        .iter()
                        .any(|row| row.summary.id == **id)
            })
            .cloned();
        let lane = &mut self.lanes[kind as usize];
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
        match (kind, page.rows) {
            (Kind::Summaries, DirectoryRows::Summaries(rows)) => {
                let Some(received) =
                    merge(&mut self.summaries, lane, read, &page.window, rows, |row| {
                        (row.id.clone(), None)
                    })
                else {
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
                    self.record_task_seen(Acknowledgement::ImportSolid(std::sync::Arc::new(
                        imported,
                    )));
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
            }
            (Kind::Cleanups, DirectoryRows::Cleanups(rows)) => {
                if rows.iter().any(|row| {
                    self.cleanups.iter().any(|old| {
                        old.mission_id == row.mission_id
                            && old.deletion_id == row.deletion_id
                            && (old.request_id != row.request_id
                                || old.expected_revision != row.expected_revision
                                || old.delete_managed_sessions != row.delete_managed_sessions)
                    })
                }) || merge(&mut self.cleanups, lane, read, &page.window, rows, |row| {
                    (row.mission_id.clone(), Some(row.deletion_id.clone()))
                })
                .is_none()
                {
                    return false;
                }
            }
            _ => return false,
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
        self.lanes[kind as usize].window = Some(page.window);
        true
    }
}

fn merge<'a, T>(
    display: &'a mut Vec<T>,
    lane: &mut Lane,
    read: Read,
    window: &Window,
    rows: Vec<T>,
    key: impl Fn(&T) -> (String, Option<String>),
) -> Option<&'a [T]> {
    if read == Read::Refresh {
        lane.seen.clear();
    } else if display.len() < lane.seen.len()
        || rows.iter().any(|row| lane.seen.contains(&key(row)))
    {
        return None;
    }
    // Current-order rows are a prefix; keep the previous snapshot's unvisited rows after it.
    let previous = std::mem::take(display);
    let prefix = lane.seen.len();
    lane.seen.extend(rows.iter().map(&key));
    let mut previous = previous.into_iter();
    display.extend(previous.by_ref().take(prefix));
    display.extend(rows);
    let end = display.len();
    if window.end != window.total {
        display.extend(previous.filter(|row| !lane.seen.contains(&key(row))));
    }
    display.get(prefix..end)
}
