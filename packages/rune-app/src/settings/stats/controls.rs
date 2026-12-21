use super::{
    Dashboard,
    state::{self, LIST_MAX_RENDERED, LIST_PAGE_SIZE},
};
use codenomad_client::settings::stats::{self, StatsQuery, StatsScope, ToolMode};

impl Dashboard {
    pub(super) fn is_default_view(&self) -> bool {
        self.scope_filter == StatsScope::Service
            && self.tools == ToolMode::None
            && self.window_offset == 0
    }

    pub(super) fn active_days(&self) -> u32 {
        if self.is_default_view() {
            self.days.unwrap_or(7)
        } else {
            self.filtered_days.or(self.days).unwrap_or(7)
        }
    }

    pub(super) fn models_limit(&self) -> usize {
        LIST_PAGE_SIZE
            .saturating_add(self.models_extra)
            .min(LIST_MAX_RENDERED)
    }

    pub(super) fn tools_limit(&self) -> usize {
        LIST_PAGE_SIZE
            .saturating_add(self.tools_extra)
            .min(LIST_MAX_RENDERED)
    }

    pub(super) fn reset_list_limits(&mut self) {
        self.models_extra = 0;
        self.tools_extra = 0;
    }

    pub(super) fn show_more_models(&mut self) {
        let next = self
            .models_limit()
            .saturating_add(LIST_PAGE_SIZE)
            .min(LIST_MAX_RENDERED);
        self.models_extra = next.saturating_sub(LIST_PAGE_SIZE);
    }

    pub(super) fn show_less_models(&mut self) {
        self.models_extra = 0;
    }

    pub(super) fn show_more_tools(&mut self) {
        let next = self
            .tools_limit()
            .saturating_add(LIST_PAGE_SIZE)
            .min(LIST_MAX_RENDERED);
        self.tools_extra = next.saturating_sub(LIST_PAGE_SIZE);
    }

    pub(super) fn show_less_tools(&mut self) {
        self.tools_extra = 0;
    }

    pub(super) fn effective_anchor(&self, now_ms: u64) -> u64 {
        if self.window_offset > 0 {
            self.window_anchor_to.unwrap_or(now_ms)
        } else {
            self.snapshot
                .as_ref()
                .map(|snap| snap.stats.range.to)
                .unwrap_or(now_ms)
        }
    }

    pub(super) fn can_step_older(&self, now_ms: u64) -> bool {
        let Some(next_offset) = self.window_offset.checked_add(1) else {
            return false;
        };
        state::window_bounds(
            self.effective_anchor(now_ms),
            self.active_days(),
            next_offset,
        )
        .is_some()
    }

    pub(super) fn anchored_range(&self) -> Option<(u64, u64)> {
        if self.window_offset == 0 {
            return None;
        }
        state::window_bounds(
            self.window_anchor_to?,
            self.active_days(),
            self.window_offset,
        )
    }

    pub(super) fn active_range_preview(&self) -> Option<(u64, u64)> {
        if let Some(snapshot) = &self.snapshot {
            return Some((snapshot.stats.range.from, snapshot.stats.range.to));
        }
        self.anchored_range()
    }

    pub(super) fn build_filtered_query(&self, now_ms: u64) -> Option<StatsQuery> {
        let days = self.active_days();
        let (from, to) = if self.window_offset > 0 {
            state::window_bounds(self.window_anchor_to?, days, self.window_offset)?
        } else {
            state::window_bounds(now_ms, days, 0)?
        };
        let query = StatsQuery {
            from,
            to,
            scope: self.scope_filter,
            tools: self.tools,
        };
        query.validate().ok()?;
        Some(query)
    }

    pub(super) fn matches_filtered_query(&self, query: StatsQuery) -> bool {
        if self.is_default_view() || self.scope_filter != query.scope || self.tools != query.tools {
            return false;
        }
        let expected_span = u64::from(self.active_days()) * stats::DAY;
        if query.to.checked_sub(query.from) != Some(expected_span) {
            return false;
        }
        if self.window_offset > 0 {
            self.anchored_range() == Some((query.from, query.to))
        } else {
            true
        }
    }

    fn begin_filter_transition(&mut self, was_default: bool, previous_days: u32) {
        self.picker = false;
        self.stop();
        self.snapshot = None;
        self.failure = None;
        self.reset_list_limits();
        if self.is_default_view() {
            self.filtered_days = None;
            self.window_anchor_to = None;
            self.explicit = None;
            self.restore = true;
        } else if was_default {
            self.filtered_days = Some(previous_days);
            self.explicit = None;
            self.restore = false;
        }
        self.invalidate(0.0);
    }

    pub(super) fn select_scope(&mut self, scope: StatsScope) {
        if self.scope_filter == scope {
            self.picker = false;
            return;
        }
        let was_default = self.is_default_view();
        let previous_days = self.active_days();
        self.scope_filter = scope;
        self.begin_filter_transition(was_default, previous_days);
    }

    pub(super) fn select_tools(&mut self, tools: ToolMode) {
        if self.tools == tools {
            self.picker = false;
            return;
        }
        let was_default = self.is_default_view();
        let previous_days = self.active_days();
        self.tools = tools;
        self.begin_filter_transition(was_default, previous_days);
    }

    pub(super) fn select(&mut self, days: u32) {
        self.picker = false;
        if !stats::PERIODS.contains(&days) {
            return;
        }
        if self.scope_filter == StatsScope::Service && self.tools == ToolMode::None {
            if self.window_offset > 0 || self.days != Some(days) {
                self.stop();
                self.snapshot = None;
                self.failure = None;
                self.reset_list_limits();
                self.window_offset = 0;
                self.window_anchor_to = None;
                self.filtered_days = None;
                self.explicit = Some(days);
                self.days = Some(days);
                self.restore = true;
                self.invalidate(0.0);
            }
        } else if self.window_offset > 0 || self.active_days() != days {
            self.stop();
            self.snapshot = None;
            self.failure = None;
            self.reset_list_limits();
            self.window_offset = 0;
            self.window_anchor_to = None;
            self.filtered_days = Some(days);
            self.explicit = None;
            self.restore = false;
            self.invalidate(0.0);
        }
    }

    pub(super) fn step_older(&mut self, now_ms: u64) {
        self.picker = false;
        let days = self.active_days();
        let Some(next_offset) = self.window_offset.checked_add(1) else {
            return;
        };
        let anchor = self.effective_anchor(now_ms);
        if state::window_bounds(anchor, days, next_offset).is_none() {
            return;
        }
        let was_default = self.is_default_view();
        self.window_anchor_to = Some(anchor);
        self.window_offset = next_offset;
        self.begin_filter_transition(was_default, days);
    }

    pub(super) fn step_newer(&mut self) {
        self.picker = false;
        if self.window_offset == 0 {
            return;
        }
        let previous_days = self.active_days();
        self.window_offset -= 1;
        if self.window_offset == 0 {
            self.window_anchor_to = None;
        }
        self.begin_filter_transition(false, previous_days);
    }

    pub(super) fn jump_latest(&mut self) {
        self.picker = false;
        if self.window_offset == 0 {
            return;
        }
        let previous_days = self.active_days();
        self.window_offset = 0;
        self.window_anchor_to = None;
        self.begin_filter_transition(false, previous_days);
    }
}
