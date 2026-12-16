use super::super::{
    ChildUpdate, Snapshot,
    snapshot::{child_tool_settled, same_synthetic_report, snapshot_with_frozen},
};
use super::state::{FetchFlags, WatcherState};
use crate::content::Part;
use codenomad_client::content::{ToolEventOutcome, apply_tool_event, merge_page};

impl WatcherState {
    pub(super) fn reconcile_fetch(
        &mut self,
        fetched: codenomad_client::history::Result<Option<crate::history::Page>>,
        generation: u64,
        rev_before: u64,
    ) -> Option<(ChildUpdate, FetchFlags)> {
        match fetched {
            Ok(Some(page)) => self.finish_loaded_page(page, generation, rev_before),
            Ok(None) => Some(self.handle_unavailable()),
            Err(_) => Some(self.handle_fetch_error()),
        }
    }

    fn finish_loaded_page(
        &mut self,
        mut page: crate::history::Page,
        generation: u64,
        rev_before: u64,
    ) -> Option<(ChildUpdate, FetchFlags)> {
        self.owed_calls
            .retain(|(msg, call), _| !child_tool_settled(&page.rows, msg.as_deref(), call));
        self.frozen_ends
            .retain(|(msg, call), _| !child_tool_settled(&page.rows, msg.as_deref(), call));
        self.reconcile_execution_owed(&page);
        if let Some(prior) = self.live_page.as_ref() {
            let mut merged = page.rows.clone();
            if merge_page(&prior.rows, &mut merged).is_ok() {
                page.rows = merged;
            }
        }
        if !self.replay_pending_events(&mut page.rows) {
            return None;
        }
        self.reconcile_owed_synthetics(&mut page);
        if self.synthetic_owed > 0 {
            self.synthetic_owed -= 1;
        }
        let settled = !page.running && !self.has_owed_work();
        let running = page.running;
        self.live_page = Some(page.clone());
        let mut snapshot = snapshot_with_frozen(page, &self.frozen_ends);
        snapshot.file_epoch = (generation, rev_before);
        Some((
            ChildUpdate::Loaded {
                snapshot,
                settled,
                unavailable: false,
            },
            FetchFlags {
                settled,
                running,
                failed: false,
            },
        ))
    }

    fn reconcile_execution_owed(&mut self, page: &crate::history::Page) {
        if self.execution_owed == 0 {
            return;
        }
        let turn_start = page
            .rows
            .iter()
            .rposition(|r| r.role == "user")
            .map_or(0, |idx| idx + 1);
        let turn_rows = &page.rows[turn_start..];
        if !page.running {
            self.freeze_settled_turn_tools(turn_rows);
            self.execution_owed = 0;
            self.last_exec_end = None;
        } else {
            if let Some(ts) = self.last_exec_end {
                self.freeze_running_turn_tools(turn_rows, ts);
            }
            self.execution_owed -= 1;
            if self.execution_owed == 0 {
                self.last_exec_end = None;
            }
        }
    }

    fn freeze_settled_turn_tools(&mut self, rows: &[crate::history::Row]) {
        for row in rows {
            for part in &row.parts {
                let Part::Tool(tool) = part else {
                    continue;
                };
                if !matches!(tool.status.as_str(), "pending" | "streaming" | "running") {
                    continue;
                }
                let k = (Some(row.id.clone()), tool.id.clone());
                if let Some(ts) = self.last_exec_end
                    && tool.started.is_none_or(|start| start <= ts)
                {
                    self.record_frozen_end(k.clone(), ts);
                }
                if self.owed_calls.len() < 64 {
                    self.owed_calls.entry(k).or_insert((0, self.last_exec_end));
                }
            }
        }
    }

    fn freeze_running_turn_tools(&mut self, rows: &[crate::history::Row], ts: u64) {
        for row in rows {
            for part in &row.parts {
                let Part::Tool(tool) = part else {
                    continue;
                };
                if matches!(tool.status.as_str(), "streaming" | "running")
                    && tool.started.is_some_and(|start| start <= ts)
                {
                    let k = (Some(row.id.clone()), tool.id.clone());
                    self.record_frozen_end(k, ts);
                }
            }
        }
    }

    fn replay_pending_events(&mut self, rows: &mut Vec<crate::history::Row>) -> bool {
        if self.pending_events.is_empty() {
            return true;
        }
        let mut kept = Vec::new();
        self.pending_bytes = 0;
        for mut ev in self.pending_events.drain(..) {
            let outcome = apply_tool_event(rows, ev.message.as_deref(), &ev.kind, &ev.data, ev.at);
            if matches!(outcome, ToolEventOutcome::Pending) && ev.age < 2 {
                self.pending_bytes = self.pending_bytes.saturating_add(ev.bytes);
                ev.age += 1;
                kept.push(ev);
            }
        }
        self.pending_events = kept;
        if codenomad_client::history::check(rows).is_err() {
            self.live_page = None;
            self.pending_events.clear();
            self.pending_bytes = 0;
            return false;
        }
        true
    }

    fn reconcile_owed_synthetics(&mut self, page: &mut crate::history::Page) {
        if self.owed_synthetics.is_empty() || page.newer.is_some() {
            return;
        }
        self.owed_synthetics.retain(|(_, prior_matches, r)| {
            if page.rows.iter().any(|p| p.id == r.id) {
                return false;
            }
            if r.id.starts_with("msg_") {
                return true;
            }
            let page_matches = page
                .rows
                .iter()
                .filter(|p| same_synthetic_report(p, r))
                .count();
            page_matches <= *prior_matches
        });
        for (_, _, row) in &self.owed_synthetics {
            if page.rows.len() < codenomad_client::history::MAX_ROWS
                && !page.rows.iter().any(|p| p.id == row.id)
            {
                page.rows.push(row.clone());
                if codenomad_client::history::check(&page.rows).is_err() {
                    page.rows.pop();
                    break;
                }
            }
        }
    }

    fn handle_unavailable(&mut self) -> (ChildUpdate, FetchFlags) {
        self.reset();
        (
            ChildUpdate::Loaded {
                snapshot: Snapshot::default(),
                settled: true,
                unavailable: true,
            },
            FetchFlags {
                settled: true,
                running: false,
                failed: false,
            },
        )
    }

    fn handle_fetch_error(&mut self) -> (ChildUpdate, FetchFlags) {
        if self.execution_owed > 0 {
            self.execution_owed -= 1;
            if self.execution_owed == 0 {
                self.last_exec_end = None;
            }
        }
        if self.synthetic_owed > 0 {
            self.synthetic_owed -= 1;
        }
        if !self.pending_events.is_empty() {
            let mut kept = Vec::new();
            self.pending_bytes = 0;
            for mut ev in self.pending_events.drain(..) {
                if ev.age < 2 {
                    self.pending_bytes = self.pending_bytes.saturating_add(ev.bytes);
                    ev.age += 1;
                    kept.push(ev);
                }
            }
            self.pending_events = kept;
        }
        (
            ChildUpdate::Failed,
            FetchFlags {
                settled: false,
                running: false,
                failed: true,
            },
        )
    }
}
